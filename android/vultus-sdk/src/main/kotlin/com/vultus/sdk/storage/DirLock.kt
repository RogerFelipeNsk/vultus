package com.vultus.sdk.storage

import java.io.File
import java.io.RandomAccessFile
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.util.concurrent.ConcurrentHashMap

/**
 * Reader/writer lock for one vault directory, shared by every [AndroidTemplateVault] instance in
 * the process (keyed by canonical path) and extended to other processes with a `FileLock` on
 * `.lock`.
 *
 * * **Shared** (load): many holders; blocks while an exclusive holder exists.
 * * **Exclusive** (create, open-time temporary recovery, key provisioning, compare-and-delete): one
 *   holder; waits for all shared holders. Writers hold it for their whole temporary-file
 *   lifetime, so recovery can never delete a live writer's temporary file.
 *
 * `java.nio` forbids two channels of one JVM from locking overlapping regions, so one channel per
 * directory is kept and the file lock follows the in-process counters.
 */
internal class DirLock private constructor(dir: File) {
    private val lockFile = File(dir, ".lock")
    private val monitor = Object()
    private var readers = 0
    private var writer = false
    private var channel: FileChannel? = null
    private var fileLock: FileLock? = null

    private fun ensureChannel(): FileChannel {
        channel?.let { return it }
        val ch = RandomAccessFile(lockFile, "rw").channel
        channel = ch
        return ch
    }

    fun <T> shared(block: () -> T): T {
        synchronized(monitor) {
            while (writer) monitor.wait()
            if (readers == 0) fileLock = ensureChannel().lock(0L, Long.MAX_VALUE, true)
            readers++
        }
        try {
            return block()
        } finally {
            synchronized(monitor) {
                readers--
                if (readers == 0) {
                    fileLock?.release()
                    fileLock = null
                    monitor.notifyAll()
                }
            }
        }
    }

    fun <T> exclusive(block: () -> T): T {
        synchronized(monitor) {
            while (writer || readers > 0) monitor.wait()
            writer = true
            try {
                fileLock = ensureChannel().lock(0L, Long.MAX_VALUE, false)
            } catch (t: Throwable) {
                writer = false
                monitor.notifyAll()
                throw t
            }
        }
        try {
            return block()
        } finally {
            synchronized(monitor) {
                fileLock?.release()
                fileLock = null
                writer = false
                monitor.notifyAll()
            }
        }
    }

    companion object {
        private val locks = ConcurrentHashMap<String, DirLock>()

        fun forDir(dir: File): DirLock =
            locks.computeIfAbsent(dir.canonicalPath) { DirLock(dir) }
    }
}
