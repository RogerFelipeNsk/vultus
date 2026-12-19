package com.vultus.sdk.storage

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * [KeyProvider] backed by `AndroidKeyStore`: non-exportable keys, one AES-256-GCM data key and one
 * HMAC-SHA256 index key per scope. Aliases are `vultus.tpl.<purpose>.v1.<sha256(scope) hex>`
 * and contain no subject identifier.
 *
 * Keys are generated without user authentication (the vault works offline and unattended); this
 * is a documented limit. Hardware backing (TEE/StrongBox) depends on the device and is **not**
 * asserted here: use key attestation for that, which this class does not provide.
 *
 * @param scopeTag lower-case SHA-256 hex digest of the scope (64 chars).
 */
class AndroidKeyStoreProvider(private val scopeTag: String) : KeyProvider {
    init {
        require(scopeTag.length == 64 && scopeTag.all { it in '0'..'9' || it in 'a'..'f' })
    }

    private fun alias(purpose: KeyPurpose): String = when (purpose) {
        KeyPurpose.DATA -> "vultus.tpl.data.v1.$scopeTag"
        KeyPurpose.INDEX -> "vultus.tpl.index.v1.$scopeTag"
    }

    private fun keyStore(): KeyStore = try {
        KeyStore.getInstance(PROVIDER).apply { load(null) }
    } catch (e: Exception) {
        throw VaultError(VaultStatus.KEY_UNAVAILABLE)
    }

    override fun exists(purpose: KeyPurpose): Boolean = try {
        keyStore().containsAlias(alias(purpose))
    } catch (e: VaultError) {
        throw e
    } catch (e: Exception) {
        throw VaultError(VaultStatus.KEY_UNAVAILABLE)
    }

    override fun create(purpose: KeyPurpose) {
        try {
            if (keyStore().containsAlias(alias(purpose))) return
            when (purpose) {
                KeyPurpose.DATA -> {
                    val spec = KeyGenParameterSpec.Builder(
                        alias(purpose),
                        KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                    )
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setKeySize(256)
                        .setRandomizedEncryptionRequired(true)
                        .build()
                    KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
                        .apply { init(spec) }
                        .generateKey()
                }
                KeyPurpose.INDEX -> {
                    val spec = KeyGenParameterSpec.Builder(alias(purpose), KeyProperties.PURPOSE_SIGN)
                        .build()
                    KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_HMAC_SHA256, PROVIDER)
                        .apply { init(spec) }
                        .generateKey()
                }
            }
        } catch (e: VaultError) {
            throw e
        } catch (e: Exception) {
            throw VaultError(VaultStatus.KEY_UNAVAILABLE)
        }
    }

    private fun key(purpose: KeyPurpose): SecretKey = try {
        keyStore().getKey(alias(purpose), null) as? SecretKey
            ?: throw VaultError(VaultStatus.KEY_LOST)
    } catch (e: VaultError) {
        throw e
    } catch (e: UnrecoverableKeyException) {
        throw VaultError(VaultStatus.KEY_LOST)
    } catch (e: Exception) {
        throw VaultError(VaultStatus.KEY_UNAVAILABLE)
    }

    override fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray {
        try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key(KeyPurpose.DATA))
            cipher.updateAAD(aad)
            val ct = cipher.doFinal(plaintext)
            val iv = cipher.iv
            if (iv == null || iv.size != IV_BYTES) throw VaultError(VaultStatus.KEY_UNAVAILABLE)
            return iv + ct
        } catch (e: VaultError) {
            throw e
        } catch (e: KeyPermanentlyInvalidatedException) {
            throw VaultError(VaultStatus.KEY_LOST)
        } catch (e: Exception) {
            throw VaultError(VaultStatus.KEY_UNAVAILABLE)
        }
    }

    override fun open(aad: ByteArray, iv: ByteArray, ciphertextAndTag: ByteArray): ByteArray {
        try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(
                Cipher.DECRYPT_MODE,
                key(KeyPurpose.DATA),
                GCMParameterSpec(TAG_BITS, iv),
            )
            cipher.updateAAD(aad)
            return cipher.doFinal(ciphertextAndTag)
        } catch (e: VaultError) {
            throw e
        } catch (e: AEADBadTagException) {
            throw VaultError(VaultStatus.AUTH_FAILED)
        } catch (e: KeyPermanentlyInvalidatedException) {
            throw VaultError(VaultStatus.KEY_LOST)
        } catch (e: GeneralSecurityException) {
            // Includes `BadPaddingException`/`IllegalBlockSizeException` raised for bad tags on
            // some providers: treat as authentication failure, not as key problems.
            throw VaultError(
                if (e is java.security.InvalidKeyException) VaultStatus.KEY_UNAVAILABLE
                else VaultStatus.AUTH_FAILED,
            )
        } catch (e: Exception) {
            throw VaultError(VaultStatus.KEY_UNAVAILABLE)
        }
    }

    override fun mac(data: ByteArray): ByteArray {
        try {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(key(KeyPurpose.INDEX))
            return mac.doFinal(data)
        } catch (e: VaultError) {
            throw e
        } catch (e: Exception) {
            throw VaultError(VaultStatus.KEY_UNAVAILABLE)
        }
    }

    /**
     * Deletes the data and index keys of **this scope only**. Destructive: stored records become
     * unreadable. Intended for the owner of an isolated scope (for example test cleanup), never for
     * normal operation.
     */
    fun deleteScopeKeys() {
        val ks = keyStore()
        for (p in KeyPurpose.values()) {
            if (ks.containsAlias(alias(p))) ks.deleteEntry(alias(p))
        }
    }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val TAG_BITS = 128
        const val IV_BYTES = 12
    }
}
