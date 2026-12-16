package com.qidicode.remote

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.webkit.JavascriptInterface
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * 设备令牌的安全存储（I4-A2，§1.5）。
 *
 * - 密钥：AndroidKeyStore 中 alias = `qidi_device_token_v1` 的 AES-256
 *   （AES/GCM/NoPadding，随机 IV，不需要用户认证）。
 * - 密文：SharedPreferences 只存 `ivBase64:ciphertextBase64`，明文令牌永不落盘。
 * - 任何异常（Key 失效 / 密文损坏 / 解密失败）都清空存储并返回 null / false，
 *   绝不把令牌写入日志，绝不向上抛异常。
 */
class SecureStore(context: Context) {

    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    /** 保存令牌；成功 true，任何失败 false（不抛异常）。 */
    fun saveToken(token: String): Boolean {
        if (token.isEmpty()) return false
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
            val ciphertext = cipher.doFinal(token.toByteArray(Charsets.UTF_8))
            val iv = cipher.iv
            prefs.edit()
                .putString(KEY_STORED_TOKEN, encode(iv) + ":" + encode(ciphertext))
                .apply()
            true
        } catch (_: Throwable) {
            // 写失败（含 Key 不可用）：清掉可能写了一半/损坏的数据，保持 fail-closed
            clearToken()
            false
        }
    }

    /** 读取令牌；无令牌或解密失败（Key 失效/密文损坏）时清空并返回 null。 */
    fun getToken(): String? {
        val stored = prefs.getString(KEY_STORED_TOKEN, null) ?: return null
        return try {
            val parts = stored.split(":", limit = 2)
            if (parts.size != 2) throw IllegalStateException("bad stored value")
            val iv = decode(parts[0])
            val ciphertext = decode(parts[1])
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(TAG_LENGTH_BITS, iv))
            String(cipher.doFinal(ciphertext), Charsets.UTF_8)
        } catch (_: Throwable) {
            // Key 失效或密文损坏：清空，返回 null，页面回落 localStorage
            clearToken()
            null
        }
    }

    /** 清空令牌（删除 Keystore 密钥 + 清 SharedPreferences）。 */
    fun clearToken() {
        try {
            keyStore.deleteEntry(KEY_ALIAS)
        } catch (_: Throwable) {
            // Key 可能已不存在，忽略
        }
        prefs.edit().remove(KEY_STORED_TOKEN).apply()
    }

    // ------------------------------------------------------------------ helpers

    private fun getOrCreateKey(): SecretKey {
        keyStore.getKey(KEY_ALIAS, null)?.let { return it as SecretKey }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build()
        )
        return generator.generateKey()
    }

    private fun encode(bytes: ByteArray): String =
        android.util.Base64.encodeToString(bytes, android.util.Base64.NO_WRAP)

    private fun decode(value: String): ByteArray =
        android.util.Base64.decode(value, android.util.Base64.DEFAULT)

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val TAG_LENGTH_BITS = 128
        private const val KEY_ALIAS = "qidi_device_token_v1"
        private const val PREFS_NAME = "qidi_secure_store"
        private const val KEY_STORED_TOKEN = "qidi_device_token_v1"
    }
}

/**
 * WebView JS 桥（注入名 `QidiSecureStore`，契约见 docs/mobile/i4-a2-pairing-keystore.md §1.5）：
 *
 * ```js
 * window.QidiSecureStore = {
 *   getToken(): string | null,
 *   saveToken(token: string): boolean,
 *   clearToken(): void
 * }
 * ```
 */
class SecureStoreBridge(private val store: SecureStore) {

    @JavascriptInterface
    fun getToken(): String? = store.getToken()

    @JavascriptInterface
    fun saveToken(token: String): Boolean = store.saveToken(token)

    @JavascriptInterface
    fun clearToken() = store.clearToken()
}
