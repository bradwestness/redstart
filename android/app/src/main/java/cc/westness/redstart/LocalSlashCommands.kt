package cc.westness.redstart

import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo

internal val LOCAL_SLASH_COMMANDS: List<SlashCommandInfo> = listOf(
    SlashCommandInfo("/clear", "Archive current session and start a fresh one"),
    SlashCommandInfo("/new", "Start a fresh session in this directory (or /new <path>)"),
    SlashCommandInfo("/usage", "Inspect context window, token breakdown, and account quota"),
    SlashCommandInfo("/diff", "Open workspace Git changes and diffs"),
    SlashCommandInfo("/status", "Open host telemetry (CPU, RAM, disk, GPUs)"),
    SlashCommandInfo("/rename", "Rename the current session (/rename <title>)"),
    SlashCommandInfo("/export", "Export current session as Markdown"),
    SlashCommandInfo("/model", "Open model picker or switch (/model <name>)"),
    SlashCommandInfo("/pin", "Pin or unpin the current session"),
    SlashCommandInfo("/fork", "Fork the current session into a new branch"),
    SlashCommandInfo("/handoff", "Continue this session with another local or remote agent"),
    SlashCommandInfo("/shell", "Open end-to-end encrypted, agent-blind Private Shell"),
    SlashCommandInfo("/tasks", "Open scheduled tasks"),
)

internal fun mergeSlashCommands(agentCommands: List<SlashCommandInfo>): List<SlashCommandInfo> {
    val seen = LinkedHashSet<String>()
    val merged = ArrayList<SlashCommandInfo>(LOCAL_SLASH_COMMANDS.size + agentCommands.size)
    for (cmd in LOCAL_SLASH_COMMANDS) {
        if (seen.add(cmd.name.lowercase())) merged += cmd
    }
    for (cmd in agentCommands) {
        if (cmd.name.isNotBlank() && seen.add(cmd.name.lowercase())) merged += cmd
    }
    return merged
}

internal sealed interface LocalSlashAction {
    data object Clear : LocalSlashAction
    data class NewSession(val cwd: String?) : LocalSlashAction
    data object OpenUsage : LocalSlashAction
    data object OpenDiff : LocalSlashAction
    data object OpenStatus : LocalSlashAction
    data class Rename(val title: String?) : LocalSlashAction
    data object Export : LocalSlashAction
    data class Model(val query: String?) : LocalSlashAction
    data object TogglePin : LocalSlashAction
    data object Fork : LocalSlashAction
    data object Handoff : LocalSlashAction
    data class OpenPrivateShell(val cwd: String?) : LocalSlashAction
    data object OpenTasks : LocalSlashAction
}

internal fun parseLocalSlashCommand(rawInput: String): LocalSlashAction? {
    val trimmed = rawInput.trim()
    if (!trimmed.startsWith("/")) return null
    val wsIdx = trimmed.indexOfFirst { it.isWhitespace() }
    val head = (if (wsIdx >= 0) trimmed.substring(0, wsIdx) else trimmed).lowercase()
    val arg = if (wsIdx >= 0) trimmed.substring(wsIdx + 1).trim().ifEmpty { null } else null
    return when (head) {
        "/clear" -> LocalSlashAction.Clear
        "/new" -> LocalSlashAction.NewSession(arg)
        "/usage", "/cost", "/context" -> LocalSlashAction.OpenUsage
        "/diff" -> LocalSlashAction.OpenDiff
        "/status" -> LocalSlashAction.OpenStatus
        "/rename" -> LocalSlashAction.Rename(arg)
        "/export" -> LocalSlashAction.Export
        "/model" -> LocalSlashAction.Model(arg)
        "/pin" -> LocalSlashAction.TogglePin
        "/fork" -> LocalSlashAction.Fork
        "/handoff" -> LocalSlashAction.Handoff
        "/shell", "/pty", "/terminal" -> LocalSlashAction.OpenPrivateShell(arg)
        "/tasks", "/schedules" -> LocalSlashAction.OpenTasks
        else -> null
    }
}

internal fun findModelConfigOption(options: List<ConfigOptionInfo>): ConfigOptionInfo? =
    options.firstOrNull {
        it.category.equals("model", ignoreCase = true) ||
            it.id.equals("model", ignoreCase = true) ||
            it.name.contains("model", ignoreCase = true)
    }

internal fun matchConfigChoice(option: ConfigOptionInfo, query: String): ConfigOptionChoice? {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return null
    return option.options.firstOrNull {
        it.value.equals(q, ignoreCase = true) || it.name.equals(q, ignoreCase = true)
    } ?: option.options.firstOrNull {
        it.value.lowercase().contains(q) || it.name.lowercase().contains(q)
    }
}

internal data class LocalSlashCallbacks(
    val onOpenUsage: () -> Unit,
    val onOpenWorkspaceTab: (Int) -> Unit,
    val onOpenConfigOption: (ConfigOptionInfo) -> Unit,
    val onOpenSchedules: () -> Unit,
    val onOpenHandoff: () -> Unit = {},
    val onOpenPrivateShell: (String?) -> Unit = {},
    val onExport: () -> Unit,
)

internal fun dispatchLocalSlashAction(
    action: LocalSlashAction,
    state: RedstartUiState,
    vm: RedstartViewModel,
    callbacks: LocalSlashCallbacks,
) {
    when (action) {
        LocalSlashAction.Clear -> vm.clearCurrentSession()
        is LocalSlashAction.NewSession -> vm.startNewSessionInCwd(action.cwd ?: state.cwd)
        LocalSlashAction.OpenUsage -> callbacks.onOpenUsage()
        LocalSlashAction.OpenDiff -> callbacks.onOpenWorkspaceTab(0)
        LocalSlashAction.OpenStatus -> callbacks.onOpenWorkspaceTab(3)
        is LocalSlashAction.Rename -> {
            val title = action.title
            if (title.isNullOrBlank()) {
                vm.showBannerNotice("Usage: /rename <new session title>")
            } else {
                vm.renameCurrentSession(title)
            }
        }
        LocalSlashAction.Export -> callbacks.onExport()
        is LocalSlashAction.Model -> handleAndroidModelCommand(action.query, state, vm, callbacks)
        LocalSlashAction.TogglePin -> currentSessionInfo(state)?.let(vm::togglePinSession)
        LocalSlashAction.Fork -> currentSessionInfo(state)?.let(vm::forkSession)
        LocalSlashAction.Handoff -> callbacks.onOpenHandoff()
        is LocalSlashAction.OpenPrivateShell -> callbacks.onOpenPrivateShell(action.cwd)
        LocalSlashAction.OpenTasks -> callbacks.onOpenSchedules()
    }
}

private fun currentSessionInfo(state: RedstartUiState): SessionInfo? {
    val sid = state.sessionId ?: return null
    return state.sessions.firstOrNull { it.id == sid } ?: SessionInfo(id = sid, title = null, cwd = state.cwd)
}

internal fun mergeSessionsPreservingActive(
    remote: List<SessionInfo>,
    existing: List<SessionInfo>,
    activeSessionId: String?,
    activeCwd: String?,
): List<SessionInfo> {
    if (activeSessionId.isNullOrBlank() || remote.any { it.id == activeSessionId }) {
        return remote
    }
    val prev = existing.firstOrNull { it.id == activeSessionId }
    val localEntry = SessionInfo(
        id = activeSessionId,
        title = prev?.title,
        cwd = prev?.cwd ?: activeCwd,
    )
    return listOf(localEntry) + remote
}

private fun handleAndroidModelCommand(
    query: String?,
    state: RedstartUiState,
    vm: RedstartViewModel,
    callbacks: LocalSlashCallbacks,
) {
    val modelOpt = findModelConfigOption(state.configOptions)
    if (modelOpt == null || modelOpt.options.isEmpty()) {
        vm.showBannerNotice("This agent does not expose selectable models.")
        return
    }
    if (query.isNullOrBlank()) {
        callbacks.onOpenConfigOption(modelOpt)
        return
    }
    val match = matchConfigChoice(modelOpt, query)
    if (match == null) {
        vm.showBannerNotice("No model matching \"$query\".")
        return
    }
    vm.setConfigOption(modelOpt.id, match.value)
    vm.showBannerNotice("Switched model to ${match.name}")
}
