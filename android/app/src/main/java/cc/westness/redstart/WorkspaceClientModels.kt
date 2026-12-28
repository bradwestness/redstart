package cc.westness.redstart

data class GpuStatsUi(
    val name: String,
    val tempC: Int?,
    val utilPct: Int?,
    val memUsedMb: Long?,
    val memTotalMb: Long?,
)

data class HostStatsUi(
    val hostname: String,
    val os: String,
    val arch: String,
    val uptimeSecs: Long?,
    val loadAvg: List<Double>,
    val cpuCores: Int,
    val cpuUsagePct: Double? = null,
    val memUsedMb: Long?,
    val memTotalMb: Long?,
    val diskUsedGb: Double?,
    val diskTotalGb: Double?,
    val gpu: GpuStatsUi?,
    val gpus: List<GpuStatsUi> = listOfNotNull(gpu),
    val runningAgents: List<String>,
    val sampleIntervalSecs: Int? = null,
    val window: String = "3m",
    val charts: List<HostChartSvgUi> = emptyList(),
)

data class DirectoryEntryUi(
    val name: String,
    val path: String,
    val isGitRepo: Boolean,
)

data class DirectoryListUi(
    val currentDir: String,
    val parentDir: String?,
    val filter: String,
    val exists: Boolean,
    val entries: List<DirectoryEntryUi>,
)

data class FilePreviewUi(
    val path: String,
    val content: String,
    val isDiff: Boolean,
    val truncated: Boolean,
    val isBinary: Boolean = false,
    val mimeType: String = "text/plain",
    val sizeBytes: Long = 0L,
    val rawBytes: ByteArray? = null,
    val commitDetail: CommitDetailUi? = null,
    val allChanges: GitAllChangesUi? = null,
    val highlight: SemanticHighlightUi? = null,
    val tabSize: Int? = null,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is FilePreviewUi) return false
        return path == other.path &&
            content == other.content &&
            isDiff == other.isDiff &&
            truncated == other.truncated &&
            isBinary == other.isBinary &&
            mimeType == other.mimeType &&
            sizeBytes == other.sizeBytes &&
            rawBytes.contentEquals(other.rawBytes) &&
            commitDetail == other.commitDetail &&
            allChanges == other.allChanges &&
            highlight == other.highlight &&
            tabSize == other.tabSize
    }

    override fun hashCode(): Int {
        var result = path.hashCode()
        result = 31 * result + content.hashCode()
        result = 31 * result + isDiff.hashCode()
        result = 31 * result + truncated.hashCode()
        result = 31 * result + isBinary.hashCode()
        result = 31 * result + mimeType.hashCode()
        result = 31 * result + sizeBytes.hashCode()
        result = 31 * result + (rawBytes?.contentHashCode() ?: 0)
        result = 31 * result + (commitDetail?.hashCode() ?: 0)
        result = 31 * result + (allChanges?.hashCode() ?: 0)
        result = 31 * result + (highlight?.hashCode() ?: 0)
        result = 31 * result + (tabSize ?: 0)
        return result
    }
}

data class GraphEdgeUi(
    val fromCol: Int,
    val toCol: Int,
    val colorIdx: Int,
)

enum class RailTrackKindUi {
    PASS_THROUGH,
    IN_STRAIGHT,
    IN_MERGE,
    OUT_STRAIGHT,
    OUT_FORK,
    OUT_JOIN,
}

enum class RailNodeKindUi {
    COMMIT,
    MERGE,
    ROOT,
    TIP,
}

data class RailTrackUi(
    val kind: RailTrackKindUi,
    val fromLane: Int,
    val toLane: Int,
    val colorIdx: Int,
)

data class RailNodeUi(
    val lane: Int,
    val colorIdx: Int,
    val kind: RailNodeKindUi,
)

data class SemanticRailRowUi(
    val lanes: Int,
    val node: RailNodeUi,
    val tracks: List<RailTrackUi>,
)

data class GitGraphCommitUi(
    val hash: String,
    val shortHash: String,
    val parents: List<String>,
    val author: String,
    val timestamp: Long,
    val subject: String,
    val refs: List<String>,
    val col: Int,
    val colorIdx: Int,
    val passThrough: List<Int>,
    val inEdges: List<GraphEdgeUi>,
    val outEdges: List<GraphEdgeUi>,
    val rail: SemanticRailRowUi? = null,
)

data class GitHistoryUi(
    val isRepo: Boolean,
    val path: String?,
    val includeCheckpoints: Boolean = false,
    val maxLanes: Int,
    val commits: List<GitGraphCommitUi>,
    val railPalette: List<String> = emptyList(),
)

data class ClientStateUi(
    val activeAgentId: String?,
    val activeSessionId: String?,
    val activeCwd: String?,
    val lastSessionsByAgent: Map<String, String>,
    val busySendMode: String? = null,
)

data class ScheduledTaskUi(
    val id: String,
    val name: String,
    val prompt: String,
    val cronExpr: String,
    val agentId: String?,
    val cwd: String,
    val reuseSession: Boolean,
    val enabled: Boolean,
    val lastRunAt: Long?,
    val lastStatus: String?,
    val lastError: String?,
    val lastSessionId: String?,
    val lastPreview: String?,
    val nextRunAt: Long?,
)

data class ActiveTurnUi(
    val agentId: String,
    val sessionId: String,
    val label: String,
    val startedAt: Long,
)

data class PersistedEventUi(
    val itemKey: String,
    val kind: String,
    val toolCallId: String?,
    val title: String?,
    val toolKind: String?,
    val status: String?,
    val thought: String,
    val body: String,
    val rawJson: String?,
)

data class SessionHistoryUi(
    val sessionId: String,
    val items: List<PersistedEventUi>,
    val planJson: String?,
    val activeTurn: ActiveTurnUi?,
)
