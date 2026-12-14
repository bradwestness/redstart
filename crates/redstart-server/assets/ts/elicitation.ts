/** ACP elicitation lifecycle, push queue updates, slash commands, and session compaction. */
import { rpcCall } from '@rs/api';
import { getErrorMessage, isRecord } from '@rs/dom';
import { dispatchSessionAction } from '@rs/session_store';
import {
  buildElicitationCardNode as buildCardNode,
  type ElicitationAction,
  type ElicitationRespondFn,
} from '@rs/elicitation_card';
import {
  markInteractiveItemsResolvedForSession,
  markInteractiveResolved,
  resumeWaitingActivityIfIdle,
  unmarkInteractiveResolved,
} from '@rs/interactive_state';
import {
  clearSessionActiveTurn,
  saveSessionCache,
  setSessionActiveTurn,
  syncActiveTurns,
} from '@rs/plan';
import { appHooks, scheduleRenderTimeline, showTransientNotice, state } from '@rs/state';
import {
  clearSessionNeedsInput,
  getSessionDisplayTitle,
  notifyBrowserAttention,
  syncTabStatus,
} from '@rs/tab_status';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import { buildDividerNode } from '@rs/timeline_nodes';
import type {
  ElicitationField,
  ElicitationOption,
  ElicitationTimelineItem,
  QueuedPrompt,
  SlashCommandEntry,
  TimelineItem,
} from '@rs/types';
import { formatShortTokens, renderUsagePill, usageHooks } from '@rs/usage';

export { buildDividerNode };
export type { ElicitationAction, ElicitationRespondFn };

const nonEmptyStr = (v: unknown): string | null => (typeof v === 'string' && v ? v : null);

const targetTimeline = (): TimelineItem[] =>
  state.isReplaying && Array.isArray(state.replayBuffer) ? state.replayBuffer : state.items;

const hasOpenElicitation = (list: readonly TimelineItem[], reqId: string | number): boolean =>
  list.some((i) => i.type === 'elicitation' && !i.resolved && i.requestId === reqId);

function hasForbiddenElicitationUrlChar(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const code = s.charCodeAt(i);
    if (
      code <= 0x20 || (code >= 0x7f && code <= 0x9f) ||
      (code >= 0x202a && code <= 0x202e) || (code >= 0x2066 && code <= 0x2069) || code === 0x5c
    ) return true;
  }
  return false;
}

export function normalizeSafeElicitationUrl(raw: unknown): string | null {
  if (!raw || typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 2048 || hasForbiddenElicitationUrlChar(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') return null;
    if (!parsed.hostname || parsed.username || parsed.password) return null;
    const authority = trimmed.slice(trimmed.indexOf('://') + 3).split(/[/?#]/)[0] || '';
    if (!authority || authority.includes('@')) return null;
    return parsed.href;
  } catch {
    return null;
  }
}

function extractSchemaOptions(s: Record<string, unknown>): ElicitationOption[] {
  const variants = Array.isArray(s.oneOf) ? s.oneOf : (Array.isArray(s.anyOf) ? s.anyOf : null);
  if (variants) {
    const mapped = variants.slice(0, 64)
      .filter((v): v is Record<string, unknown> => isRecord(v) && v.const !== undefined)
      .map((v) => ({
        value: String(v.const),
        rawValue: v.const,
        label: String(v.title || v.const).slice(0, 512),
        description: String(v.description || '').slice(0, 512),
      }));
    if (mapped.length) return mapped;
  }
  if (Array.isArray(s.enum)) {
    const names = Array.isArray(s.enumNames) ? s.enumNames : [];
    return s.enum.slice(0, 64).map((v, i) => ({
      value: String(v),
      rawValue: v,
      label: String(names[i] || v).slice(0, 512),
      description: '',
    }));
  }
  return [];
}

export function parseElicitationSchemaFields(schema: unknown): ElicitationField[] {
  if (!isRecord(schema) || !isRecord(schema.properties)) return [];
  const reqSet = new Set<string>(
    Array.isArray(schema.required)
      ? schema.required.filter((r): r is string => typeof r === 'string')
      : [],
  );
  return Object.entries(schema.properties).slice(0, 32).map(([name, prop]): ElicitationField => {
    const obj: Record<string, unknown> = isRecord(prop) ? prop : {};
    const title = typeof obj.title === 'string' && obj.title.trim()
      ? obj.title.trim().slice(0, 512)
      : name.replace(/[_-]+/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase()).slice(0, 512);
    const description = typeof obj.description === 'string' && obj.description.trim()
      ? obj.description.trim().slice(0, 512)
      : '';
    let fieldType = Array.isArray(obj.type)
      ? (obj.type.find((t): t is string => typeof t === 'string' && t !== 'null') || 'string')
      : (typeof obj.type === 'string' ? obj.type : 'string');
    let options: ElicitationOption[] = [];
    if (fieldType === 'array' && isRecord(obj.items)) {
      options = extractSchemaOptions(obj.items);
      if (options.length) fieldType = 'multi_enum';
    } else {
      options = extractSchemaOptions(obj);
      if (options.length) fieldType = 'enum';
    }
    return {
      name: String(name).slice(0, 512),
      title,
      description,
      fieldType,
      required: reqSet.has(name),
      options,
      defaultValue: obj.default !== undefined ? obj.default : null,
    };
  });
}

export function trackPendingElicitation(
  sid: string,
  item: ElicitationTimelineItem,
): ElicitationTimelineItem {
  if (!sid || !state.pendingElicitations) return item;
  const list = state.pendingElicitations.get(sid) ?? [];
  const existing = list.find((e) => !e.resolved && e.requestId === item.requestId);
  if (existing) return existing;
  list.push(item);
  state.pendingElicitations.set(sid, list);
  return item;
}

export function removePendingElicitation(
  sid: string,
  predicate: (e: ElicitationTimelineItem) => boolean,
): void {
  if (!sid || !state.pendingElicitations) return;
  const list = state.pendingElicitations.get(sid);
  if (!Array.isArray(list)) return;
  const next = list.filter((e) => !predicate(e));
  if (next.length) state.pendingElicitations.set(sid, next);
  else state.pendingElicitations.delete(sid);
}

export function attachPendingElicitations(
  items: TimelineItem[],
  sessionId: string | null,
): TimelineItem[] {
  const pending = sessionId ? state.pendingElicitations.get(sessionId) : undefined;
  if (Array.isArray(pending) && pending.length) {
    for (const e of pending) {
      if (!e.resolved && !hasOpenElicitation(items, e.requestId)) items.push(e);
    }
  }
  return items;
}

export function parseElicitationRequestFrame(
  msg: unknown,
  fallbackSid?: string | null,
): ElicitationTimelineItem | null {
  if (
    !isRecord(msg) ||
    (msg.method !== 'elicitation/create' && msg.method !== 'session/create_elicitation')
  ) return null;
  if (typeof msg.id !== 'string' && typeof msg.id !== 'number') return null;
  const p = isRecord(msg.params) ? msg.params : {};
  const sid = nonEmptyStr(p.sessionId) || fallbackSid || state.sessionId;
  const mode: 'form' | 'url' = String(p.mode || (p.url ? 'url' : 'form')).toLowerCase() === 'url'
    ? 'url'
    : 'form';
  const message = typeof p.message === 'string' && p.message.trim()
    ? p.message.trim().slice(0, 2048)
    : 'Input requested';
  return {
    type: 'elicitation',
    sessionId: sid,
    requestId: msg.id,
    mode,
    message,
    elicitationId: nonEmptyStr(p.elicitationId),
    url: normalizeSafeElicitationUrl(p.url),
    fields: mode === 'form' ? parseElicitationSchemaFields(p.requestedSchema) : [],
    resolved: null,
  };
}

export function handleElicitationMessage(msg: unknown): boolean {
  if (!isRecord(msg)) return false;
  if (msg.method === 'elicitation/create' || msg.method === 'session/create_elicitation') {
    const item = parseElicitationRequestFrame(msg, state.sessionId);
    if (!item) return true;
    const sid = item.sessionId;
    if (sid) {
      unmarkInteractiveResolved(sid, 'e', item.requestId);
      if (item.elicitationId) unmarkInteractiveResolved(sid, 'eid', item.elicitationId);
    }
    const tracked = sid ? trackPendingElicitation(sid, item) : item;
    if (sid) setSessionActiveTurn(sid, 'Waiting for input…', state.activeAgentId);
    const title = getSessionDisplayTitle(sid);
    const heading = title ? `Input needed · ${title}` : 'Redstart · Input requested';
    notifyBrowserAttention(heading, tracked.message, sid, { kind: 'attention' });
    if (!sid || sid === state.sessionId) {
      dispatchSessionAction({ type: 'ws_live_event' });
      const targetItems = targetTimeline();
      if (!hasOpenElicitation(targetItems, tracked.requestId)) targetItems.push(tracked);
      if (!state.isReplaying) setLiveActivity('Waiting for input…');
      appHooks.syncComposerActionButton();
      scheduleRenderTimeline();
    } else {
      const bgCache = state.sessionCache.get(sid);
      if (bgCache && !hasOpenElicitation(bgCache.items, tracked.requestId)) {
        bgCache.items.push(tracked);
      }
    }
    return true;
  }
  if (msg.method === 'elicitation/complete' && isRecord(msg.params) && msg.params.elicitationId) {
    const targetId = String(msg.params.elicitationId);
    const sid = nonEmptyStr(msg.params.sessionId) || state.sessionId;
    if (sid) {
      markInteractiveResolved(sid, 'eid', targetId);
      for (const e of state.pendingElicitations.get(sid) ?? []) {
        if (e && e.elicitationId === targetId) markInteractiveResolved(sid, 'e', e.requestId);
      }
      removePendingElicitation(sid, (e) => e.elicitationId === targetId);
      if (
        !(state.pendingPermissions.get(sid)?.length || state.pendingElicitations.get(sid)?.length)
      ) {
        clearSessionNeedsInput(sid);
      }
    }
    if (!sid || sid === state.sessionId) dispatchSessionAction({ type: 'ws_live_event' });
    const changed = markInteractiveItemsResolvedForSession(
      sid,
      (it) => it.type === 'elicitation' && it.elicitationId === targetId,
      'Completed',
      (it) => {
        if (sid && it.type === 'elicitation') markInteractiveResolved(sid, 'e', it.requestId);
      },
    );
    resumeWaitingActivityIfIdle(sid);
    appHooks.syncComposerActionButton();
    syncTabStatus();
    if (changed) scheduleRenderTimeline();
    return true;
  }
  return false;
}

export function respondElicitation(
  item: ElicitationTimelineItem | null | undefined,
  action: ElicitationAction,
  content: Record<string, unknown> | null = null,
): boolean {
  if (!item || item.resolved) return false;
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
    showTransientNotice('Disconnected — reconnect before responding.', 4000);
    return false;
  }
  const result: { action: ElicitationAction; content?: Record<string, unknown> } = { action };
  if (action === 'accept' && content && typeof content === 'object') result.content = content;
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = action === 'accept'
    ? 'Submitted'
    : (action === 'decline' ? 'Declined' : 'Cancelled');
  const sid = item.sessionId || state.sessionId;
  if (sid) {
    markInteractiveResolved(sid, 'e', item.requestId);
    if (item.elicitationId) markInteractiveResolved(sid, 'eid', item.elicitationId);
    removePendingElicitation(sid, (e) => e.requestId === item.requestId);
    if (
      !(state.pendingPermissions.get(sid)?.length || state.pendingElicitations.get(sid)?.length)
    ) {
      clearSessionNeedsInput(sid);
    }
  }
  markInteractiveItemsResolvedForSession(
    sid,
    (it) => it.type === 'elicitation' && it.requestId === item.requestId,
    item.resolved,
  );
  if (!sid || sid === state.sessionId) dispatchSessionAction({ type: 'ws_live_event' });
  resumeWaitingActivityIfIdle(sid);
  appHooks.syncComposerActionButton();
  syncTabStatus();
  renderTimeline();
  return true;
}

export function buildElicitationCardNode(
  item: ElicitationTimelineItem,
  idx = 0,
  onRespond: ElicitationRespondFn = respondElicitation,
): HTMLElement {
  return buildCardNode(item, idx, onRespond);
}

export function applyPushQueueUpdate(sid: string | null | undefined, items: unknown): void {
  if (!sid || !Array.isArray(items)) return;
  state.queueFetchSeq.set(sid, (state.queueFetchSeq.get(sid) ?? 0) + 1);
  const serverItems: QueuedPrompt[] = items.filter(isRecord).map((r) => ({
    id: r.id != null ? String(r.id) : '',
    text: typeof r.text === 'string' ? r.text : '',
    displayLabel: String(r.displayLabel || r.display_label || r.text || ''),
    attachmentCount: Number(r.attachmentCount ?? r.attachment_count ?? 0),
    images: [],
    files: [],
  }));
  state.promptQueues.set(sid, appHooks.mergeServerQueueWithLocalPending(sid, serverItems));
  if (state.sessionId === sid) appHooks.renderPromptQueue();
}

export function applyInlineAvailableCommands(rawCommands: unknown): void {
  if (!Array.isArray(rawCommands) || !rawCommands.length) return;
  const mapped: SlashCommandEntry[] = rawCommands
    .map((c) => {
      const rawName = isRecord(c) && c.name != null ? String(c.name) : '';
      return {
        name: rawName.startsWith('/') ? rawName : `/${rawName}`,
        description: isRecord(c) && typeof c.description === 'string' ? c.description : '',
      };
    })
    .filter((c) => c.name.length > 1);
  if (mapped.length) {
    state.slashCommands = mapped;
    appHooks.renderSlashPopup();
  }
}

export function handleCompactionUpdate(sid: string | null | undefined, u: unknown): void {
  const rec = isRecord(u) ? u : null;
  const summary = nonEmptyStr(rec?.summary) || nonEmptyStr(rec?.message) || 'Context compacted';
  const freed = rec ? (rec.freedTokens ?? rec.tokensFreed ?? rec.freed_tokens) : undefined;
  const hasFreed = typeof freed === 'number' && Number.isFinite(freed) && freed > 0;
  const label = hasFreed ? `${summary} · freed ${formatShortTokens(freed)} tok` : summary;
  const pushOrMerge = (list: TimelineItem[]): void => {
    const last = list[list.length - 1];
    if (last && last.type === 'divider') {
      if (hasFreed || !String(last.label || '').includes('freed')) last.label = label;
    } else list.push({ type: 'divider', label });
  };
  if (!sid || sid === state.sessionId) {
    pushOrMerge(targetTimeline());
    if (hasFreed && state.usage && state.usage.hasUsed) {
      state.usage.used = Math.max(0, state.usage.used - freed);
      renderUsagePill();
    }
    scheduleRenderTimeline();
  } else {
    const bgCache = state.sessionCache.get(sid);
    if (bgCache) pushOrMerge(bgCache.items);
  }
}

export async function compactCurrentSession(): Promise<void> {
  if (!state.sessionId || !state.ws || state.ws.readyState !== WebSocket.OPEN) return;
  const sid = state.sessionId;
  if (state.isGenerating || state.activeTurns.has(sid)) {
    showTransientNotice('Wait for the current turn to finish before compacting.');
    return;
  }
  setSessionActiveTurn(sid, 'Compacting context…', state.activeAgentId);
  setLiveActivity('Compacting context…');
  try {
    await rpcCall('session/compact', { sessionId: sid });
  } catch (err) {
    const msg = getErrorMessage(err, 'Compaction failed');
    if (
      msg !== 'Connection switched' && msg !== 'Disconnected' && msg !== 'Reconnecting' &&
      state.sessionId === sid
    ) {
      state.items.push({ type: 'agent', thought: '', body: `Error compacting context: ${msg}` });
      scheduleRenderTimeline();
    }
  } finally {
    clearSessionActiveTurn(sid);
    if (state.sessionId === sid) setLiveActivity(null);
    saveSessionCache();
    void syncActiveTurns();
  }
}

appHooks.buildElicitationCardNode = (item) => buildElicitationCardNode(item, 0);
appHooks.applyInlineAvailableCommands = applyInlineAvailableCommands;
usageHooks.compactCurrentSession = compactCurrentSession;
