/** Persistent prompt queue CRUD, optimistic queueing, steering/dedupe, and tray rendering. */
import { apiGet, apiPost, authHeaders } from '@rs/api';
import { $, escapeHtml, getBasePrefix, isRecord, lucideSvg } from '@rs/dom';
import {
  clearSessionActiveTurn,
  renderPlanBar,
  setSessionActiveTurn,
  syncActiveTurns,
  updateJumpLatestBtn,
} from '@rs/plan';
import { appHooks, scheduleRenderTimeline, showTransientNotice, state } from '@rs/state';
import { setLiveActivity } from '@rs/timeline';
import type {
  PendingFile,
  PendingImage,
  QueuedPrompt,
  TimelineItem,
  UserAttachment,
} from '@rs/types';
import {
  mergeUserAttachments,
  parseUserAttachments,
  stripAttachmentTrailers,
} from '@rs/user_attachments';

export interface QueuePromptEntry {
  text?: string;
  images?: PendingImage[];
  files?: PendingFile[];
}

export type QueueContentBlock =
  | { type: 'image'; mimeType: string; data: string }
  | { type: 'audio'; mimeType?: string; data?: string }
  | { type: 'resource'; resource: { uri: string; mimeType: string; text: string } }
  | { type: 'text'; text: string };

export interface QueueBlocksResult {
  blocks: QueueContentBlock[];
  combinedText: string;
  attachCount: number;
}

let optimisticQueueSeq = 0;

function isPendingImage(v: unknown): v is PendingImage {
  return isRecord(v) && typeof v.name === 'string' && typeof v.mimeType === 'string' &&
    typeof v.data === 'string';
}
const isPendingFile = (v: unknown): v is PendingFile => isRecord(v) && typeof v.name === 'string';

function coerceQueueEntry(payload: Record<string, unknown>): QueuePromptEntry {
  return {
    text: typeof payload.text === 'string' ? payload.text : '',
    images: Array.isArray(payload.images) ? payload.images.filter(isPendingImage) : [],
    files: Array.isArray(payload.files) ? payload.files.filter(isPendingFile) : [],
  };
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

export function buildQueueBlocks(entry: QueuePromptEntry): QueueBlocksResult {
  const images = entry.images || [];
  const files = entry.files || [];
  const blocks: QueueContentBlock[] = images.map((img) => ({
    type: 'image',
    mimeType: img.mimeType,
    data: img.data,
  }));
  const uploadedNotes: string[] = [];
  let attachCount = images.length;
  for (const f of files) {
    if (f.uploading || f.error) continue;
    attachCount += 1;
    if (f.kind === 'audio') {
      blocks.push({ type: 'audio', mimeType: f.mimeType, data: f.data });
    } else if (f.kind === 'uploaded' && f.serverPath) {
      uploadedNotes.push(
        `[Attached file: ${f.serverPath} (${f.mimeType || 'application/octet-stream'})]`,
      );
    } else {
      blocks.push({
        type: 'resource',
        resource: {
          uri: `attachment://${encodeURIComponent(f.name)}`,
          mimeType: f.mimeType || 'text/plain',
          text: f.text || '',
        },
      });
    }
  }
  const combinedText = [entry.text || '', ...uploadedNotes].filter(Boolean).join('\n');
  if (combinedText) blocks.push({ type: 'text', text: combinedText });
  return { blocks, combinedText, attachCount };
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
      agent_id: state.activeAgentId || '',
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
      await apiPost(`/api/queue/${encodeURIComponent(createdId)}/send-now`, {}).catch(() => {});
    }
    await fetchSessionQueue(sid);
  } catch {
    optimisticItem._enqueueing = false;
  }
}

export async function removeQueuedPrompt(sid: string | null, id: string): Promise<void> {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx >= 0) {
    const existing = q[idx];
    if (existing) existing._cancelled = true;
    q.splice(idx, 1);
  }
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    await deleteServerQueuedItem(id).catch(() => {});
  }
}

export async function editQueuedPrompt(sid: string | null, id: string): Promise<void> {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx < 0) return;
  const [item] = q.splice(idx, 1);
  if (!item) return;
  item._cancelled = true;
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    try {
      const res = await deleteServerQueuedItem(id);
      if (res && res.status === 404) {
        void fetchSessionQueue(sid);
        void syncActiveTurns();
        return;
      }
    } catch {
      /* ignore network error */
    }
  }
  if (state.sessionId !== sid) {
    if (sid) {
      const prev = state.drafts.get(sid) || { text: '', images: [], files: [] };
      state.drafts.set(sid, {
        text: prev.text.trim() ? `${item.text}\n${prev.text}` : item.text,
        images: prev.images.concat(item.images || []),
        files: prev.files.concat(item.files || []),
      });
    }
    return;
  }
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  if (inp) {
    inp.value = inp.value.trim() ? `${item.text}\n${inp.value}` : item.text;
    inp.focus();
    try {
      inp.setSelectionRange(inp.value.length, inp.value.length);
    } catch { /* ignore */ }
  }
  if (item.images?.length) state.pendingImages = state.pendingImages.concat(item.images);
  if (item.files?.length) state.pendingFiles = state.pendingFiles.concat(item.files);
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
    try {
      await apiPost(`/api/queue/${encodeURIComponent(id)}/send-now`, {});
      if (state.sessionId === sid) {
        setSessionActiveTurn(sid, 'Steering…', state.activeAgentId);
        setLiveActivity('Steering…');
      }
    } catch {
      // A 404 usually means the host drain_loop already popped & started dispatching this item.
      void fetchSessionQueue(sid);
      void syncActiveTurns();
    }
    return;
  }
  if (item && item._enqueueing) {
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

function hasFollowingTurnBody(list: readonly TimelineItem[], idx: number): boolean {
  for (let k = idx + 1; k < list.length; k += 1) {
    const next = list[k];
    if (next && (next.type === 'agent' || next.type === 'tool' || next.type === 'subagent')) {
      return true;
    }
  }
  return false;
}

function matchesQueuedPromptCandidate(
  list: readonly TimelineItem[],
  idx: number,
  trimmed: string,
  attachments?: readonly UserAttachment[],
): boolean {
  const it = list[idx];
  if (!it || it.type !== 'user') return false;
  const itTrimmed = stripAttachmentTrailers(String(it.body || ''));
  if (trimmed) return itTrimmed === trimmed;
  if (!it._steered || itTrimmed || hasFollowingTurnBody(list, idx)) return false;
  if (!attachments?.length) return Boolean(it.attachments?.length);
  return Boolean(it.attachments?.length) && it.attachments?.[0]?.kind === attachments[0]?.kind;
}

export function dedupeSteeredUserBubble(
  list: TimelineItem[] | null | undefined,
  body: string,
  attachments?: readonly UserAttachment[],
): boolean {
  if (!Array.isArray(list)) return false;
  const trimmed = stripAttachmentTrailers(String(body || ''));
  const tailStart = Math.max(0, list.length - 4);
  for (let i = list.length - 1; i >= tailStart; i -= 1) {
    const it = list[i];
    if (it && it.type === 'user' && matchesQueuedPromptCandidate(list, i, trimmed, attachments)) {
      it._steered = false;
      const merged = mergeUserAttachments(it.attachments, attachments);
      if (merged.length) it.attachments = merged;
      return true;
    }
  }
  return false;
}

export function handleQueuedDispatchedAction(params: Record<string, unknown>): void {
  const targetSid = typeof params.sessionId === 'string' ? params.sessionId : '';
  const body = (typeof params.text === 'string' ? params.text : '') ||
    (typeof params.displayLabel === 'string' ? params.displayLabel : '');
  const attachments = parseUserAttachments(params.attachments);
  if (targetSid) setSessionActiveTurn(targetSid, 'Thinking…', state.activeAgentId);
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

appHooks.renderPromptQueue = renderPromptQueue;
appHooks.syncPromptQueueView = () => renderPromptQueue();
appHooks.drainPromptQueue = drainPromptQueue;
appHooks.enqueuePrompt = (sid, payload) => enqueuePrompt(sid, coerceQueueEntry(payload));
appHooks.fetchSessionQueue = fetchSessionQueue;
appHooks.mergeServerQueueWithLocalPending = mergeServerQueueWithLocalPending;
