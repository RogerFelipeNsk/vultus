package com.vultus.sdk.storage

import android.content.Context
import java.security.MessageDigest

/**
 * Production wiring of [AndroidTemplateVault]: private, backup-excluded storage
 * (`Context.noBackupFilesDir`), `AndroidKeyStore` keys and `Os.link` publishing.
 *
 * `scopeId` separates independent vaults of one app (for example per tenant or per user profile).
 * It must not contain personal identifiers: only its SHA-256 appears in aliases and paths.
 */
object AndroidTemplateVaults {
    /**
     * Opens (and, on first write, provisions) the vault of [scopeId]. [decorateKeys] lets a trusted
     * integrator wrap the key provider (for example for fault injection in tests).
     */
    @JvmStatic
    @JvmOverloads
    fun open(
        context: Context,
        scopeId: String,
        decorateKeys: (KeyProvider) -> KeyProvider = { it },
    ): AndroidTemplateVault =
        AndroidTemplateVault(
            context.noBackupFilesDir,
            scopeId,
            decorateKeys(AndroidKeyStoreProvider(scopeTag(scopeId))),
            AndroidFileOps(),
        )

    /** Lower-case SHA-256 hex digest of [scopeId] (64 chars). */
    @JvmStatic
    fun scopeTag(scopeId: String): String {
        val d = MessageDigest.getInstance("SHA-256").digest(scopeId.toByteArray(Charsets.UTF_8))
        return d.joinToString("") { "%02x".format(it) }
    }

    /** Whether the data and index keys of [scopeId] exist in `AndroidKeyStore`. */
    @JvmStatic
    fun keysPresent(scopeId: String): Pair<Boolean, Boolean> {
        val p = AndroidKeyStoreProvider(scopeTag(scopeId))
        return p.exists(KeyPurpose.DATA) to p.exists(KeyPurpose.INDEX)
    }

    /**
     * **Destructive.** Deletes the keys of [scopeId] only. Stored records become unreadable. Only
     * for the owner of an isolated scope (for example test cleanup).
     */
    @JvmStatic
    fun destroyScopeKeys(scopeId: String) = AndroidKeyStoreProvider(scopeTag(scopeId)).deleteScopeKeys()
}
