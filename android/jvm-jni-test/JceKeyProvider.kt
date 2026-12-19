import com.vultus.sdk.storage.AuthenticationFailedException
import com.vultus.sdk.storage.KeyLostException
import com.vultus.sdk.storage.KeyProvider
import com.vultus.sdk.storage.KeyUnavailableException
import com.vultus.sdk.storage.KeyPurpose
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * **Host-test only** key provider using JCE AES-256-GCM / HMAC-SHA256 in memory. It is never
 * packaged in the AAR or in the AVD APK. Several vault instances may share one [KeyModel] to
 * imitate several `AndroidKeyStore` clients of the same app.
 */
class KeyModel {
    val keys = HashMap<KeyPurpose, SecretKey>()
    val failSeal = AtomicBoolean(false)
    val throwRuntime = AtomicBoolean(false)
}

class JceKeyProvider(val model: KeyModel = KeyModel()) : KeyProvider {
    override fun exists(purpose: KeyPurpose): Boolean = synchronized(model) { model.keys.containsKey(purpose) }

    override fun create(purpose: KeyPurpose) {
        synchronized(model) {
            if (model.keys.containsKey(purpose)) return
            val algo = if (purpose == KeyPurpose.DATA) "AES" else "HmacSHA256"
            val gen = KeyGenerator.getInstance(algo)
            if (purpose == KeyPurpose.DATA) gen.init(256)
            model.keys[purpose] = gen.generateKey()
        }
    }

    fun drop(purpose: KeyPurpose) = synchronized(model) { model.keys.remove(purpose) }

    private fun key(p: KeyPurpose): SecretKey = synchronized(model) {
        model.keys[p] ?: throw KeyLostException()
    }

    override fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray {
        if (model.throwRuntime.get()) throw IllegalStateException("SENSITIVE_TEST_789")
        if (model.failSeal.get()) throw KeyUnavailableException()
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, key(KeyPurpose.DATA))
        c.updateAAD(aad)
        val ct = c.doFinal(plaintext)
        require(c.iv.size == 12)
        return c.iv + ct
    }

    override fun open(aad: ByteArray, iv: ByteArray, ciphertextAndTag: ByteArray): ByteArray {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE, key(KeyPurpose.DATA), GCMParameterSpec(128, iv))
        c.updateAAD(aad)
        try {
            return c.doFinal(ciphertextAndTag)
        } catch (e: AEADBadTagException) {
            throw AuthenticationFailedException()
        }
    }

    override fun mac(data: ByteArray): ByteArray {
        val m = Mac.getInstance("HmacSHA256")
        m.init(key(KeyPurpose.INDEX))
        return m.doFinal(data)
    }
}
