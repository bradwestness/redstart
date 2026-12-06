package cc.westness.redstart

import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Encrypts and decrypts workstation bearer tokens at rest using an AndroidKeyStore
 * AES-256-GCM key, with transparent read-and-migrate support for legacy plaintext entries.
 */
object TokenCipher {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "redstart_token_aes_gcm_v1"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val GCM_TAG_BITS = 128
    private const val PREFIX = "enc:v1:"

    fun isEncrypted(stored: String?): Boolean = stored?.startsWith(PREFIX) == true

    fun encrypt(plain: String?): String? {
        val clean = plain?.takeIf { it.isNotBlank() } ?: return null
        val key = getOrCreateKeystoreKey() ?: return clean
        return encryptWithKey(clean, key) ?: clean
    }

    fun decrypt(stored: String?): String? {
        val clean = stored?.takeIf { it.isNotBlank() } ?: return null
        if (!clean.startsWith(PREFIX)) return clean
        val key = getOrCreateKeystoreKey() ?: return null
        return decryptWithKey(clean, key)
    }

    fun readAndMigrate(prefs: SharedPreferences, key: String): String? {
        val raw = prefs.getString(key, null)?.takeIf { it.isNotBlank() } ?: return null
        if (isEncrypted(raw)) {
            return decrypt(raw)
        }
        val encrypted = encrypt(raw)
        if (encrypted != null && isEncrypted(encrypted)) {
            prefs.edit().putString(key, encrypted).apply()
        }
        return raw
    }

    fun writeEncrypted(editor: SharedPreferences.Editor, key: String, plain: String?) {
        val clean = plain?.takeIf { it.isNotBlank() }
        if (clean == null) {
            editor.remove(key)
        } else {
            editor.putString(key, encrypt(clean))
        }
    }

    internal fun encryptWithKey(plain: String, key: SecretKey): String? = runCatching {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
        val enc = Base64.getEncoder()
        "$PREFIX${enc.encodeToString(iv)}:${enc.encodeToString(ciphertext)}"
    }.getOrNull()

    internal fun decryptWithKey(stored: String, key: SecretKey): String? {
        if (!stored.startsWith(PREFIX)) return stored.takeIf { it.isNotBlank() }
        val payload = stored.removePrefix(PREFIX)
        val sep = payload.indexOf(':')
        if (sep <= 0 || sep >= payload.lastIndex) return null
        return runCatching {
            val dec = Base64.getDecoder()
            val iv = dec.decode(payload.substring(0, sep))
            val ciphertext = dec.decode(payload.substring(sep + 1))
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ciphertext), Charsets.UTF_8)
        }.getOrNull()
    }

    private fun getOrCreateKeystoreKey(): SecretKey? = runCatching {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGen.init(spec)
        keyGen.generateKey()
    }.getOrNull()
}
