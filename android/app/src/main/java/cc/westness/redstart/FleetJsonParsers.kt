package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject

internal object FleetJsonParsers {
    fun parseFleetInbox(json: JSONObject): FleetInboxApiResult {
        val arr = json.optJSONArray("items") ?: JSONArray()
        val items = ArrayList<FleetAttentionItemUi>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val hostId = o.optString("host_id").trim()
            val hostName = o.optString("host_name").trim().ifBlank { hostId }
            val inner = AttentionInboxApi.parseInboxJson(
                JSONObject().put("items", JSONArray().put(o)),
            ).items.firstOrNull() ?: continue
            items.add(
                FleetAttentionItemUi(
                    hostId = hostId,
                    hostName = hostName,
                    hostWebUrl = o.optString("host_web_url").trim(),
                    hostWsUrl = o.optString("host_ws_url").trim(),
                    isSelf = o.optBoolean("is_self", false),
                    item = inner,
                ),
            )
        }
        return FleetInboxApiResult(
            items = items,
            hostCount = json.optInt("host_count", 1),
            reachableHosts = json.optInt("reachable_hosts", 1),
        )
    }

    fun parseFleetHealth(json: JSONObject): List<FleetHostHealthUi> {
        val arr = json.optJSONArray("hosts") ?: return emptyList()
        val out = ArrayList<FleetHostHealthUi>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val gpu = o.optJSONObject("gpu")
            out.add(
                FleetHostHealthUi(
                    peerId = o.optString("peer_id").ifBlank { o.optString("host_id") },
                    hostId = o.optString("host_id"),
                    hostName = o.optString("host_name", "Host"),
                    webUrl = o.optString("web_url"),
                    wsUrl = o.optString("ws_url"),
                    isSelf = o.optBoolean("is_self", false),
                    online = o.optBoolean("online", false),
                    latencyMs = optNullableLong(o, "latency_ms"),
                    serverVersion = optNonNullString(o, "server_version"),
                    latestVersion = optNonNullString(o, "latest_version"),
                    updateAvailable = o.optBoolean("update_available", false),
                    canSelfUpdate = o.optBoolean("can_self_update", false),
                    hostOs = optNonNullString(o, "host_os"),
                    cpuUsagePct = optNullableDouble(o, "cpu_usage_pct"),
                    memUsedMb = optNullableLong(o, "mem_used_mb"),
                    memTotalMb = optNullableLong(o, "mem_total_mb"),
                    gpuName = gpu?.let { optNonNullString(it, "name") },
                    gpuMemUsedMb = gpu?.let { optNullableLong(it, "mem_used_mb") },
                    gpuMemTotalMb = gpu?.let { optNullableLong(it, "mem_total_mb") },
                    activeTurns = o.optInt("active_turns", 0),
                    installedAgents = parseStringList(o.optJSONArray("installed_agents")),
                    runningAgents = parseStringList(o.optJSONArray("running_agents")),
                    canWake = o.optBoolean("can_wake", false),
                    macAddress = optNonNullString(o, "mac_address"),
                    error = optNonNullString(o, "error"),
                ),
            )
        }
        return out
    }

    fun parseFleetPeers(json: JSONObject): List<FleetPeerUi> {
        val arr = json.optJSONArray("peers") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let { add(parsePeerObject(it)) }
            }
        }
    }

    fun parsePeerObject(o: JSONObject): FleetPeerUi = FleetPeerUi(
        id = o.optString("id"),
        name = o.optString("name"),
        webUrl = o.optString("web_url"),
        wsUrl = o.optString("ws_url"),
        hostId = optNonNullString(o, "host_id"),
        tailnetDnsName = optNonNullString(o, "tailnet_dns_name"),
        hasToken = o.optBoolean("has_token", false),
        macAddress = optNonNullString(o, "mac_address"),
        wolBroadcast = optNonNullString(o, "wol_broadcast"),
        canWake = o.optBoolean("can_wake", false),
        enabled = o.optBoolean("enabled", true),
        source = optNonNullString(o, "source") ?: "manual",
        role = optNonNullString(o, "role"),
        tailscaleTags = parseStringList(o.optJSONArray("tailscale_tags")),
    )

    fun parseFleetSchedules(json: JSONObject): FleetSchedulesApiResult {
        val arr = json.optJSONArray("schedules") ?: JSONArray()
        val out = ArrayList<FleetScheduleItemUi>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val task = ScheduledTaskUi(
                id = o.optString("id"),
                name = o.optString("name"),
                prompt = o.optString("prompt"),
                cronExpr = o.optString("cron_expr"),
                agentId = optNonNullString(o, "agent_id"),
                cwd = o.optString("cwd", "."),
                reuseSession = o.optBoolean("reuse_session", false),
                enabled = o.optBoolean("enabled", true),
                lastRunAt = optNullableLong(o, "last_run_at"),
                lastStatus = optNonNullString(o, "last_status"),
                lastError = optNonNullString(o, "last_error"),
                lastSessionId = optNonNullString(o, "last_session_id"),
                lastPreview = optNonNullString(o, "last_preview"),
                nextRunAt = optNullableLong(o, "next_run_at"),
            )
            out.add(
                FleetScheduleItemUi(
                    hostId = o.optString("host_id"),
                    hostName = o.optString("host_name", "Host"),
                    hostWebUrl = o.optString("host_web_url"),
                    isSelf = o.optBoolean("is_self", false),
                    task = task,
                ),
            )
        }
        return FleetSchedulesApiResult(
            schedules = out,
            hostCount = json.optInt("host_count", 1),
            reachableHosts = json.optInt("reachable_hosts", 1),
        )
    }

    fun parseFleetSearch(json: JSONObject): FleetSearchApiResult {
        val arr = json.optJSONArray("hits") ?: JSONArray()
        val out = ArrayList<FleetSearchHitUi>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            out.add(
                FleetSearchHitUi(
                    hostId = o.optString("host_id"),
                    hostName = o.optString("host_name", "Host"),
                    hostWebUrl = o.optString("host_web_url"),
                    hostWsUrl = o.optString("host_ws_url"),
                    isSelf = o.optBoolean("is_self", false),
                    sessionId = o.optString("session_id"),
                    agentId = optNonNullString(o, "agent_id"),
                    sessionTitle = optNonNullString(o, "session_title"),
                    cwd = optNonNullString(o, "cwd"),
                    snippet = o.optString("snippet"),
                ),
            )
        }
        return FleetSearchApiResult(hits = out, searchedHosts = json.optInt("searched_hosts", 1))
    }

    private fun optNonNullString(o: JSONObject, key: String): String? =
        if (o.has(key) && !o.isNull(key)) o.optString(key).takeIf { it.isNotBlank() && it != "null" } else null

    private fun optNullableLong(o: JSONObject, key: String): Long? =
        if (o.has(key) && !o.isNull(key)) o.optLong(key) else null

    private fun optNullableDouble(o: JSONObject, key: String): Double? =
        if (o.has(key) && !o.isNull(key)) o.optDouble(key) else null

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val s = arr.optString(i).trim()
                if (s.isNotEmpty()) add(s)
            }
        }
    }
}
