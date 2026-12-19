package com.vultus.storagetest

/**
 * Test-only JNI surface (never part of the AAR). Backed by `crates/vultus-ffi/src/storage_harness.rs`,
 * built with the `android-storage-harness` Cargo feature. Every result is a `LongArray` of numeric
 * codes; no identifiers, vectors or bytes are returned.
 *
 * Storage codes: 0 ok, 1 already exists, 2 not found, 3 corrupt record, 4 read failed,
 * 5 write failed, 6 delete failed, 7 invalid identity, 20 bad handle, 21 bad argument, 30 other.
 * Vault codes: the facade status (4 key lost, 5 key unavailable, 6 auth failed, 7 unsupported
 * version, 8 too large, 9 corrupt, 255 unknown).
 */
object Harness {
    init {
        System.loadLibrary("vultus_ffi")
    }

    /** `[storage, vault, created]` batch of [count] synthetic templates derived from [seed]. */
    external fun nativeCreate(handle: Long, subject: String, seed: Int, count: Int): LongArray

    /** `[storage, vault, count, dimension, fingerprint]`. */
    external fun nativeRead(handle: Long, subject: String): LongArray

    /** `[storage, vault, removed]`. */
    external fun nativeDelete(handle: Long, subject: String): LongArray

    /** `[0, 0, wins, duplicates, others]` for [threads] concurrent creations. */
    external fun nativeConcurrentCreate(handle: Long, subject: String, threads: Int, count: Int): LongArray

    /** Rust consumer: `RepositoryEnrollmentService.enroll` with synthetic models. `[storage, 0]`. */
    external fun nativeServiceEnroll(handle: Long, subject: String, timestamp: Long): LongArray

    /** `[status, comparison(0 match,1 inconclusive,2 non-match), approved, offlineUnattested, sim*1000]`. */
    external fun nativeServiceVerify(handle: Long, subject: String, timestamp: Long): LongArray
}
