/** Persistent prompt queue CRUD, optimistic queueing, steering/dedupe, and tray rendering. */
import { apiGet, ApiHttpError, apiPost, authHeaders } from '@rs/api';
import {
  buildQueueBlocks,
  coerceQueueEntry,
  dedupeSteeredUserBubble,
  parseQueuedRecordForEdit,
  type QueueBlocksResult,
  type QueueContentBlock,
  type QueuePromptEntry,
  restoreFailedComposerDraft,
} from '@rs/attachments';
import { $, escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { getSessionStoreState } from '@rs/session_store';
import {
  clearSessionActiveTurn,
  renderPlanBar,
  saveDraft,
  setSessionActiveTurn,
  syncActiveTurns,
  updateJumpLatestBtn,
} from '@rs/plan';
import { appHooks, scheduleRenderTimeline, showTransientNotice, state } from '@rs/state';
import { setLiveActivity } from '@rs/timeline';
import type { QueuedPrompt } from '@rs/types';
import { parseUserAttachments } from '@rs/user_attachments';

export { buildQueueBlocks, dedupeSteeredUserBubble };
export type { QueueBlocksResult, QueueContentBlock, QueuePromptEntry };

let optimisticQueueSeq = 0;

function restoreQueuedItemOnError(
  sid: string | null,
  item: QueuedPrompt | null,
  idx: number,
  msg: string,
): void {
  if (item) {
    item._cancelled = false;
    const cur = getSessionQueue(sid);
    if (!cur.some((it) => it.id === item.id)) cur.splice(Math.min(idx, cur.length), 0, item);
    renderPromptQueue();
  }
  showTransientNotice(msg, 4500);
  void fetchSessionQueue(sid);
}

function deleteServerQueuedItem(id: string): Promise<Response> {
  return fetch(`${getBasePrefix()}/api/queue/${encodeURIComponent(id)}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
}

export function getSessionQueue(sid: string | null): QueuedPrompt[] {
  if (!sid) return [];
  let q = state.promptQueues.get(sid);
  if (!q) {
    q = [];
    state.promptQueues.set(sid, q);
  }
  return q;
}

export function mergeServerQueueWithLocalPending(
  sid: string | null,
  serverItems: QueuedPrompt[],
): QueuedPrompt[] {
  const existing = (sid && state.promptQueues && state.promptQueues.get(sid)) || [];
  return serverItems.concat(
    existing.filter((it) =>
      it && String(it.id).startsWith('pending-') && !it._cancelled && !it._persisted
    ),
  );
}

export async function fetchSessionQueue(sid: string | null): Promise<void> {
  if (!sid) return;
  const seq = (state.queueFetchSeq.get(sid) || 0) + 1;
  state.queueFetchSeq.set(sid, seq);
  try {
    const rows = await apiGet<unknown>(`/api/queue?session_id=${encodeURIComponent(sid)}`);
    if (state.queueFetchSeq.get(sid) !== seq || !Array.isArray(rows)) return;
    const serverItems: QueuedPrompt[] = [];
    for (const r of rows) {
      if (!isRecord(r) || r.id == null) continue;
      const text = typeof r.text === 'string' ? r.text : '';
      const displayLabel = typeof r.display_label === 'string' && r.display_label
        ? r.display_label
        : text;
      serverItems.push({
        id: String(r.id),
        text,
        displayLabel,
        attachmentCount: Number(r.attachment_count || 0),
        images: [],
        files: [],
      });
    }
    state.promptQueues.set(sid, mergeServerQueueWithLocalPending(sid, serverItems));
    if (state.sessionId === sid) renderPromptQueue();
  } catch {
    /* ignore queue fetch errors */
  }
}

export async function enqueuePrompt(sid: string | null, entry: QueuePromptEntry): Promise<void> {
  appHooks.markNudgeUsed('prompt_queue');
  if (!sid || appHooks.isHardIncompatibleServer()) return;
  const originAgentId = state.activeAgentId;
  const { blocks, combinedText, attachCount } = buildQueueBlocks(entry);
  const displayLabel = (entry.text || '').replace(/\s+/g, ' ').trim() ||
    (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
  const optimisticItem: QueuedPrompt = {
    id: `pending-${Date.now()}-${++optimisticQueueSeq}`,
    text: entry.text || '',
    displayLabel,
    attachmentCount: attachCount,
    images: (entry.images || []).slice(),
    files: (entry.files || []).slice(),
    _enqueueing: true,
    _cancelled: false,
    _persisted: false,
  };
  getSessionQueue(sid).push(optimisticItem);
  renderPromptQueue();
  try {
    const created = await apiPost<unknown>('/api/queue', {
      session_id: sid,
      agent_id: originAgentId || '',
      cwd: state.cwd || '.',
      text: combinedText || entry.text || '',
      blocks,
      display_label: displayLabel,
      attachment_count: attachCount,
    });
    optimisticItem._enqueueing = false;
    optimisticItem._persisted = true;
    const curQ = getSessionQueue(sid);
    const optIdx = curQ.indexOf(optimisticItem);
    if (optIdx >= 0) curQ.splice(optIdx, 1);
    const createdId = isRecord(created) && created.id != null ? String(created.id) : '';
    if (optimisticItem._cancelled && createdId) {
      await deleteServerQueuedItem(createdId).catch(() => {});
    } else if (optimisticItem._sendNowRequested && createdId) {
      try {
        await apiPost(`/api/queue/${encodeURIComponent(createdId)}/send-now`, {});
      } catch (sendErr) {
        if (state.sessionId === sid && state.activityLabel === 'Steering…') setLiveActivity(null);
        if (!(sendErr instanceof ApiHttpError && sendErr.status === 404)) {
          showTransientNotice(
            `Send now failed: ${getErrorMessage(sendErr, 'Could not send prompt')}`,
            4500,
          );
        }
        void syncActiveTurns();
      }
    }
    await fetchSessionQueue(sid);
  } catch (err) {
    const wasCancelled = Boolean(optimisticItem._cancelled);
    optimisticItem._enqueueing = false;
    optimisticItem._cancelled = true;
    const curQ = getSessionQueue(sid);
    const optIdx = curQ.indexOf(optimisticItem);
    if (optIdx >= 0) curQ.splice(optIdx, 1);
    renderPromptQueue();
    if (optimisticItem._sendNowRequested) {
      if (state.sessionId === sid && state.activityLabel === 'Steering…') setLiveActivity(null);
      void syncActiveTurns();
    }
    if (!wasCancelled) {
      restoreFailedComposerDraft(
        entry.text || '',
        entry.images || [],
        entry.files || [],
        sid,
        originAgentId,
      );
      showTransientNotice(`Queue failed: ${getErrorMessage(err, 'Could not queue prompt')}`, 4500);
    }
  }
}

export async function removeQueuedPrompt(sid: string | null, id: string): Promise<void> {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  const removed = idx >= 0 ? (q.splice(idx, 1)[0] ?? null) : null;
  if (removed) removed._cancelled = true;
  renderPromptQueue();
  if (String(id).startsWith('pending-')) return;
  try {
    const res = await deleteServerQueuedItem(id);
    if (res.status === 404) {
      void fetchSessionQueue(sid);
      void syncActiveTurns();
    } else if (!res.ok) {
      restoreQueuedItemOnError(
        sid,
        removed,
        idx,
        `Could not remove queued prompt (HTTP ${res.status})`,
      );
    }
  } catch (err) {
    restoreQueuedItemOnError(
      sid,
      removed,
      idx,
      `Could not remove queued prompt: ${getErrorMessage(err, 'network error')}`,
    );
  }
}

export async function editQueuedPrompt(sid: string | null, id: string): Promise<void> {
  const originAgentId = state.activeAgentId;
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx < 0) return;
  const [item] = q.splice(idx, 1);
  if (!item) return;
  item._cancelled = true;
  renderPromptQueue();
  let restoredText = item.text;
  let restoredImages = item.images || [];
  let restoredFiles = item.files || [];
  if (!String(id).startsWith('pending-')) {
    try {
      const res = await deleteServerQueuedItem(id);
      if (res.status === 404) {
        void fetchSessionQueue(sid);
        void syncActiveTurns();
        return;
      }
      if (!res.ok) {
        restoreQueuedItemOnError(
          sid,
          item,
          idx,
          `Could not edit queued prompt (HTTP ${res.status})`,
        );
        return;
      }
      const rawText = await res.text().catch(() => '');
      if (rawText.trim()) {
        try {
          const parsed: unknown = JSON.parse(rawText);
          if (isRecord(parsed)) {
            const rec = parseQueuedRecordForEdit(parsed, {
              text: restoredText,
              images: restoredImages,
              files: restoredFiles,
            });
            ({ text: restoredText, images: restoredImages, files: restoredFiles } = rec);
          }
        } catch { /* keep summary text on malformed body */ }
      }
    } catch (err) {
      restoreQueuedItemOnError(
        sid,
        item,
        idx,
        `Could not edit queued prompt: ${getErrorMessage(err, 'network error')}`,
      );
      return;
    }
  }
  const switchedAgent = originAgentId != null && state.activeAgentId != null &&
    state.activeAgentId !== originAgentId;
  if (state.sessionId !== sid || switchedAgent) {
    if (sid) {
      const prev = state.drafts.get(sid) || { text: '', images: [], files: [] };
      saveDraft(sid, {
        text: restoredText && prev.text.trim()
          ? `${restoredText}\n${prev.text}`
          : (restoredText || prev.text),
        images: prev.images.concat(restoredImages),
        files: prev.files.concat(restoredFiles),
        agentId: prev.agentId ?? originAgentId,
      });
    }
    return;
  }
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  if (inp) {
    inp.value = restoredText && inp.value.trim()
      ? `${restoredText}\n${inp.value}`
      : (restoredText || inp.value);
    inp.focus();
    try {
      inp.setSelectionRange(inp.value.length, inp.value.length);
    } catch { /* ignore */ }
  }
  if (restoredImages.length) state.pendingImages = state.pendingImages.concat(restoredImages);
  if (restoredFiles.length) state.pendingFiles = state.pendingFiles.concat(restoredFiles);
  appHooks.renderPendingAttachments();
  appHooks.syncComposerActionButton();
}

export async function sendQueuedPromptNow(sid: string | null, id: string): Promise<void> {
  if (appHooks.isHardIncompatibleServer()) return;
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  const item = idx >= 0 ? (q.splice(idx, 1)[0] ?? null) : null;
  if (state.sessionId === sid) {
    state.isPinnedToBottom = true;
    state.autoScrollingUntil = Date.now() + 450;
    state.unseenUpdates = 0;
    updateJumpLatestBtn();
  }
  renderPromptQueue();
  if (state.sessionId === sid) {
    const tl = $('rs-timeline');
    if (tl) tl.scrollTop = tl.scrollHeight;
  }
  if (!String(id).startsWith('pending-')) {
    if (sid) state.localPromptSessions.delete(sid);
    const snapBefore = getSessionStoreState();
    const wsRevBefore = snapBefore.wsLiveEventRev;
    const activeRevBefore = snapBefore.activeTurnsRev;
    try {
      await apiPost(`/api/queue/${encodeURIComponent(id)}/send-now`, {});
      const snapAfter = getSessionStoreState();
      if (
        state.sessionId === sid &&
        snapAfter.wsLiveEventRev === wsRevBefore &&
        snapAfter.activeTurnsRev === activeRevBefore
      ) {
        setSessionActiveTurn(sid, 'Steering…', state.activeAgentId);
        setLiveActivity('Steering…');
      }
    } catch (err) {
      if (!(err instanceof ApiHttpError && err.status === 404)) {
        showTransientNotice(
          `Send now failed: ${getErrorMessage(err, 'Could not send prompt')}`,
          4500,
        );
      }
      void fetchSessionQueue(sid);
      void syncActiveTurns();
    }
    return;
  }
  if (item && item._enqueueing) {
    if (sid) state.localPromptSessions.delete(sid);
    item._sendNowRequested = true;
    if (state.sessionId === sid) {
      setSessionActiveTurn(sid, 'Steering…', state.activeAgentId);
      setLiveActivity('Steering…');
    }
    return;
  }
  if (item && state.sessionId === sid) {
    void appHooks.dispatchPrompt({
      text: item.text,
      images: item.images || [],
      files: item.files || [],
      interrupt: true,
    });
  }
}

// Host drains the SQLite queue automatically; clients just sync UI state.
export function drainPromptQueue(sid: string | null): void {
  if (sid) void fetchSessionQueue(sid);
}

export function handleQueuedDispatchedAction(params: Record<string, unknown>): void {
  const targetSid = typeof params.sessionId === 'string' ? params.sessionId : '';
  const body = (typeof params.text === 'string' ? params.text : '') ||
    (typeof params.displayLabel === 'string' ? params.displayLabel : '');
  const attachments = parseUserAttachments(params.attachments);
  if (targetSid) {
    state.localPromptSessions.delete(targetSid);
    setSessionActiveTurn(targetSid, 'Thinking…', state.activeAgentId);
  }
  if (targetSid && targetSid === state.sessionId) {
    const targetItems = state.isReplaying && Array.isArray(state.replayBuffer)
      ? state.replayBuffer
      : state.items;
    if (state.isReplaying) {
      state.replayPlanSteps = null;
    } else {
      state.planSteps = [];
      state.planVisibleOverride = null;
      renderPlanBar();
      setLiveActivity('Thinking…');
    }
    if ((body || attachments.length) && !dedupeSteeredUserBubble(targetItems, body, attachments)) {
      targetItems.push({
        type: 'user',
        body,
        ...(attachments.length ? { attachments } : {}),
      });
      if (!state.isReplaying && state.isPinnedToBottom) {
        state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
      }
      scheduleRenderTimeline();
    } else if (attachments.length) {
      scheduleRenderTimeline();
    }
    void fetchSessionQueue(targetSid);
  } else if (targetSid) {
    state.promptQueues.delete(targetSid);
    const bgCache = state.sessionCache.get(targetSid);
    if (bgCache) {
      bgCache.planSteps = [];
      if (
        (body || attachments.length) && !dedupeSteeredUserBubble(bgCache.items, body, attachments)
      ) {
        bgCache.items.push({
          type: 'user',
          body,
          ...(attachments.length ? { attachments } : {}),
        });
      }
    }
  }
}

export function handleSteerFailedAction(params: Record<string, unknown>): void {
  const sid = typeof params.sessionId === 'string' ? params.sessionId : '';
  const errMsg = typeof params.error === 'string' && params.error
    ? params.error
    : String(params.error || 'Prompt could not be delivered.');
  if (sid) clearSessionActiveTurn(sid);
  if (sid && sid === state.sessionId) {
    setLiveActivity(null);
    showTransientNotice(`Interrupt prompt failed: ${errMsg}`, 5500);
    state.items.push({ type: 'agent', thought: '', body: `Error sending prompt: ${errMsg}` });
    scheduleRenderTimeline();
  }
}

export function renderPromptQueue(): void {
  const tray = $('rs-queue-tray');
  if (!tray) return;
  const q = getSessionQueue(state.sessionId);
  if (!q.length) {
    tray.hidden = true;
    tray.innerHTML = '';
    return;
  }
  tray.hidden = false;
  tray.innerHTML =
    `<div class="rs-queue-hdr"><span class="rs-queue-title">Queued (${q.length})</span><span class="rs-muted" style="font-size:0.72rem;">Host sends when turn ends · ↑ to edit</span></div>`;
  const sid = state.sessionId;
  const hardIncompat = appHooks.isHardIncompatibleServer();
  for (const item of q) {
    const row = document.createElement('div');
    row.className = 'rs-queue-row';
    const attachCount = Number(item.attachmentCount || 0) ||
      ((item.images?.length ?? 0) + (item.files?.length ?? 0));
    const preview = (item.displayLabel || item.text || '').replace(/\s+/g, ' ').trim() ||
      (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
    const badge = attachCount && item.text
      ? `<span class="rs-queue-attach">+${attachCount}</span>`
      : '';
    row.innerHTML = `<span class="rs-queue-preview" title="${escapeHtml(item.text || preview)}">${
      escapeHtml(preview)
    }</span>${badge}<div class="rs-queue-actions"><button type="button" class="rs-mini-icon-btn rs-q-send" aria-label="Interrupt and send now" title="Interrupt current turn and send now">${
      lucideSvg('zap', 14)
    }</button><button type="button" class="rs-mini-icon-btn rs-q-edit" aria-label="Edit queued prompt" title="Move back to composer (↑ when empty)">${
      lucideSvg('pencil', 13)
    }</button><button type="button" class="rs-mini-icon-btn rs-q-del" aria-label="Remove queued prompt" title="Remove">${
      lucideSvg('x', 14)
    }</button></div>`;
    const sendBtn = row.querySelector<HTMLButtonElement>('.rs-q-send');
    if (sendBtn) {
      sendBtn.disabled = hardIncompat;
      sendBtn.onclick = () => void sendQueuedPromptNow(sid, item.id);
    }
    const editBtn = row.querySelector<HTMLButtonElement>('.rs-q-edit');
    if (editBtn) editBtn.onclick = () => void editQueuedPrompt(sid, item.id);
    const delBtn = row.querySelector<HTMLButtonElement>('.rs-q-del');
    if (delBtn) delBtn.onclick = () => void removeQueuedPrompt(sid, item.id);
    tray.appendChild(row);
  }
}

Object.assign(appHooks, {
  renderPromptQueue,
  syncPromptQueueView: () => renderPromptQueue(),
  drainPromptQueue,
  enqueuePrompt: (sid: string, payload: Record<string, unknown>) =>
    enqueuePrompt(sid, coerceQueueEntry(payload)),
  fetchSessionQueue,
  mergeServerQueueWithLocalPending,
});
