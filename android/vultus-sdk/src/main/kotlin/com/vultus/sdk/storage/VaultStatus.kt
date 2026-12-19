package com.vultus.sdk.storage

/**
 * Status codes shared with `crates/vultus-ffi/src/android_storage.rs` (`VaultFailure`).
 * `0` is success. No code carries data.
 */
internal object VaultStatus {
    const val OK = 0
    const val ALREADY_EXISTS = 1
    const val NOT_FOUND = 2
    const val CHANGED = 3
    const val KEY_LOST = 4
    const val KEY_UNAVAILABLE = 5
    const val AUTH_FAILED = 6
    const val UNSUPPORTED_VERSION = 7
    const val TOO_LARGE = 8
    const val CORRUPT = 9
    const val IO = 10
    const val UNKNOWN = 255
}

/**
 * Internal control-flow error. It has no message and no stack trace, so nothing sensitive can be
 * logged or crossed over JNI by accident. Only the numeric [status] is used.
 */
internal class VaultError(val status: Int) : RuntimeException(null, null, false, false)
