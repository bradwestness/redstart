/** Session list rendering, metadata updates, permission responses, and catalog sync. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml, getShellEl, isRecord, lucideSvg } from '@rs/dom';
import {
  markInteractiveItemsResolvedForSession,
  markInteractiveResolved,
} from '@rs/interactive_state';
import { scheduleActiveTurnsPoll, updateAgentChipActivity } from '@rs/plan';
import {
  appHooks,
  normalizeSession,
  sanitizeSessionTitle,
  sessionRecencyScore,
  showTransientNotice,
  state,
} from '@rs/state';
import { clearSessionNeedsInput, syncTabStatus } from '@rs/tab_status';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import { patchSessionLiveAndMetaUi } from '@rs/session_badges';
import * as unifiedMenu from '@rs/unified_menu';
import * as wt from '@rs/worktrees';
import type {
  ActiveTurnInfo,
  PermissionOption,
  PermissionTimelineItem,
  SessionMetaRecord,
  SessionRecord,
} from '@rs/types';

export const RECENT_SESSION_LIMIT = 5;
export interface SessionCatalogPayload {
  sessions?: SessionMetaRecord[];
  active_turns?: ActiveTurnInfo[];
}

function closestElement(target: EventTarget | null, selector: string): HTMLElement | null {
  return isRecord(target) && typeof target.closest === 'function' ? target.closest(selector) : null;
}

export { normalizeSession, sanitizeSessionTitle, sessionRecencyScore };

export function upsertLocalSession(
  sessionId: string,
  patch: Partial<SessionRecord> = {},
  bumpRecency = false,
): void {
  if (!sessionId) return;
  if (bumpRecency) state.recentOrder.set(sessionId, Date.now());
  const cleanTitle = patch.title !== undefined ? sanitizeSessionTitle(patch.title) : undefined;
  const idx = state.sessions.findIndex((s) => s.sessionId === sessionId);
  const existing = idx >= 0 ? state.sessions[idx] : undefined;
  if (existing) {
    state.sessions[idx] = {
      ...existing,
      ...patch,
      sessionId,
      title: cleanTitle !== undefined ? cleanTitle : existing.title,
      cwd: patch.cwd !== undefined ? patch.cwd : existing.cwd,
    };
  } else {
    state.sessions.unshift({
      sessionId,
      title: cleanTitle || null,
      cwd: patch.cwd || state.cwd || null,
    });
  }
  renderSessions();
}

export function respondPermission(
  item: PermissionTimelineItem | null | undefined,
  opt: PermissionOption | null,
  answers?: Record<string, string>,
): boolean {
  if (!item || item.resolved) return false;
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
    showTransientNotice('Disconnected — reconnect before responding.', 4000);
    return false;
  }
  const outcome = opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
  const hasAnswers = Boolean(answers && Object.keys(answers).length > 0);
  const result = hasAnswers ? { outcome, answers } : { outcome };
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = hasAnswers && answers
    ? Object.values(answers).join(' · ')
    : (opt ? opt.name : 'Denied');
  const permSid = item.sessionId || state.sessionId;
  markInteractiveResolved(permSid, 'p', item.requestId);
  markInteractiveItemsResolvedForSession(
    permSid,
    (it) => it.type === 'permission' && it.requestId === item.requestId,
    item.resolved,
  );
  if (!permSid || permSid === state.sessionId) {
    state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
  }
  const existingPerms = permSid ? state.pendingPermissions.get(permSid) : undefined;
  if (permSid && existingPerms) {
    const rem = existingPerms.filter((p) => p.requestId !== item.requestId);
    if (rem.length) state.pendingPermissions.set(permSid, rem);
    else {
      state.pendingPermissions.delete(permSid);
      clearSessionNeedsInput(permSid);
    }
  } else if (permSid) {
    clearSessionNeedsInput(permSid);
  }
  if (opt || hasAnswers) setLiveActivity('Working…');
  else syncTabStatus();
  appHooks.syncComposerActionButton();
  renderTimeline();
  return true;
}

export function setSessionFilter(filterName: string): void {
  state.filter = filterName;
  if (filterName === 'recent' || filterName === 'live' || filterName === 'pinned') {
    unifiedMenu.setUnifiedFilterTab(filterName);
  }
  $('rs-filter-chips')?.querySelectorAll<HTMLElement>('.rs-chip[data-filter]').forEach((c) => {
    c.classList.toggle('active', c.dataset.filter === filterName);
  });
  renderSessions();
}
let delegatedSessionLists = new WeakSet<HTMLElement>();
export function resetSessionsUiForTest(): void {
  delegatedSessionLists = new WeakSet<HTMLElement>();
  latestRefreshInFlight = null;
}

async function handleSessionListClick(ev: Event): Promise<void> {
  if (closestElement(ev.target, '.rs-session-more-btn')) {
    setSessionFilter('all');
    return;
  }
  const clickedRow = closestElement(ev.target, '.rs-session-row[data-session-id]');
  const sid = clickedRow?.dataset.sessionId;
  if (!sid || !clickedRow) return;
  const isUnified = clickedRow.dataset.unified === '1';
  if (closestElement(ev.target, 'button[data-action="pin"]')) {
    ev.stopPropagation();
    const pinned = isUnified ? clickedRow.dataset.pinned === '1' : Boolean(state.meta[sid]?.pinned);
    return void (await updateMeta(sid, { pinned: !pinned }));
  }
  if (closestElement(ev.target, 'button[data-action="archive"]')) {
    ev.stopPropagation();
    const archived = isUnified
      ? clickedRow.dataset.archived === '1'
      : Boolean(state.meta[sid]?.archived);
    return void (await updateMeta(sid, { archived: !archived }));
  }
  if (closestElement(ev.target, 'button[data-action="cleanup-worktree"]')) {
    return (ev.stopPropagation(),
      wt.openWorktreeCleanupForSession(sid, clickedRow.dataset.cwd || null));
  }
  if (unifiedMenu.handleUnifiedRowSelection(clickedRow, ev)) return;
  const target = state.sessions.find((x) => x.sessionId === sid) ?? { sessionId: sid };
  getShellEl()?.classList.remove('show-mobile-sidebar');
  void appHooks.selectSession(target);
}

export function ensureSessionListDelegation(list: HTMLElement | null): void {
  if (!list || delegatedSessionLists.has(list)) return;
  delegatedSessionLists.add(list);
  list.addEventListener('click', (ev: Event) => {
    void handleSessionListClick(ev);
  });
}

const SESSION_ROW_HTML =
  '<div class="rs-session-meta"><div class="rs-session-title"></div><div class="rs-session-cwd" hidden></div><div class="rs-session-submeta" hidden></div><div class="rs-session-wt" hidden></div><div class="rs-session-live" hidden></div><div class="rs-session-snippet" hidden></div></div><div class="rs-row-actions"><button type="button" class="rs-mini-icon-btn rs-wt-clean-btn" data-action="cleanup-worktree" hidden></button><button type="button" class="rs-mini-icon-btn" data-action="pin"></button><button type="button" class="rs-mini-icon-btn" data-action="archive"></button></div>';

function patchSessionRow(row: HTMLElement, s: SessionRecord): void {
  const m = state.meta[s.sessionId];
  row.classList.toggle('active', s.sessionId === state.sessionId);
  const title = s.title || (m?.title && m.title.trim()) ||
    (s.sessionId === state.sessionId ? 'New session' : s.sessionId.slice(0, 12));
  const pinPrefix = m?.pinned
    ? `<span style="color:var(--rs-accent);margin-right:0.25rem">${lucideSvg('pin', 12)}</span>`
    : '';
  const titleHtml = `${pinPrefix}${escapeHtml(title)}`;
  const titleEl = row.querySelector<HTMLElement>('.rs-session-title');
  if (titleEl && titleEl.innerHTML !== titleHtml) titleEl.innerHTML = titleHtml;

  const cwd = (s.cwd || m?.cwd || '').trim();
  const cwdEl = row.querySelector<HTMLElement>('.rs-session-cwd');
  if (cwdEl) {
    if (cwd) {
      const cwdHtml = `${lucideSvg('folder', 11)}<span class="rs-session-cwd-path"><bdi dir="ltr">${
        escapeHtml(cwd)
      }</bdi></span>`;
      if (cwdEl.innerHTML !== cwdHtml) cwdEl.innerHTML = cwdHtml;
      if (cwdEl.title !== cwd) cwdEl.title = cwd;
      cwdEl.hidden = false;
    } else if (!cwdEl.hidden) {
      cwdEl.hidden = true;
    }
  }
  wt.patchSessionWorktreeUi(row, s);

  const activeTurn = state.activeTurns.get(s.sessionId);
  patchSessionLiveAndMetaUi(row, s, activeTurn);

  const snippet = state.searchSnippets[s.sessionId] || '';
  const snipEl = row.querySelector<HTMLElement>('.rs-session-snippet');
  if (snipEl) {
    if (snippet) {
      if (snipEl.textContent !== snippet) snipEl.textContent = snippet;
      snipEl.hidden = false;
    } else if (!snipEl.hidden) snipEl.hidden = true;
  }

  const setIconBtn = (
    action: string,
    title: string,
    icon: 'pin' | 'archive' | 'archiveRestore',
    active?: boolean,
  ) => {
    const btn = row.querySelector<HTMLButtonElement>(`button[data-action="${action}"]`);
    if (!btn) return;
    if (active !== undefined) btn.classList.toggle('active', active);
    if (btn.title !== title || !btn.innerHTML) {
      btn.title = title;
      btn.innerHTML = lucideSvg(icon, 14);
    }
  };
  setIconBtn('pin', m?.pinned ? 'Unpin session' : 'Pin session', 'pin', Boolean(m?.pinned));
  setIconBtn(
    'archive',
    m?.archived ? 'Restore session' : 'Archive session',
    m?.archived ? 'archiveRestore' : 'archive',
  );
}

export function renderSessions(): void {
  const list = $('rs-session-list');
  if (!list) return;
  ensureSessionListDelegation(list);
  if (unifiedMenu.renderUnifiedSessionsInto(list)) {
    syncTabStatus();
    return;
  }
  const q = state.searchQuery.trim().toLowerCase();
  const matched = state.sessions
    .filter((s) => {
      const m = state.meta[s.sessionId];
      if (q) {
        return (s.title || '').toLowerCase().includes(q) ||
          (s.cwd || '').toLowerCase().includes(q) ||
          (s.sessionId || '').toLowerCase().includes(q) ||
          Boolean(state.searchSnippets[s.sessionId]);
      }
      if (state.filter === 'recent') return !m?.archived;
      if (state.filter === 'pinned') return Boolean(m?.pinned) && !m?.archived;
      if (state.filter === 'archived') return Boolean(m?.archived);
      return true;
    })
    .map((s, idx) => ({ s, idx }))
    .sort((a, b) => {
      const pinDiff = Number(Boolean(state.meta[b.s.sessionId]?.pinned)) -
        Number(Boolean(state.meta[a.s.sessionId]?.pinned));
      if (pinDiff !== 0) return pinDiff;
      const recDiff = sessionRecencyScore(b.s) - sessionRecencyScore(a.s);
      return recDiff !== 0 ? recDiff : a.idx - b.idx;
    })
    .map((x) => x.s);

  const isCappedRecent = !q && state.filter === 'recent' && matched.length > RECENT_SESSION_LIMIT;
  const visible = isCappedRecent ? matched.slice(0, RECENT_SESSION_LIMIT) : matched;
  if (isCappedRecent && state.sessionId && !visible.some((s) => s.sessionId === state.sessionId)) {
    const current = matched.find((s) => s.sessionId === state.sessionId);
    if (current) visible.push(current);
  }

  if (!visible.length) {
    const emptyMsg = q
      ? 'No sessions match.'
      : (state.filter === 'archived'
        ? 'No archived sessions.'
        : (state.filter === 'pinned' ? 'No pinned sessions.' : 'No recent sessions yet.'));
    const html = `<div class="rs-muted" style="padding:0.5rem">${emptyMsg}</div>`;
    if (list.innerHTML !== html) list.innerHTML = html;
    return;
  }

  // Index existing session rows by sessionId so live badge updates patch in-place
  // without tearing down DOM nodes mid-click.
  const existingRows = new Map<string, HTMLElement>();
  list.querySelectorAll<HTMLElement>(':scope > .rs-session-row[data-session-id]').forEach((el) => {
    const sid = el.dataset.sessionId;
    if (sid) existingRows.set(sid, el);
  });
  let moreBtn = list.querySelector<HTMLButtonElement>(':scope > .rs-session-more-btn');
  Array.from(list.children).forEach((ch) => {
    if (!ch.classList.contains('rs-session-row') && !ch.classList.contains('rs-session-more-btn')) {
      ch.remove();
    }
  });

  const desiredIds = new Set(visible.map((s) => s.sessionId));
  existingRows.forEach((el, sid) => {
    if (!desiredIds.has(sid)) {
      el.remove();
      existingRows.delete(sid);
    }
  });

  let cursor: Element | null = list.firstElementChild;
  for (const s of visible) {
    let row = existingRows.get(s.sessionId);
    if (!row) {
      row = document.createElement('div');
      row.className = 'rs-session-row';
      row.dataset.sessionId = s.sessionId;
      row.innerHTML = SESSION_ROW_HTML;
    }
    patchSessionRow(row, s);
    if (row !== cursor) list.insertBefore(row, cursor);
    else cursor = cursor.nextElementSibling;
  }

  if (isCappedRecent) {
    if (!moreBtn) {
      moreBtn = document.createElement('button');
      moreBtn.type = 'button';
      moreBtn.className = 'rs-session-more-btn';
    }
    const label = `Show all (${matched.length})…`;
    if (moreBtn.textContent !== label) moreBtn.textContent = label;
    if (moreBtn !== list.lastElementChild) list.appendChild(moreBtn);
  } else if (moreBtn) {
    moreBtn.remove();
  }
  syncTabStatus();
}

export async function updateMeta(
  sessionId: string,
  patch: Record<string, unknown>,
): Promise<void> {
  const res = await apiPost<SessionMetaRecord>('/api/meta', { session_id: sessionId, ...patch });
  if (res) state.meta[sessionId] = res;
  renderSessions();
  void unifiedMenu.refreshUnifiedSessions();
}

function syncCatalogActiveTurns(rawTurns: unknown[], agentId: string | null): void {
  const activeIds = new Set<string>();
  let turnsChanged = false;
  for (const rawTurn of rawTurns) {
    if (!isRecord(rawTurn) || typeof rawTurn.session_id !== 'string' || !rawTurn.session_id) {
      continue;
    }
    const turnSid = rawTurn.session_id;
    activeIds.add(turnSid);
    const prev = state.activeTurns.get(turnSid);
    const nextLabel = (typeof rawTurn.label === 'string' && rawTurn.label) || prev?.label ||
      'Working…';
    const nextAgent = (typeof rawTurn.agent_id === 'string' && rawTurn.agent_id) ||
      prev?.agent_id || agentId || state.activeAgentId || '';
    if (!prev || prev.label !== nextLabel || prev.agent_id !== nextAgent) {
      state.activeTurns.set(turnSid, {
        agent_id: nextAgent,
        session_id: turnSid,
        label: nextLabel,
        started_at: prev?.started_at || Math.floor(Date.now() / 1000),
      });
      turnsChanged = true;
    }
  }
  for (const sid of Array.from(state.activeTurns.keys())) {
    if (!activeIds.has(sid) && !state.localPromptSessions.has(sid)) {
      state.activeTurns.delete(sid);
      turnsChanged = true;
    }
  }
  if (!turnsChanged) return;
  if (state.sessionId && !state.isReplaying) {
    const wasGen = state.isGenerating;
    const curTurn = state.activeTurns.get(state.sessionId);
    const hasPendingInput = Boolean(
      state.pendingPermissions.get(state.sessionId)?.length ||
        state.pendingElicitations.get(state.sessionId)?.length,
    );
    if (curTurn) {
      setLiveActivity(curTurn.label || 'Working…');
      if (!wasGen && !state.localPromptSessions.has(state.sessionId)) {
        void appHooks.refreshCurrentSessionSnapshotSilently();
      }
    } else if (wasGen && !state.localPromptSessions.has(state.sessionId) && !hasPendingInput) {
      setLiveActivity(null);
      void appHooks.refreshCurrentSessionSnapshotSilently();
      void appHooks.drainPromptQueue(state.sessionId);
    }
  }
  updateAgentChipActivity();
  scheduleActiveTurnsPoll();
}

export function applySessionCatalog(
  catalog: unknown,
  agentId: string | null,
  activeSeqBefore?: number,
): void {
  const nextList: SessionRecord[] = [];
  if (isRecord(catalog) && Array.isArray(catalog.sessions)) {
    state.meta = {};
    for (const rawEntry of catalog.sessions) {
      if (!isRecord(rawEntry) || typeof rawEntry.session_id !== 'string' || !rawEntry.session_id) {
        continue;
      }
      const sid = rawEntry.session_id;
      const title = typeof rawEntry.title === 'string'
        ? sanitizeSessionTitle(rawEntry.title)
        : null;
      const cwd = typeof rawEntry.cwd === 'string' && rawEntry.cwd ? rawEntry.cwd : null;
      const updatedAt = typeof rawEntry.updated_at === 'number' ? rawEntry.updated_at : 0;
      state.meta[sid] = {
        session_id: sid,
        pinned: Boolean(rawEntry.pinned),
        archived: Boolean(rawEntry.archived),
        title,
        cwd,
        updated_at: updatedAt,
      };
      nextList.push({
        sessionId: sid,
        title,
        cwd,
        updated_at: updatedAt,
        sessionRole: typeof rawEntry.session_role === 'string' ? rawEntry.session_role : null,
        parentSessionId: typeof rawEntry.parent_session_id === 'string'
          ? rawEntry.parent_session_id
          : null,
        liveState: typeof rawEntry.live_state === 'string' ? rawEntry.live_state : null,
        messageCount: typeof rawEntry.message_count === 'number' ? rawEntry.message_count : null,
        revisionCount: typeof rawEntry.revision_count === 'number' ? rawEntry.revision_count : null,
      });
    }
    if (
      Array.isArray(catalog.active_turns) &&
      (activeSeqBefore === undefined || (state.activeTurnsSeq || 0) === activeSeqBefore)
    ) {
      syncCatalogActiveTurns(catalog.active_turns, agentId);
    }
  }
  const prevById = new Map(state.sessions.map((s) => [s.sessionId, s]));
  if (state.sessionId && !nextList.some((s) => s.sessionId === state.sessionId)) {
    const prev = prevById.get(state.sessionId);
    const m = state.meta[state.sessionId];
    nextList.unshift({
      sessionId: state.sessionId,
      title: prev?.title || m?.title || null,
      cwd: prev?.cwd || m?.cwd || state.cwd || null,
    });
  }
  state.sessions = nextList;
  renderSessions();
}

let latestRefreshInFlight: {
  seq: number;
  ws: WebSocket | null;
  agentId: string | null;
  promise: Promise<void>;
} | null = null;

export function refreshSessions(): Promise<void> {
  const ws = state.ws;
  const agentId = state.activeAgentId;
  const reqSeq = ++state.refreshSessionsSeq;
  const activeSeqBefore = state.activeTurnsSeq || 0;
  const qAgent = agentId ? `?agent=${encodeURIComponent(agentId)}` : '';
  const run = (async (): Promise<void> => {
    const catalog = await apiGet<SessionCatalogPayload>(`/api/sessions${qAgent}`).catch(() => null);
    if (state.ws !== ws || state.activeAgentId !== agentId) return;
    if (reqSeq !== state.refreshSessionsSeq) {
      const newer = latestRefreshInFlight;
      if (newer && newer.seq !== reqSeq && newer.ws === ws && newer.agentId === agentId) {
        await newer.promise;
      }
      return;
    }
    applySessionCatalog(catalog, agentId, activeSeqBefore);
    void wt.refreshWorktrees();
    void unifiedMenu.refreshUnifiedSessions();
  })().finally(() => {
    if (latestRefreshInFlight?.seq === reqSeq) latestRefreshInFlight = null;
  });
  latestRefreshInFlight = { seq: reqSeq, ws, agentId, promise: run };
  return run;
}
Object.assign(appHooks, {
  renderSessions,
  sessionRecencyScore,
  respondPermission,
  updateMeta,
  refreshSessions,
});
