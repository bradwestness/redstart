package cc.westness.redstart

import android.app.Activity
import android.app.KeyguardManager
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Build
import android.os.Bundle
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Security validation helpers for exported Activity intents, shared URIs, and untrusted input text.
 */
object IntentSecurityHelper {
    const val EXTRA_INTERNAL_NONCE = "cc.westness.redstart.EXTRA_INTERNAL_NONCE"
    internal const val SHORTCUT_ID_QUICK_VOICE = "quick_voice"
    internal const val SHORTCUT_ID_NEW_SESSION = "new_session"
    private const val PREFS_NAME = "redstart_prefs"
    private const val PREF_INTERNAL_NONCE = "internal_intent_nonce"
    private const val NONCE_BYTES = 24

    private val nonceLock = Any()

    @Volatile
    private var cachedNonce: String? = null

    fun internalNonce(context: Context): String {
        cachedNonce?.let { return it }
        return synchronized(nonceLock) {
            cachedNonce?.let { return it }
            val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            val existing = prefs.getString(PREF_INTERNAL_NONCE, null)?.takeIf { it.length >= 16 }
            val resolved = existing ?: generateRandomNonce().also { created ->
                prefs.edit().putString(PREF_INTERNAL_NONCE, created).apply()
            }
            cachedNonce = resolved
            resolved
        }
    }

    fun stampInternalIntent(context: Context, intent: Intent): Intent =
        intent.putExtra(EXTRA_INTERNAL_NONCE, internalNonce(context))

    fun hasValidInternalNonce(context: Context, intent: Intent?): Boolean {
        val provided = intent?.getStringExtra(EXTRA_INTERNAL_NONCE)?.takeIf { it.isNotEmpty() } ?: return false
        val expected = internalNonce(context)
        return MessageDigest.isEqual(
            provided.toByteArray(Charsets.UTF_8),
            expected.toByteArray(Charsets.UTF_8),
        )
    }

    internal fun hmacTag(context: Context, payload: String): String {
        val keyBytes = internalNonce(context).toByteArray(Charsets.UTF_8)
        val mac = Mac.getInstance("HmacSHA256").apply {
            init(SecretKeySpec(keyBytes, "HmacSHA256"))
        }
        val digest = mac.doFinal(payload.toByteArray(Charsets.UTF_8))
        return Base64.getUrlEncoder().withoutPadding().encodeToString(digest)
    }

    internal fun hasValidHmacTag(context: Context, payload: String, tag: String?): Boolean {
        if (tag.isNullOrEmpty()) return false
        val expected = hmacTag(context, payload)
        return MessageDigest.isEqual(
            tag.toByteArray(Charsets.UTF_8),
            expected.toByteArray(Charsets.UTF_8),
        )
    }

    internal fun isActionBlockedByLockscreen(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) return false
        val km = context.getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager ?: return false
        return km.isDeviceLocked
    }

    fun publishDynamicShortcuts(context: Context) {
        val manager = context.getSystemService(ShortcutManager::class.java) ?: return
        val voiceIntent = stampInternalIntent(
            context,
            Intent(context, MainActivity::class.java).setAction(MainActivity.ACTION_QUICK_VOICE),
        )
        val newSessionIntent = stampInternalIntent(
            context,
            Intent(context, MainActivity::class.java).setAction(MainActivity.ACTION_NEW_SESSION),
        )
        val shortcuts = listOf(
            ShortcutInfo.Builder(context, SHORTCUT_ID_QUICK_VOICE)
                .setShortLabel(context.getString(R.string.shortcut_voice_short))
                .setLongLabel(context.getString(R.string.shortcut_voice_long))
                .setIcon(Icon.createWithResource(context, R.drawable.ic_qs_mic))
                .setIntent(voiceIntent)
                .build(),
            ShortcutInfo.Builder(context, SHORTCUT_ID_NEW_SESSION)
                .setShortLabel(context.getString(R.string.shortcut_new_session_short))
                .setLongLabel(context.getString(R.string.shortcut_new_session_long))
                .setIcon(Icon.createWithResource(context, R.drawable.ic_shortcut_add))
                .setIntent(newSessionIntent)
                .build(),
        )
        runCatching { manager.dynamicShortcuts = shortcuts }
    }

    fun isTrustedShortcutCaller(context: Context, intent: Intent?): Boolean =
        hasValidInternalNonce(context, intent)

    fun shouldConsumeLaunchIntent(savedInstanceState: Bundle?, intent: Intent?): Boolean {
        if (savedInstanceState != null || intent == null) return false
        return (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0
    }

    fun dispatchIncomingIntent(activity: Activity, intent: Intent?, vm: RedstartViewModel) {
        if (intent == null) return
        try {
            val notifSessionId = intent.getStringExtra(RedstartNotifications.EXTRA_SESSION_ID)
            if (!notifSessionId.isNullOrBlank()) {
                dispatchNotificationSessionIntent(activity, intent, notifSessionId, vm)
                return
            }
            val notifHostOnly = intent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID)
            if (!notifHostOnly.isNullOrBlank()) {
                dispatchNotificationHostOnlyIntent(activity, intent, notifHostOnly, vm)
                return
            }
            val data = intent.dataString
            if (data != null && dispatchDataUri(data, vm)) return
            when (intent.action) {
                MainActivity.ACTION_QUICK_VOICE -> if (isTrustedShortcutCaller(activity, intent)) vm.requestQuickVoice()
                MainActivity.ACTION_NEW_SESSION -> if (isTrustedShortcutCaller(activity, intent)) vm.startNewSession()
                Intent.ACTION_SEND -> dispatchSendIntent(activity, intent, vm)
            }
        } catch (_: RuntimeException) {
            // Ignore malformed or unparcelable untrusted external Intent extras (e.g. BadParcelableException).
        } finally {
            activity.setIntent(Intent(activity, MainActivity::class.java))
        }
    }

    private fun dispatchDataUri(data: String, vm: RedstartViewModel): Boolean {
        return when {
            data.startsWith("redstart://connect") -> { vm.handleExternalPairingUri(data); true }
            data.startsWith("redstart://trigger") -> { vm.handleTriggerUri(data); true }
            data.startsWith("redstart://open") -> { dispatchOpenDeepLink(data, vm); true }
            else -> false
        }
    }

    internal data class OpenDeepLinkTarget(
        val hostId: String,
        val sessionId: String?,
        val agentId: String?,
    )

    internal fun parseOpenDeepLink(rawUri: String): OpenDeepLinkTarget? {
        val uri = runCatching { Uri.parse(rawUri) }.getOrNull() ?: return null
        if (!uri.scheme.equals("redstart", ignoreCase = true) ||
            !uri.host.equals("open", ignoreCase = true)
        ) {
            return null
        }
        val hostId = uri.getQueryParameter("host_id")?.trim().orEmpty()
        if (hostId.isEmpty() || hostId.length > 128 || containsForbiddenChars(hostId)) return null
        val rawSession = uri.getQueryParameter("session_id")?.trim().orEmpty()
        if (rawSession.length > 256 || containsForbiddenChars(rawSession)) return null
        val rawAgent = uri.getQueryParameter("agent_id")?.trim().orEmpty()
        if (rawAgent.isNotEmpty() && !ServerUrlResolver.isValidAgentSegment(rawAgent)) return null
        return OpenDeepLinkTarget(
            hostId = hostId,
            sessionId = rawSession.takeIf { it.isNotEmpty() },
            agentId = rawAgent.takeIf { it.isNotEmpty() },
        )
    }

    private fun dispatchOpenDeepLink(rawUri: String, vm: RedstartViewModel) {
        val target = parseOpenDeepLink(rawUri) ?: return
        if (target.sessionId != null) {
            vm.selectHostAndSession(target.hostId, target.sessionId, null, target.agentId)
        } else {
            val matched = HostProfileStore.findMatchingHost(
                hosts = vm.state.value.savedHosts,
                hostId = target.hostId,
                serverHostId = target.hostId,
            ) ?: return
            if (matched.id != vm.state.value.activeHostId) {
                vm.selectHostProfile(matched)
            }
        }
    }

    private fun dispatchNotificationHostOnlyIntent(
        activity: Activity,
        intent: Intent,
        notifHostId: String,
        vm: RedstartViewModel,
    ) {
        if (!hasValidInternalNonce(activity, intent)) return
        val matched = HostProfileStore.findMatchingHost(
            hosts = vm.state.value.savedHosts,
            hostId = notifHostId,
            serverHostId = notifHostId,
        ) ?: return
        if (matched.id != vm.state.value.activeHostId) {
            vm.selectHostProfile(matched)
        }
    }

    private fun dispatchNotificationSessionIntent(
        activity: Activity,
        intent: Intent,
        notifSessionId: String,
        vm: RedstartViewModel,
    ) {
        if (!hasValidInternalNonce(activity, intent)) return
        val notifHostId = intent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID)
        val rawAgentId = intent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID)?.trim()
        if (!rawAgentId.isNullOrEmpty() && !ServerUrlResolver.isValidAgentSegment(rawAgentId)) return
        val notifAgentId = rawAgentId?.takeIf { it.isNotEmpty() }
        val replyDraft = intent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT)
            ?.let(NotificationQuickReply::sanitizeReplyText)
        vm.selectHostAndSession(notifHostId, notifSessionId, replyDraft, notifAgentId)
    }

    private fun dispatchSendIntent(activity: Activity, intent: Intent, vm: RedstartViewModel) {
        if (intent.type.orEmpty().startsWith("image/")) {
            val uri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            if (isSafeSharedImageUri(activity, uri) && uri != null) {
                vm.attachImageUri(uri)
            }
        }
        val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
        if (!sharedText.isNullOrBlank()) {
            vm.applySharedText(sharedText)
        }
    }

    fun isSafeSharedImageUri(context: Context, uri: Uri?): Boolean {
        if (!isSafeSharedImageUri(uri, context.packageName)) return false
        val authority = uri?.authority ?: return false
        val providerPkg = runCatching {
            context.packageManager.resolveContentProvider(authority, 0)?.packageName
        }.getOrNull()
        return providerPkg == null || !providerPkg.equals(context.packageName, ignoreCase = true)
    }

    fun isSafeSharedImageUri(uri: Uri?, packageName: String): Boolean {
        if (uri == null || packageName.isBlank()) return false
        if (!uri.scheme.equals(ContentResolver.SCHEME_CONTENT, ignoreCase = true)) return false
        val rawAuthority = uri.authority
        val encodedAuthority = uri.encodedAuthority
        if (rawAuthority.isNullOrBlank() || encodedAuthority.isNullOrBlank()) return false
        if ('@' in rawAuthority || '@' in encodedAuthority || !uri.userInfo.isNullOrEmpty()) return false
        if (rawAuthority.any { it.isWhitespace() }) return false
        val selfAuthority = "$packageName.fileprovider"
        if (rawAuthority.equals(selfAuthority, ignoreCase = true)) return false
        return !uri.host.equals(selfAuthority, ignoreCase = true)
    }

    fun containsForbiddenChars(text: String, allowNewlines: Boolean = false): Boolean {
        for (ch in text) {
            if (isForbiddenChar(ch, allowNewlines)) return true
        }
        return false
    }

    fun sanitizeSingleLineDisplay(text: String): String =
        text.filterNot { isForbiddenChar(it, allowNewlines = false) }.trim()

    fun sanitizeMultiLineDisplay(text: String): String =
        text.filterNot { isForbiddenChar(it, allowNewlines = true) }.trim()

    fun sanitizeNotificationLine(text: String): String =
        sanitizeSingleLineDisplay(text.replace(Regex("""\s+"""), " "))

    private fun isForbiddenChar(ch: Char, allowNewlines: Boolean): Boolean {
        val code = ch.code
        if (code in 0x202A..0x202E || code in 0x2066..0x2069 || code == 0x200E || code == 0x200F || code == 0x061C) {
            return true
        }
        if (code == 0x7F || code in 0x80..0x9F) return true
        if (code < 0x20) {
            return !(allowNewlines && (ch == '\n' || ch == '\r' || ch == '\t'))
        }
        return false
    }

    private fun generateRandomNonce(): String {
        val bytes = ByteArray(NONCE_BYTES)
        SecureRandom().nextBytes(bytes)
        return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
    }
}
