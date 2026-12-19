package com.vultus.sdk.storage

/**
 * Object called from Rust through JNI. Every method returns `status ‖ payload` and **never
 * throws**: unexpected failures become [VaultStatus.UNKNOWN]. No message, class name or stack trace
 * ever crosses the boundary. Plaintext arrays are cleared after use (best effort).
 *
 * Method names and descriptors are fixed by `crates/vultus-ffi/src/android_storage.rs`.
 */
internal class VaultFacade(private val vault: AndroidTemplateVault) {
    private inline fun guarded(block: () -> ByteArray): ByteArray = try {
        byteArrayOf(VaultStatus.OK.toByte()) + block()
    } catch (e: VaultError) {
        byteArrayOf(e.status.toByte())
    } catch (e: Throwable) {
        byteArrayOf(VaultStatus.UNKNOWN.toByte())
    }

    fun scope(): ByteArray = guarded { vault.scopeBytes() }

    fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray = guarded {
        try {
            vault.seal(aad, plaintext)
        } finally {
            plaintext.fill(0)
        }
    }

    fun open(aad: ByteArray, iv: ByteArray, ciphertext: ByteArray): ByteArray = guarded {
        vault.open(aad, iv, ciphertext)
    }

    fun commitExclusive(subject: ByteArray, file: ByteArray): ByteArray = guarded {
        vault.commitExclusive(subject, file)
        ByteArray(0)
    }

    fun load(subject: ByteArray, maxLen: Int): ByteArray = guarded { vault.load(subject, maxLen) }

    fun deleteIfUnchanged(subject: ByteArray, file: ByteArray): ByteArray = guarded {
        vault.deleteIfUnchanged(subject, file)
        ByteArray(0)
    }
}
