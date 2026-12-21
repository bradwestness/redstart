package cc.westness.redstart

import uniffi.redstart_core.CoreLspDiagnosticsSnapshot
import uniffi.redstart_core.CoreLspFileDiagnostics
import uniffi.redstart_core.coreFetchWorkspaceDiagnostics
import uniffi.redstart_core.coreParseWorkspaceDiagnosticsJson

/**
 * Thin Kotlin wrapper over `redstart-core` UniFFI workspace LSP diagnostic APIs.
 */
internal object WorkspaceDiagnosticsApi {
    fun fetch(
        wsUrl: String,
        token: String?,
        cwd: String?,
        path: String? = null,
        severity: String? = null,
    ): CoreLspDiagnosticsSnapshot? = runCatching {
        coreFetchWorkspaceDiagnostics(wsUrl, token, cwd, path, severity)
    }.getOrNull()

    fun parseJson(rawJson: String): CoreLspDiagnosticsSnapshot =
        coreParseWorkspaceDiagnosticsJson(rawJson)

    fun byRelativePath(snapshot: CoreLspDiagnosticsSnapshot?): Map<String, CoreLspFileDiagnostics> {
        if (snapshot == null || !snapshot.available || snapshot.files.isEmpty()) return emptyMap()
        return buildMap(snapshot.files.size) {
            for (file in snapshot.files) {
                if (file.errors > 0u || file.warnings > 0u) {
                    val key = normalizePath(file.path)
                    if (key.isNotEmpty()) put(key, file)
                }
            }
        }
    }

    fun normalizePath(raw: String): String =
        raw.trim().replace('\\', '/').removePrefix("./")
}
