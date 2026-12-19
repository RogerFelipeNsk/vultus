package com.vultus.sdk.storage

import java.io.File
import java.io.FileOutputStream

/**
 * Platform file primitive that is not portable across Android and the host JVM: fsync of a
 * directory (`android.system.Os`, API 21). The default [AndroidFileOps] is used on Android; host
 * tests supply a no-op. Record publication uses `File.renameTo` (rename(2), atomic within one
 * directory) under the exclusive directory lock, so no platform-specific link call is needed.
 */
interface VaultFileOps {
    /**
     * Writes [bytes] to the new temporary [file] and forces them to storage. Overridable so tests
     * can inject partial-write failures; the vault only ever calls it on `tmp-*` files.
     */
    fun write(file: File, bytes: ByteArray) {
        FileOutputStream(file).use { out ->
            out.write(bytes)
            out.flush()
            out.fd.sync()
        }
    }

    /** Best-effort fsync of a directory entry table. */
    fun syncDirectory(dir: File)
}
