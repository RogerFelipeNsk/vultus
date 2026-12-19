package com.vultus.sdk.storage

import com.vultus.sdk.VultusNative
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.security.MessageDigest
import java.util.UUID

/**
 * Private, backup-excluded, authenticated-encrypted storage of biometric template records for the
 * Rust `AndroidKeystoreRepository` (`com.vultus.sdk` ↔ `crates/vultus-ffi`).
 *
 * This class is the platform half of the adapter: it owns the keys ([KeyProvider]), the files and
 * the locks. The envelope, the associated data and the size limits are built and validated by Rust.
 * It exposes **no** API to read or write plaintext or templates: the only entry points are
 * [registerNative] and [releaseNative], which hand the vault to the Rust consumer.
 *
 * Layout: `<root>/<sha256(scope) hex>/<hex(HMAC-SHA256(index key, lp(domain)‖lp(scope)‖lp(subject)))>`
 * plus `.lock` and short-lived `tmp-*` files holding ciphertext only. No identity appears in
 * names, aliases or indexes.
 *
 * Concurrency: creation writes `tmp-*`, fsyncs, checks that the record does not exist and
 * `rename`s it into place, all under the exclusive directory lock (thread, instance and process
 * wide). Load holds the lock shared; open-time recovery, key provisioning, creation and
 * compare-and-delete hold it exclusive, so recovery never meets a live writer.
 *
 * Authorization of deletion and re-enrollment belongs to the application. This class neither
 * authenticates the user nor takes any biometric decision.
 *
 * @param root parent directory. Use a directory excluded from backup (`noBackupFilesDir`).
 */
class AndroidTemplateVault(
    root: File,
    scopeId: String,
    private val keys: KeyProvider,
    private val ops: VaultFileOps,
) {
    private val scopeDigest: ByteArray = sha256(scopeId.toByteArray(Charsets.UTF_8))
    private val dir: File = File(File(root, "vultus-templates"), hex(scopeDigest))
    private val lock: DirLock

    init {
        if (!dir.isDirectory && !dir.mkdirs() && !dir.isDirectory) throw IOException()
        lock = DirLock.forDir(dir)
        recoverTemporaries()
    }

    /** Directory that holds this vault's files (no identifiers inside). */
    fun storageDirectory(): File = dir

    /** Lower-case SHA-256 hex digest of the scope, used in aliases and the directory name. */
    fun scopeTag(): String = hex(scopeDigest)

    /**
     * Registers this vault with the native layer and returns an opaque handle for Rust consumers
     * (`AndroidKeystoreRepository::from_handle`). Returns `0` if registration failed.
     */
    fun registerNative(): Long = VultusNative.nativeVaultRegister(VaultFacade(this))

    /** Releases a handle from [registerNative]. Idempotent. */
    fun releaseNative(handle: Long) {
        if (handle > 0) VultusNative.nativeVaultRelease(handle)
    }

    // --- operations used by VaultFacade (status-coded) ---------------------------------------

    internal fun scopeBytes(): ByteArray = scopeDigest.copyOf()

    private enum class State { NEW, PARTIAL, READY, LOST }

    /** Translates typed provider failures to status codes; unexpected throwables stay unexpected. */
    private inline fun <T> provider(block: () -> T): T = try {
        block()
    } catch (e: KeyLostException) {
        throw VaultError(VaultStatus.KEY_LOST)
    } catch (e: AuthenticationFailedException) {
        throw VaultError(VaultStatus.AUTH_FAILED)
    } catch (e: javax.crypto.AEADBadTagException) {
        throw VaultError(VaultStatus.AUTH_FAILED)
    } catch (e: KeyUnavailableException) {
        throw VaultError(VaultStatus.KEY_UNAVAILABLE)
    }

    private fun hasRecords(): Boolean =
        dir.listFiles()?.any { it.isFile && it.name != LOCK_NAME && !it.name.startsWith(TMP_PREFIX) }
            ?: throw VaultError(VaultStatus.IO)

    private fun state(): State {
        val data = provider { keys.exists(KeyPurpose.DATA) }
        val index = provider { keys.exists(KeyPurpose.INDEX) }
        return when {
            data && index -> State.READY
            hasRecords() -> State.LOST // any key missing while records exist: never "empty"
            !data && !index -> State.NEW
            else -> State.PARTIAL
        }
    }

    /**
     * Returns `true` when keys are usable. `false` means a genuinely empty new vault and
     * [create] was `false`. A lost key with existing records always throws `KEY_LOST`; keys are
     * never recreated or removed in that case.
     */
    private fun ready(create: Boolean): Boolean {
        when (state()) {
            State.READY -> return true
            State.LOST -> throw VaultError(VaultStatus.KEY_LOST)
            State.NEW, State.PARTIAL -> if (!create) return false
        }
        lock.exclusive {
            when (state()) {
                State.READY -> {}
                State.LOST -> throw VaultError(VaultStatus.KEY_LOST)
                State.NEW, State.PARTIAL -> {
                    // No records exist: provisioning cannot destroy data. A single missing key of
                    // an empty vault is an interrupted provisioning and is completed here.
                    if (!provider { keys.exists(KeyPurpose.DATA) }) provider { keys.create(KeyPurpose.DATA) }
                    if (!provider { keys.exists(KeyPurpose.INDEX) }) provider { keys.create(KeyPurpose.INDEX) }
                }
            }
        }
        return true
    }

    internal fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray {
        ready(create = true)
        return provider { keys.seal(aad, plaintext) }
    }

    internal fun open(aad: ByteArray, iv: ByteArray, ciphertext: ByteArray): ByteArray {
        if (!ready(create = false)) throw VaultError(VaultStatus.KEY_LOST)
        return provider { keys.open(aad, iv, ciphertext) }
    }

    private fun fileFor(subject: ByteArray): File {
        val input = lp(DOMAIN_FILE) + lp(scopeDigest) + lp(subject)
        return File(dir, hex(provider { keys.mac(input) }))
    }

    internal fun commitExclusive(subject: ByteArray, file: ByteArray) {
        ready(create = true)
        val target = fileFor(subject)
        // Exclusive across threads, instances and processes: the whole check-and-publish sequence
        // runs under the exclusive directory lock, so "does not exist, then rename" cannot race.
        // `link(2)` is not usable: SELinux denies it to apps (EACCES, observed on API 35).
        lock.exclusive {
            val tmp = File(dir, TMP_PREFIX + UUID.randomUUID().toString().replace("-", ""))
            try {
                ops.write(tmp, file)
                if (target.exists()) throw VaultError(VaultStatus.ALREADY_EXISTS)
                if (!tmp.renameTo(target)) throw VaultError(VaultStatus.IO)
                ops.syncDirectory(dir)
            } catch (e: IOException) {
                throw VaultError(VaultStatus.IO)
            } finally {
                tmp.delete()
            }
        }
    }

    internal fun load(subject: ByteArray, maxLen: Int): ByteArray {
        if (!ready(create = false)) throw VaultError(VaultStatus.NOT_FOUND)
        val f = fileFor(subject)
        return lock.shared { readBounded(f, maxLen) }
    }

    private fun readBounded(f: File, maxLen: Int): ByteArray {
        try {
            if (!f.isFile) throw VaultError(VaultStatus.NOT_FOUND)
            val len = f.length()
            if (len > maxLen) throw VaultError(VaultStatus.TOO_LARGE)
            val buf = ByteArray(len.toInt())
            FileInputStream(f).use { input ->
                var off = 0
                while (off < buf.size) {
                    val n = input.read(buf, off, buf.size - off)
                    if (n < 0) throw VaultError(VaultStatus.CORRUPT)
                    off += n
                }
                if (input.read() >= 0) throw VaultError(VaultStatus.CHANGED)
            }
            return buf
        } catch (e: java.io.FileNotFoundException) {
            throw VaultError(VaultStatus.NOT_FOUND)
        } catch (e: IOException) {
            throw VaultError(VaultStatus.IO)
        }
    }

    internal fun deleteIfUnchanged(subject: ByteArray, expected: ByteArray) {
        if (!ready(create = false)) throw VaultError(VaultStatus.NOT_FOUND)
        val f = fileFor(subject)
        lock.exclusive {
            val current = try {
                readBounded(f, expected.size)
            } catch (e: VaultError) {
                // A larger file than the authenticated one means the record changed.
                throw if (e.status == VaultStatus.TOO_LARGE) VaultError(VaultStatus.CHANGED) else e
            }
            if (!MessageDigest.isEqual(current, expected)) throw VaultError(VaultStatus.CHANGED)
            if (!f.delete()) throw VaultError(VaultStatus.IO)
            ops.syncDirectory(dir)
        }
    }

    /** Removes `tmp-*` leftovers under the exclusive lock, so live writers (shared) are safe. */
    private fun recoverTemporaries() {
        lock.exclusive {
            dir.listFiles()?.forEach { if (it.isFile && it.name.startsWith(TMP_PREFIX)) it.delete() }
        }
    }

    private companion object {
        const val LOCK_NAME = ".lock"
        const val TMP_PREFIX = "tmp-"
        val DOMAIN_FILE = "vultus.tpl.file.v1".toByteArray(Charsets.UTF_8)

        fun sha256(b: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(b)

        fun hex(b: ByteArray): String {
            val sb = StringBuilder(b.size * 2)
            for (x in b) {
                sb.append("0123456789abcdef"[(x.toInt() shr 4) and 0xF])
                sb.append("0123456789abcdef"[x.toInt() and 0xF])
            }
            return sb.toString()
        }

        fun lp(b: ByteArray): ByteArray {
            val n = b.size
            return byteArrayOf((n ushr 24).toByte(), (n ushr 16).toByte(), (n ushr 8).toByte(), n.toByte()) + b
        }
    }
}
