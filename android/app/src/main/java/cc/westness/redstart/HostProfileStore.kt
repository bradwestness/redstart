package cc.westness.redstart

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/**
 * First-class persisted profile for a single `redstart-server` host.
 *
 * Every per-host setting (URL, encrypted bearer token, working directories, per-agent session
 * pointers, pinned/archived caches, and MCP/directory overrides) lives here keyed by [id],
 * keeping hosts cleanly isolated while sharing device-global UI/voice preferences.
 */
data class SavedHostProfile(
    val id: String,
    val serverHostId: String? = null,
    val name: String,
    val baseUrl: String,
    val defaultCwd: String = ".",
    val token: String = "",
    val lastAgentId: String? = null,
    val lastSessionId: String? = null,
    val lastSessionsByAgent: Map<String, String> = emptyMap(),
    val recentCwds: List<String> = emptyList(),
    val additionalDirs: String = "",
    val mcpServersRaw: String = "",
    val pinnedSessionIds: Set<String> = emptySet(),
    val archivedSessionIds: Set<String> = emptySet(),
    val busySendMode: String? = null,
    val tailnetDnsName: String? = null,
    val lastConnectedAtMs: Long = 0L,
) {
    /** Active WebSocket URL targeting [lastAgentId] (or default agent when null). */
    val url: String
        get() = ServerUrlResolver.wsUrlForHostAndAgent(baseUrl, lastAgentId)

    /** Compatibility alias for UI components reading the host's default working directory. */
    val cwd: String
        get() = defaultCwd

    override fun toString(): String =
        "SavedHostProfile(id=$id, serverHostId=$serverHostId, name=$name, baseUrl=$baseUrl, " +
            "defaultCwd=$defaultCwd, token=[REDACTED], lastAgentId=$lastAgentId)"
}

data class HostRegistryState(
    val activeHostId: String = "",
    val hosts: List<SavedHostProfile> = emptyList(),
) {
    val activeHost: SavedHostProfile?
        get() = hosts.firstOrNull { it.id == activeHostId } ?: hosts.firstOrNull()
}

/**
 * Manages persisted multi-host profiles in SharedPreferences and performs zero-loss migration
 * from legacy single-host installs (`hosts_schema_version < 2`).
 */
internal object HostProfileStore {
    const val SCHEMA_VERSION_KEY = "hosts_schema_version"
    const val CURRENT_SCHEMA_VERSION = 2
    const val PROFILES_V2_KEY = "host_profiles_v2_json"
    const val ACTIVE_HOST_ID_KEY = "active_host_id"
    const val LEGACY_SEARCH_HOST_ID_KEY = "legacy_search_migration_host_id"
    const val MAX_SAVED_HOSTS = 32
    const val MAX_RECENT_CWDS = 12

    private const val LEGACY_SESSION_PREFIX = "session_id_"
    private val storeLock = Any()

    fun loadAndMigrate(prefs: SharedPreferences): HostRegistryState = synchronized(storeLock) {
        val version = prefs.getInt(SCHEMA_VERSION_KEY, 1)
        if (version >= CURRENT_SCHEMA_VERSION) {
            loadV2Locked(prefs)
        } else {
            migrateFromLegacyV1Locked(prefs)
        }
    }

    fun legacySearchHostId(prefs: SharedPreferences): String? = synchronized(storeLock) {
        prefs.getString(LEGACY_SEARCH_HOST_ID_KEY, null)?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun clearLegacySearchHostId(prefs: SharedPreferences) {
        synchronized(storeLock) {
            if (prefs.contains(LEGACY_SEARCH_HOST_ID_KEY)) {
                prefs.edit().remove(LEGACY_SEARCH_HOST_ID_KEY).apply()
            }
        }
    }

    fun saveRegistry(prefs: SharedPreferences, state: HostRegistryState) {
        synchronized(storeLock) {
            saveRegistryLocked(prefs, state)
        }
    }

    private fun saveRegistryLocked(prefs: SharedPreferences, state: HostRegistryState) {
        val trimmedHosts = state.hosts.take(MAX_SAVED_HOSTS)
        val validActive = trimmedHosts.firstOrNull { it.id == state.activeHostId }?.id
            ?: trimmedHosts.firstOrNull()?.id.orEmpty()
        prefs.edit()
            .putInt(SCHEMA_VERSION_KEY, CURRENT_SCHEMA_VERSION)
            .putString(PROFILES_V2_KEY, serializeProfiles(trimmedHosts))
            .putString(ACTIVE_HOST_ID_KEY, validActive)
            .apply()
    }

    fun acceptNonCollidingServerHostId(
        hosts: List<SavedHostProfile>,
        selfId: String?,
        canonicalBaseUrl: String,
        candidate: String?,
    ): String? {
        val clean = candidate?.trim()?.takeIf { it.isNotBlank() } ?: return null
        val collides = hosts.any { other ->
            other.id != selfId &&
                other.serverHostId == clean &&
                !ServerUrlResolver.isSameHostTarget(other.baseUrl, canonicalBaseUrl)
        }
        return if (collides) null else clean
    }

    fun findMatchingHost(
        hosts: List<SavedHostProfile>,
        hostId: String? = null,
        serverHostId: String? = null,
        url: String? = null,
    ): SavedHostProfile? {
        val cleanId = hostId?.trim().orEmpty()
        if (cleanId.isNotEmpty()) {
            hosts.firstOrNull { it.id == cleanId }?.let { return it }
        }
        val cleanUrl = url?.trim().orEmpty()
        if (cleanUrl.isNotEmpty()) {
            if (ServerUrlResolver.parseValidatedWsUri(cleanUrl) == null) return null
            val canonical = ServerUrlResolver.canonicalHostBaseUrl(cleanUrl)
            hosts.firstOrNull {
                ServerUrlResolver.canonicalHostBaseUrl(it.baseUrl).equals(canonical, ignoreCase = true)
            }?.let { return it }
            // Do not match across different canonical origins/subpaths solely via unverified serverHostId.
            return null
        }
        val cleanServerId = serverHostId?.trim().orEmpty()
        if (cleanServerId.isNotEmpty()) {
            hosts.firstOrNull { it.serverHostId.equals(cleanServerId, ignoreCase = false) }?.let { return it }
        }
        return null
    }

    fun resolveHostById(prefs: SharedPreferences, hostId: String): SavedHostProfile? {
        if (hostId.isBlank()) return null
        val registry = loadAndMigrate(prefs)
        return registry.hosts.firstOrNull { it.id == hostId }
            ?: registry.hosts.firstOrNull { it.serverHostId == hostId }
    }

    fun resolveHostByQuery(hosts: List<SavedHostProfile>, query: String): SavedHostProfile? {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) return null
        return hosts.firstOrNull { it.id == trimmed }
            ?: hosts.firstOrNull { it.serverHostId == trimmed }
            ?: hosts.firstOrNull { it.name.equals(trimmed, ignoreCase = true) }
            ?: hosts.firstOrNull { it.tailnetDnsName?.equals(trimmed, ignoreCase = true) == true }
            ?: hosts.firstOrNull { ServerUrlResolver.isSameHostTarget(it.baseUrl, trimmed) }
    }

    fun upsertHost(
        hosts: List<SavedHostProfile>,
        profile: SavedHostProfile,
    ): List<SavedHostProfile> {
        val canonicalBase = ServerUrlResolver.canonicalHostBaseUrl(profile.baseUrl)
        val normalized = profile.copy(
            id = profile.id.ifBlank { UUID.randomUUID().toString() },
            name = profile.name.trim().ifBlank { ServerUrlResolver.defaultHostNameForUrl(canonicalBase) },
            baseUrl = canonicalBase,
            defaultCwd = profile.defaultCwd.trim().ifBlank { "." },
            recentCwds = mergeRecentCwds(profile.defaultCwd, profile.recentCwds),
        )
        val filtered = hosts.filterNot { existing ->
            existing.id == normalized.id ||
                ServerUrlResolver.canonicalHostBaseUrl(existing.baseUrl).equals(canonicalBase, ignoreCase = true)
        }
        return (listOf(normalized) + filtered).take(MAX_SAVED_HOSTS)
    }

    fun updateHostById(
        hosts: List<SavedHostProfile>,
        hostId: String,
        transform: (SavedHostProfile) -> SavedHostProfile,
    ): List<SavedHostProfile> = hosts.map { if (it.id == hostId) transform(it) else it }

    fun removeHost(state: HostRegistryState, hostId: String): HostRegistryState {
        val remaining = state.hosts.filterNot { it.id == hostId }
        val nextActive = if (state.activeHostId == hostId) {
            remaining.maxByOrNull { it.lastConnectedAtMs }?.id.orEmpty()
        } else {
            state.activeHostId
        }
        return HostRegistryState(activeHostId = nextActive, hosts = remaining)
    }

    internal fun canonicalCwdKey(path: String): String =
        path.trim()
            .replace(Regex("^/private(?=/(?:tmp|var|etc)(?:/|$))"), "")
            .replace(Regex("^/var/home(?=/|$)"), "/home")
            .trimEnd('/', '\\')

    fun mergeRecentCwds(cwd: String, existing: List<String>): List<String> {
        val trimmed = cwd.trim()
        val combined = if (trimmed.isNotEmpty() && trimmed != ".") {
            listOf(trimmed) + existing
        } else {
            existing.ifEmpty { listOfNotNull(trimmed.takeIf { it.isNotEmpty() }) }
        }
        return combined.map { it.trim() }.filter { it.isNotEmpty() }.distinctBy(::canonicalCwdKey).take(MAX_RECENT_CWDS)
    }

    private fun loadV2Locked(prefs: SharedPreferences): HostRegistryState {
        val raw = prefs.getString(PROFILES_V2_KEY, null)
        var needsResave = false
        val parsed = if (raw.isNullOrBlank()) {
            emptyList()
        } else {
            deserializeProfiles(raw) { needsResave = true }
        }
        val storedActive = prefs.getString(ACTIVE_HOST_ID_KEY, "").orEmpty()
        val activeId = parsed.firstOrNull { it.id == storedActive }?.id
            ?: parsed.firstOrNull()?.id.orEmpty()
        val state = HostRegistryState(activeHostId = activeId, hosts = parsed)
        if (needsResave || (activeId != storedActive && parsed.isNotEmpty())) {
            saveRegistryLocked(prefs, state)
        }
        return state
    }

    private fun migrateFromLegacyV1Locked(prefs: SharedPreferences): HostRegistryState {
        val legacyUrl = prefs.getString("url", "").orEmpty().trim()
        val legacySessionKeys = ArrayList<String>()
        val legacyAgentSessions = scanLegacyAgentSessions(prefs, legacySessionKeys)
        val mergedByBase = mergeLegacySavedHosts(prefs)

        if (legacyUrl.isNotEmpty()) {
            val activeProfile = buildMigratedActiveProfile(prefs, legacyUrl, legacyAgentSessions, mergedByBase)
            val activeKey = activeProfile.baseUrl.lowercase()
            mergedByBase.remove(activeKey)
            val ordered = (listOf(activeProfile) + mergedByBase.values).take(MAX_SAVED_HOSTS)
            val migrated = HostRegistryState(activeHostId = activeProfile.id, hosts = ordered)
            commitMigrationAtomically(prefs, migrated, legacySessionKeys)
            return migrated
        }

        val ordered = mergedByBase.values.toList().take(MAX_SAVED_HOSTS)
        val migrated = HostRegistryState(activeHostId = ordered.firstOrNull()?.id.orEmpty(), hosts = ordered)
        commitMigrationAtomically(prefs, migrated, legacySessionKeys)
        return migrated
    }

    private fun scanLegacyAgentSessions(
        prefs: SharedPreferences,
        keysOut: MutableList<String>,
    ): Map<String, String> {
        val result = LinkedHashMap<String, String>()
        prefs.all.forEach { (k, v) ->
            if (k.startsWith(LEGACY_SESSION_PREFIX)) {
                keysOut.add(k)
                val agentId = k.removePrefix(LEGACY_SESSION_PREFIX).trim()
                val sid = (v as? String)?.trim().orEmpty()
                if (agentId.isNotEmpty() && sid.isNotEmpty()) result[agentId] = sid
            }
        }
        return result
    }

    private fun mergeLegacySavedHosts(prefs: SharedPreferences): LinkedHashMap<String, SavedHostProfile> {
        val mergedByBase = LinkedHashMap<String, SavedHostProfile>()
        loadLegacySavedHostEntries(prefs).forEach { entry ->
            val base = ServerUrlResolver.canonicalHostBaseUrl(entry.url)
            val key = base.lowercase()
            val inferredAgent = ServerUrlResolver.inferAgentIdFromUrl(entry.url)
            val existing = mergedByBase[key]
            mergedByBase[key] = if (existing == null) {
                SavedHostProfile(
                    id = UUID.randomUUID().toString(),
                    name = entry.name.trim().ifBlank { ServerUrlResolver.defaultHostNameForUrl(base) },
                    baseUrl = base,
                    defaultCwd = entry.cwd.trim().ifBlank { "." },
                    token = entry.token.orEmpty(),
                    lastAgentId = inferredAgent,
                    recentCwds = mergeRecentCwds(entry.cwd, emptyList()),
                )
            } else {
                existing.copy(
                    name = existing.name.ifBlank { entry.name },
                    defaultCwd = if (existing.defaultCwd == "." && entry.cwd.isNotBlank()) entry.cwd else existing.defaultCwd,
                    token = existing.token.ifBlank { entry.token.orEmpty() },
                    lastAgentId = existing.lastAgentId ?: inferredAgent,
                    recentCwds = mergeRecentCwds(entry.cwd, existing.recentCwds),
                )
            }
        }
        return mergedByBase
    }

    private fun buildMigratedActiveProfile(
        prefs: SharedPreferences,
        legacyUrl: String,
        legacyAgentSessions: Map<String, String>,
        mergedByBase: Map<String, SavedHostProfile>,
    ): SavedHostProfile {
        val activeBase = ServerUrlResolver.canonicalHostBaseUrl(legacyUrl)
        val existing = mergedByBase[activeBase.lowercase()]
        val legacyCwd = prefs.getString("cwd", ".").orEmpty().trim().ifBlank { "." }
        val legacyName = prefs.getString("host_name", "").orEmpty().trim()
        val legacyToken = TokenCipher.readAndMigrate(prefs, "token")
        val legacyRecentCwds = prefs.getString("recent_cwds", null).orEmpty()
            .lines().map { it.trim() }.filter { it.isNotEmpty() }
        return SavedHostProfile(
            id = existing?.id ?: UUID.randomUUID().toString(),
            name = legacyName.ifBlank { existing?.name?.takeIf { it.isNotBlank() } ?: ServerUrlResolver.defaultHostNameForUrl(activeBase) },
            baseUrl = activeBase,
            defaultCwd = legacyCwd,
            token = legacyToken.orEmpty().ifBlank { existing?.token.orEmpty() },
            lastAgentId = ServerUrlResolver.inferAgentIdFromUrl(legacyUrl) ?: existing?.lastAgentId,
            lastSessionId = prefs.getString("session_id", null)?.takeIf { it.isNotBlank() },
            lastSessionsByAgent = legacyAgentSessions,
            recentCwds = mergeRecentCwds(legacyCwd, legacyRecentCwds + existing?.recentCwds.orEmpty()),
            additionalDirs = prefs.getString("additional_dirs", "").orEmpty(),
            mcpServersRaw = prefs.getString("mcp_servers", "").orEmpty(),
            pinnedSessionIds = prefs.getStringSet("pinned_session_ids", emptySet())?.toSet().orEmpty(),
            archivedSessionIds = prefs.getStringSet("archived_session_ids", emptySet())?.toSet().orEmpty(),
            busySendMode = prefs.getString("busy_send_mode", null)?.takeIf { it.isNotBlank() },
            lastConnectedAtMs = System.currentTimeMillis(),
        )
    }

    private fun commitMigrationAtomically(
        prefs: SharedPreferences,
        migrated: HostRegistryState,
        legacySessionKeys: List<String>,
    ) {
        val editor = prefs.edit()
            .putInt(SCHEMA_VERSION_KEY, CURRENT_SCHEMA_VERSION)
            .putString(PROFILES_V2_KEY, serializeProfiles(migrated.hosts))
            .putString(ACTIVE_HOST_ID_KEY, migrated.activeHostId)
            .apply {
                if (migrated.activeHostId.isNotBlank()) {
                    putString(LEGACY_SEARCH_HOST_ID_KEY, migrated.activeHostId)
                }
            }
            .remove("url")
            .remove("host_name")
            .remove("cwd")
            .remove("token")
            .remove("session_id")
            .remove("additional_dirs")
            .remove("mcp_servers")
            .remove("recent_cwds")
            .remove("pinned_session_ids")
            .remove("archived_session_ids")
            .remove("saved_hosts_json")
        legacySessionKeys.forEach { editor.remove(it) }
        editor.commit()
    }

    private fun loadLegacySavedHostEntries(prefs: SharedPreferences): List<HostProfile> {
        val raw = prefs.getString("saved_hosts_json", null) ?: return emptyList()
        return runCatching {
            val arr = JSONArray(raw)
            buildList {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val u = obj.optString("url").trim()
                    if (u.isEmpty()) continue
                    val storedToken = obj.optString("token").takeIf { it.isNotBlank() }
                    add(
                        HostProfile(
                            name = obj.optString("name").ifBlank { ServerUrlResolver.defaultHostNameForUrl(u) },
                            url = u,
                            cwd = obj.optString("cwd").ifBlank { "." },
                            token = TokenCipher.decrypt(storedToken).orEmpty(),
                        ),
                    )
                }
            }
        }.getOrDefault(emptyList())
    }

    private fun serializeProfiles(hosts: List<SavedHostProfile>): String {
        val arr = JSONArray()
        hosts.take(MAX_SAVED_HOSTS).forEach { arr.put(serializeProfile(it)) }
        return arr.toString()
    }

    private fun serializeProfile(h: SavedHostProfile): JSONObject = JSONObject().apply {
        put("id", h.id)
        put("name", h.name)
        put("baseUrl", h.baseUrl)
        put("defaultCwd", h.defaultCwd)
        put("lastConnectedAtMs", h.lastConnectedAtMs)
        putIfNonBlank("serverHostId", h.serverHostId)
        putIfNonBlank("token", TokenCipher.encrypt(h.token))
        putIfNonBlank("lastAgentId", h.lastAgentId)
        putIfNonBlank("lastSessionId", h.lastSessionId)
        putIfNonBlank("additionalDirs", h.additionalDirs)
        putIfNonBlank("mcpServersRaw", h.mcpServersRaw)
        putIfNonBlank("busySendMode", h.busySendMode)
        putIfNonBlank("tailnetDnsName", h.tailnetDnsName)
        putMapIfNonEmpty("lastSessionsByAgent", h.lastSessionsByAgent)
        putCollectionIfNonEmpty("recentCwds", h.recentCwds.take(MAX_RECENT_CWDS))
        putCollectionIfNonEmpty("pinnedSessionIds", h.pinnedSessionIds)
        putCollectionIfNonEmpty("archivedSessionIds", h.archivedSessionIds)
    }

    private fun JSONObject.putIfNonBlank(key: String, value: String?) {
        if (!value.isNullOrBlank()) put(key, value)
    }

    private fun JSONObject.putMapIfNonEmpty(key: String, map: Map<String, String>) {
        if (map.isNotEmpty()) {
            put(key, JSONObject().apply { map.forEach { (k, v) -> put(k, v) } })
        }
    }

    private fun JSONObject.putCollectionIfNonEmpty(key: String, items: Collection<String>) {
        if (items.isNotEmpty()) put(key, JSONArray(items.toList()))
    }

    private fun deserializeProfiles(
        raw: String,
        onNeedsResave: () -> Unit,
    ): List<SavedHostProfile> = runCatching {
        val arr = JSONArray(raw)
        buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val base = obj.optString("baseUrl").trim()
                if (base.isEmpty()) continue
                val storedToken = obj.optString("token").takeIf { it.isNotBlank() }
                if (storedToken != null && !TokenCipher.isEncrypted(storedToken)) {
                    onNeedsResave()
                }
                val id = obj.optString("id").trim().ifBlank {
                    onNeedsResave()
                    UUID.randomUUID().toString()
                }
                val sessionsObj = obj.optJSONObject("lastSessionsByAgent")
                val sessionsMap = LinkedHashMap<String, String>()
                if (sessionsObj != null) {
                    val keys = sessionsObj.keys()
                    while (keys.hasNext()) {
                        val k = keys.next()
                        val v = sessionsObj.optString(k).trim()
                        if (k.isNotBlank() && v.isNotEmpty()) sessionsMap[k] = v
                    }
                }
                add(
                    SavedHostProfile(
                        id = id,
                        serverHostId = obj.optString("serverHostId").takeIf { it.isNotBlank() },
                        name = obj.optString("name").trim().ifBlank {
                            ServerUrlResolver.defaultHostNameForUrl(base)
                        },
                        baseUrl = ServerUrlResolver.canonicalHostBaseUrl(base),
                        defaultCwd = obj.optString("defaultCwd").trim().ifBlank { "." },
                        token = TokenCipher.decrypt(storedToken).orEmpty(),
                        lastAgentId = obj.optString("lastAgentId").takeIf { it.isNotBlank() },
                        lastSessionId = obj.optString("lastSessionId").takeIf { it.isNotBlank() },
                        lastSessionsByAgent = sessionsMap,
                        recentCwds = readStringList(obj.optJSONArray("recentCwds")).take(MAX_RECENT_CWDS),
                        additionalDirs = obj.optString("additionalDirs"),
                        mcpServersRaw = obj.optString("mcpServersRaw"),
                        pinnedSessionIds = readStringList(obj.optJSONArray("pinnedSessionIds")).toSet(),
                        archivedSessionIds = readStringList(obj.optJSONArray("archivedSessionIds")).toSet(),
                        busySendMode = obj.optString("busySendMode").takeIf { it.isNotBlank() },
                        tailnetDnsName = obj.optString("tailnetDnsName").takeIf { it.isNotBlank() },
                        lastConnectedAtMs = obj.optLong("lastConnectedAtMs", 0L),
                    ),
                )
            }
        }
    }.getOrDefault(emptyList())

    private fun readStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i).trim()
                if (value.isNotEmpty()) add(value)
            }
        }
    }
}
