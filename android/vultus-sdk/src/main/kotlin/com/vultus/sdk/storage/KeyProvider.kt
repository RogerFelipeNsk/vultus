package com.vultus.sdk.storage

/** Purpose-separated vault keys. Each purpose has its own non-exportable key per scope. */
enum class KeyPurpose {
    /** AES-256-GCM key sealing template records. */
    DATA,

    /** HMAC-SHA256 key deriving record file names, so names never contain identities. */
    INDEX,
}

/**
 * Key operations used by [AndroidTemplateVault]. The production implementation is
 * [AndroidKeyStoreProvider]. Implementations are part of the trusted computing base: they decide
 * where key material lives. They must never expose key bytes, and they must report failures with
 * the status codes of the vault (they are translated by the vault; messages are never used).
 *
 * A provider must generate the AES-GCM IV itself (12 bytes) and return it as the first 12 bytes of
 * [seal]'s result. Callers never supply an IV.
 */
interface KeyProvider {
    /** Returns whether the key for [purpose] exists. Throws on key store failures. */
    fun exists(purpose: KeyPurpose): Boolean

    /** Generates the key for [purpose]. Must not replace an existing key. */
    fun create(purpose: KeyPurpose)

    /** AES-256-GCM encrypt with the data key: returns `iv(12) ‖ ciphertext ‖ tag(16)`. */
    fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray

    /** AES-256-GCM decrypt/authenticate. `AEADBadTagException`-class failures mean tampering. */
    fun open(aad: ByteArray, iv: ByteArray, ciphertextAndTag: ByteArray): ByteArray

    /** HMAC-SHA256 with the index key. */
    fun mac(data: ByteArray): ByteArray
}

/** The key of a vault purpose is missing or permanently invalidated. Carries no message. */
class KeyLostException : Exception(null, null, false, false)

/** The key store cannot be used right now (provider or hardware error). Carries no message. */
class KeyUnavailableException : Exception(null, null, false, false)

/** AES-GCM authentication failed (tampered data, wrong context or wrong key). No message. */
class AuthenticationFailedException : Exception(null, null, false, false)
