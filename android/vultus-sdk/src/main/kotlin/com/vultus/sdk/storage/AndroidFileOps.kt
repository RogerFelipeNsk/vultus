package com.vultus.sdk.storage

import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.File

/** Android implementation based on `android.system.Os` (API 21+, compatible with minSdk 24). */
internal class AndroidFileOps : VaultFileOps {
    override fun syncDirectory(dir: File) {
        try {
            val fd = Os.open(dir.path, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(fd)
            } finally {
                Os.close(fd)
            }
        } catch (_: ErrnoException) {
            // Best effort: documented limit.
        }
    }
}
