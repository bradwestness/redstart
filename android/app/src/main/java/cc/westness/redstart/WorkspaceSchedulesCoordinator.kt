package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreDomainSlots
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

/**
 * Coordinates server schedule listing and CRUD mutations with host/epoch fencing on behalf of
 * [WorkspaceInspectorCoordinator].
 */
internal class WorkspaceSchedulesCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val currentEpoch: () -> Long,
    private val slots: CoreDomainSlots,
    private val isStateCurrent: (RedstartUiState, Long, String, String) -> Boolean,
) {
    private val lock = Any()
    private var refreshJob: Job? = null
    private val mutationJobs = Collections.newSetFromMap(ConcurrentHashMap<Job, Boolean>())

    fun cancelAll(): List<Job> = synchronized(lock) {
        buildList {
            refreshJob?.let(::add); refreshJob = null
            addAll(mutationJobs)
            mutationJobs.clear()
        }
    }

    private fun isStillCurrent(epoch: Long, hostId: String, url: String): Boolean =
        isStateCurrent(state.value, epoch, hostId, url)

    private inline fun updateIfHostCurrent(
        myEpoch: Long,
        reqHostId: String,
        reqUrl: String,
        crossinline transform: (RedstartUiState) -> RedstartUiState,
    ) {
        state.update { cur -> if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) transform(cur) else cur }
    }

    private fun launchMutation(
        block: suspend (epoch: Long, hostId: String, url: String, token: String?) -> Unit,
    ): Boolean {
        val gen = slots.hostGen(); val myEpoch = currentEpoch(); val s = state.value
        val reqUrl = s.url.trim()
        if (reqUrl.isEmpty()) return false
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            block(myEpoch, s.activeHostId, reqUrl, s.token)
        }
        val registered = synchronized(lock) {
            if (!slots.isHostCurrent(gen) || myEpoch != currentEpoch()) {
                job.cancel(); false
            } else {
                mutationJobs.add(job); true
            }
        }
        if (!registered) return false
        job.invokeOnCompletion { synchronized(lock) { mutationJobs.remove(job) } }
        job.start(); return true
    }

    fun refreshSchedules(expectedEpoch: Long? = null) {
        val gen = slots.hostGen()
        val myEpoch = expectedEpoch ?: currentEpoch()
        val s = state.value; val reqUrl = s.url.trim()
        if (reqUrl.isEmpty() || myEpoch != currentEpoch()) return
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val fetched = WorkspaceClient.fetchSchedules(reqUrl, s.token)
            if (!isActive || fetched == null) return@launch
            updateIfHostCurrent(myEpoch, s.activeHostId, reqUrl) { it.copy(schedules = fetched, scheduleError = null) }
        }
        val prev = synchronized(lock) {
            if (!slots.isHostCurrent(gen) || myEpoch != currentEpoch()) {
                job.cancel(); return
            }
            refreshJob.also { refreshJob = job }
        }
        prev?.cancel(); job.start()
    }

    fun saveSchedule(req: SaveScheduleRequest, onResult: ((Boolean) -> Unit)? = null) {
        val launched = launchMutation { myEpoch, reqHostId, reqUrl, reqToken ->
            var ok = false
            try {
                val res = WorkspaceClient.saveSchedule(
                    wsUrl = reqUrl, token = reqToken, id = req.id, name = req.name, prompt = req.prompt,
                    cronExpr = req.cronExpr, agentId = req.agentId, cwd = req.cwd,
                    reuseSession = req.reuseSession, enabled = req.enabled,
                )
                if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchMutation
                res.onSuccess {
                    ok = true
                    updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                        it.withBanner("Saved schedule \"${req.name}\"").copy(scheduleError = null)
                    }
                    if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
                }.onFailure { err ->
                    updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                        it.copy(scheduleError = err.message ?: "Failed saving schedule")
                    }
                }
            } finally {
                if (onResult != null) withContext(NonCancellable + Dispatchers.Main.immediate) { onResult(ok) }
            }
        }
        if (!launched) onResult?.invoke(false)
    }

    fun deleteSchedule(id: String) {
        launchMutation { myEpoch, reqHostId, reqUrl, reqToken ->
            val ok = WorkspaceClient.deleteSchedule(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchMutation
            if (ok) refreshSchedules(expectedEpoch = myEpoch)
            else updateIfHostCurrent(myEpoch, reqHostId, reqUrl) { it.copy(scheduleError = "Failed deleting schedule") }
        }
    }

    fun runScheduleNow(id: String) {
        launchMutation { myEpoch, reqHostId, reqUrl, reqToken ->
            val res = WorkspaceClient.runScheduleNow(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchMutation
            res.onSuccess { task ->
                updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                    it.withBanner("Running \"${task.name}\"…").copy(scheduleError = null)
                }
                if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
            }.onFailure { err ->
                updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                    it.copy(scheduleError = err.message ?: "Failed running schedule")
                }
            }
        }
    }
}
