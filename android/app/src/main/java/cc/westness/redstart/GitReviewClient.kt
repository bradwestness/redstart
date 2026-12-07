package cc.westness.redstart

import cc.westness.redstart.WorkspaceClient.optNonBlankString
import org.json.JSONArray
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
        val files = parseCommitFileStats(json.optJSONArray("files"))
        val title = if (respMode == "branch") {
            if (resolvedBase != null && resolvedHead != null) {
                "$resolvedBase...$resolvedHead"
            } else {
                "Branch compare"
            }
        } else {
            "All working-tree changes"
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
            ),
            highlight = parseSemanticHighlightJson(json.optJSONObject("highlight")),
        )
    }
}
