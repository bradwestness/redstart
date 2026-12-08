package cc.westness.redstart

import cc.westness.redstart.WorkspaceClient.optNonBlankString
import org.json.JSONArray
import org.json.JSONObject
import java.net.URLEncoder

/**
 * Fetches stacked multi-file diffs (`/workspace/diff-all`) for either working-tree changes
 * (`mode = "working"`) or remote-agnostic local branch compare (`mode = "branch"`).
 */
internal object GitReviewClient {
    private fun enc(raw: String): String = URLEncoder.encode(raw, "UTF-8")

    internal fun parseCommitFileStats(arr: JSONArray?): List<CommitFileStatUi> = buildList {
        if (arr == null) return@buildList
        for (i in 0 until arr.length()) {
            val f = arr.optJSONObject(i) ?: continue
            val path = f.optString("path")
            if (path.isBlank()) continue
            add(
                CommitFileStatUi(
                    path = path,
                    added = f.optInt("added", 0),
                    removed = f.optInt("removed", 0),
                    binary = f.optBoolean("binary", false),
                    status = f.optNonBlankString("status"),
                    oldPath = f.optNonBlankString("old_path"),
                ),
            )
        }
    }

    fun fetchAllChangesDiff(
        wsUrl: String,
        token: String?,
        cwd: String,
        mode: String = "working",
        baseRef: String? = null,
        filterPaths: List<String>? = null,
    ): FilePreviewUi? {
        val qs = buildString {
            append("cwd=").append(enc(cwd))
            append("&mode=").append(enc(mode))
            if (!baseRef.isNullOrBlank()) append("&base=").append(enc(baseRef))
        }
        val json = WorkspaceClient.getJson(
            wsUrl = wsUrl,
            token = token,
            endpoint = "/workspace/diff-all",
            queryString = qs,
            readTimeoutMs = WorkspaceClient.PREVIEW_READ_TIMEOUT_MS,
        ) ?: return null
        val respMode = json.optString("mode", mode).ifBlank { mode }
        val resolvedBase = json.optNonBlankString("base_ref")
        val resolvedHead = json.optNonBlankString("head_ref")
        val normalizedFilter = filterPaths
            ?.map { InlineDiffReviewLogic.normalizeDiffPath(it, cwd) }
            ?.filter { it.isNotEmpty() }
            ?.distinct()
            ?.takeIf { it.isNotEmpty() }
        val isTurnFiltered = respMode == "working" && normalizedFilter != null
        val files = parseCommitFileStats(json.optJSONArray("files"))
        val title = when {
            respMode == "branch" -> if (resolvedBase != null && resolvedHead != null) {
                "$resolvedBase...$resolvedHead"
            } else {
                "Branch compare"
            }
            isTurnFiltered -> "Current turn changes"
            else -> "All working-tree changes"
        }
        return FilePreviewUi(
            path = title,
            content = json.optString("diff", ""),
            isDiff = true,
            truncated = json.optBoolean("truncated", false),
            allChanges = GitAllChangesUi(
                mode = respMode,
                baseRef = resolvedBase,
                headRef = resolvedHead,
                files = files,
                filterPaths = if (isTurnFiltered) normalizedFilter else null,
            ),
            highlight = parseSemanticHighlightJson(json.optJSONObject("highlight")),
        )
    }

    internal fun parseDiffContextJson(json: JSONObject, fallbackPath: String): DiffContextSliceUi {
        val arr = json.optJSONArray("lines")
        val lines = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    add(arr.optString(i, ""))
                }
            }
        }
        return DiffContextSliceUi(
            path = json.optNonBlankString("path") ?: fallbackPath,
            startLine = json.optInt("start_line", 1),
            endLine = json.optInt("end_line", 0),
            totalLines = json.optInt("total_lines", 0),
            lines = lines,
            highlight = parseSemanticHighlightJson(json.optJSONObject("highlight")),
        )
    }

    internal fun buildDiffContextQueryString(
        cwd: String,
        path: String,
        gitRef: String? = null,
        startLine: Int,
        endLine: Int,
        repoRelative: Boolean = false,
    ): String = buildString {
        append("cwd=").append(enc(cwd))
        append("&path=").append(enc(path))
        append("&start=").append(startLine)
        append("&end=").append(endLine)
        if (!gitRef.isNullOrBlank()) {
            append("&ref=").append(enc(gitRef))
            if (repoRelative) append("&root_relative=1")
        }
    }

    fun fetchDiffContext(
        wsUrl: String,
        token: String?,
        cwd: String,
        path: String,
        gitRef: String? = null,
        startLine: Int,
        endLine: Int,
        repoRelative: Boolean = false,
    ): DiffContextSliceUi? {
        val qs = buildDiffContextQueryString(cwd, path, gitRef, startLine, endLine, repoRelative)
        val json = WorkspaceClient.getJson(
            wsUrl = wsUrl,
            token = token,
            endpoint = "/workspace/diff-context",
            queryString = qs,
            readTimeoutMs = WorkspaceClient.PREVIEW_READ_TIMEOUT_MS,
        ) ?: return null
        return parseDiffContextJson(json, path)
    }
}
