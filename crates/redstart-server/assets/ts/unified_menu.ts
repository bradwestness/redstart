/** Stage 3: Unified cross-host + cross-agent Recents menu, Filter popover, and topbar context. */
import { apiGet } from '@rs/api';
import { $, escapeHtml, getShellEl, lucideSvg } from '@rs/dom';
import { buildRemoteJumpUrl, isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import { openTeleportDialog } from '@rs/worktree_teleport';
import { openHandoffDialog } from '@rs/session_handoff';
import { appHooks, hasDraftForAgent, state } from '@rs/state';
import * as wt from '@rs/worktrees';
import {
  countActiveAdvancedFilters,
  filterUnifiedSessions,
  type FleetSessionsPayload,
  formatUnifiedMetaParts,
  formatUnifiedSessionTitle,
  parseFleetSessionsPayload,
  partitionUnifiedLiveRecent,
  readStoredUnifiedTab,
  resolveLocalSessionUpdatedAt,
  sortUnifiedSessions,
  type UnifiedFilterTab,
  type UnifiedMenuFilters,
  unifiedSessionLiveRank,
  type UnifiedSessionRecord,
  writeStoredUnifiedTab,
} from '@rs/unified_menu_logic';

export * from '@rs/unified_menu_logic';

type UnifiedFetchStatus = 'idle' | 'loading' | 'ready' | 'unsupported';

let unifiedPayload: FleetSessionsPayload | null = null;
let unifiedPayloadActiveTurnsSeq = 0;
let unifiedPayloadSyncedSeq = 0;
let unifiedFetchGen = 0;
let unifiedFetchStatus: UnifiedFetchStatus = 'idle';
let unifiedInFlightPromise: Promise<void> | null = null;
let unifiedInFlightArchived: boolean | null = null;
let menuInitialized = false;
const filters: UnifiedMenuFilters = {
  tab: 'live',
  hostId: null,
  agentId: null,
  includeArchived: false,
};

export function resetUnifiedMenuForTest(): void {
  unifiedPayload = null;
  unifiedPayloadActiveTurnsSeq = 0;
  unifiedPayloadSyncedSeq = 0;
  unifiedFetchGen += 1;
  unifiedFetchStatus = 'idle';
  unifiedInFlightPromise = null;
  unifiedInFlightArchived = null;
  menuInitialized = false;
  filters.tab = 'live';
  filters.hostId = null;
  filters.agentId = null;
  filters.includeArchived = false;
}

export const getUnifiedPayload = (): FleetSessionsPayload | null => unifiedPayload;
export const getUnifiedFilters = (): Readonly<UnifiedMenuFilters> => filters;

export function setUnifiedFilterTab(tab: UnifiedFilterTab): void {
  filters.tab = tab;
  writeStoredUnifiedTab(tab);
}

/** Quietly updates `<host> · <agent>` in the active chat topbar. */
export function syncTopbarHostAgent(): void {
  const el = $('rs-topbar-host-agent');
  if (!el) return;
  const hostName = (el.dataset.hostName || unifiedPayload?.self_host_name || '').trim();
  const active = state.agents.find((a) => a.id === state.activeAgentId);
  const base = (active?.label || active?.name || state.activeAgentId || '').trim();
  const agent = active?.remote_host_name ? `${base} (via ${active.remote_host_name})` : base;
  el.textContent = [hostName, agent].filter(Boolean).join(' · ') || 'Redstart';
}

function renderFilterPopoverControls(): void {
  const payload = unifiedPayload;
  const hostsWrap = $('rs-filter-hosts-wrap');
  const hostChips = $('rs-filter-host-chips');
  if (hostsWrap && hostChips) {
    const showHosts = Boolean(payload && payload.hosts.length > 1);
    hostsWrap.hidden = !showHosts;
    if (showHosts && payload) {
      hostChips.innerHTML = '';
      const allBtn = document.createElement('button');
      allBtn.type = 'button';
      allBtn.className = 'rs-chip' + (filters.hostId === null ? ' active' : '');
      allBtn.textContent = 'All hosts';
      allBtn.onclick = () => {
        filters.hostId = null;
        syncFilterUi();
        appHooks.renderSessions();
      };
      hostChips.appendChild(allBtn);
      for (const h of payload.hosts) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'rs-chip' + (filters.hostId === h.host_id ? ' active' : '');
        b.dataset.hostId = h.host_id;
        if (h.is_self) b.dataset.isSelf = '1';
        b.textContent = h.is_self ? `${h.host_name} (this)` : h.host_name;
        b.onclick = () => {
          filters.hostId = filters.hostId === h.host_id ? null : h.host_id;
          syncFilterUi();
          appHooks.renderSessions();
        };
        hostChips.appendChild(b);
      }
    }
  }
  const agentsWrap = $('rs-filter-agents-wrap');
  const agentChips = $('rs-filter-agent-chips');
  const agents = payload?.agents.length ? payload.agents : state.agents.map((a) => ({
    id: a.id,
    label: a.label ?? a.name ?? a.id,
  }));
  if (agentsWrap && agentChips) {
    const showAgents = agents.length > 1;
    agentsWrap.hidden = !showAgents;
    if (showAgents) {
      agentChips.innerHTML = '';
      const allBtn = document.createElement('button');
      allBtn.type = 'button';
      allBtn.className = 'rs-chip' + (filters.agentId === null ? ' active' : '');
      allBtn.textContent = 'All agents';
      allBtn.onclick = () => {
        filters.agentId = null;
        syncFilterUi();
        appHooks.renderSessions();
      };
      agentChips.appendChild(allBtn);
      for (const a of agents) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'rs-chip' + (filters.agentId === a.id ? ' active' : '');
        b.setAttribute('data-agent-id', a.id);
        b.textContent = a.label;
        b.onclick = () => {
          filters.agentId = filters.agentId === a.id ? null : a.id;
          syncFilterUi();
          appHooks.renderSessions();
        };
        agentChips.appendChild(b);
      }
    }
  }
}

export function syncFilterUi(): void {
  const badge = $('rs-menu-filter-badge');
  const resetBtn = $('rs-filter-reset-btn');
  const filterBtn = $('rs-menu-filter-btn');
  const archivedCb = $<HTMLInputElement>('rs-filter-archived-cb');
  const count = countActiveAdvancedFilters(filters);
  if (badge) {
    badge.hidden = count === 0;
    badge.textContent = String(count);
  }
  if (resetBtn) resetBtn.hidden = count === 0;
  if (filterBtn) filterBtn.classList.toggle('active', count > 0);
  if (archivedCb) archivedCb.checked = filters.includeArchived;
  renderFilterPopoverControls();
}

export function refreshUnifiedSessions(opts?: { force?: boolean }): Promise<void> {
  const includeArchived = Boolean(filters.includeArchived);
  if (unifiedInFlightPromise && !opts?.force && unifiedInFlightArchived === includeArchived) {
    return unifiedInFlightPromise;
  }
  const gen = ++unifiedFetchGen;
  const activeTurnsSeqAtFetch = state.activeTurnsSeq || 0;
  const activeTurnsSyncedSeqAtFetch = state.activeTurnsSyncedSeq || 0;
  const archived = includeArchived ? 'true' : 'false';
  if (!unifiedPayload && unifiedFetchStatus === 'idle') unifiedFetchStatus = 'loading';
  unifiedInFlightArchived = includeArchived;
  const promise = (async (): Promise<void> => {
    try {
      const raw = await apiGet<unknown>(
        `/api/fleet/sessions?limit=60&include_archived=${archived}`,
      );
      if (gen !== unifiedFetchGen) return;
      const parsed = parseFleetSessionsPayload(raw);
      if (!parsed) {
        if (!unifiedPayload) {
          unifiedFetchStatus = 'unsupported';
          appHooks.renderSessions();
        }
        return;
      }
      unifiedPayload = parsed;
      unifiedPayloadActiveTurnsSeq = activeTurnsSeqAtFetch;
      unifiedPayloadSyncedSeq = activeTurnsSyncedSeqAtFetch;
      unifiedFetchStatus = 'ready';
      syncFilterUi();
      syncTopbarHostAgent();
      appHooks.renderSessions();
    } catch {
      if (gen !== unifiedFetchGen) return;
      // Older server without /api/fleet/sessions: sessions.ts falls back cleanly to local state.sessions.
      if (!unifiedPayload) {
        unifiedFetchStatus = 'unsupported';
        appHooks.renderSessions();
      }
    } finally {
      if (gen === unifiedFetchGen) {
        unifiedInFlightPromise = null;
        unifiedInFlightArchived = null;
      }
    }
  })();
  unifiedInFlightPromise = promise;
  return promise;
}

/** Renders the unified cross-host + cross-agent session list into `list`. Returns true if rendered. */
export function renderUnifiedSessionsInto(list: HTMLElement): boolean {
  const payload = unifiedPayload;
  if (!payload) {
    // While the initial cross-host fetch is in flight, hold the loading placeholder instead of
    // flashing the legacy single-host/single-agent list before swapping it out a second later.
    if (unifiedFetchStatus === 'loading') {
      if (!list.querySelector('.rs-session-row') && !list.textContent?.trim()) {
        list.innerHTML =
          '<div class="rs-muted" style="padding:0.5rem 0.4rem;">Loading sessions…</div>';
      }
      return true;
    }
    return false;
  }
  const query = state.searchQuery || ($<HTMLInputElement>('rs-search-input')?.value ?? '');
  const merged = sortUnifiedSessions(overlayLocalLiveState(payload.sessions));
  const matched = filterUnifiedSessions(merged, filters, query, state.searchSnippets);
  const showHost = payload.has_multiple_hosts;
  const showAgent = payload.agents.length > 1 || state.agents.length > 1;

  const errorsHtml = payload.errors.length
    ? `<div class="rs-unified-errors" role="status">${
      payload.errors.map((e) => {
        const host = e.host_name || e.host_id;
        const full = `${host}: ${e.error}`;
        return `<div class="rs-unified-error-row" title="${escapeHtml(full)}">${
          lucideSvg('alertTriangle', 13)
        }<span><strong>${escapeHtml(host)}</strong> · ${escapeHtml(e.error)}</span></div>`;
      }).join('')
    }</div>`
    : '';

  if (!matched.length) {
    const emptyCopy = query.trim()
      ? 'No matching sessions.'
      : (filters.tab === 'live'
        ? 'No live sessions.'
        : (filters.tab === 'pinned' ? 'No pinned sessions.' : 'No sessions yet.'));
    list.innerHTML =
      `${errorsHtml}<div class="rs-muted" style="padding:0.5rem 0.4rem;">${emptyCopy}</div>`;
    return true;
  }

  const renderRow = (item: UnifiedSessionRecord): string => {
    const isActive = item.is_self && item.session_id === state.sessionId &&
      (!state.activeAgentId || item.agent_id === state.activeAgentId);
    const liveRank = unifiedSessionLiveRank(item);
    const title = escapeHtml(formatUnifiedSessionTitle(item.title, item.cwd, item.session_id));
    const parts = formatUnifiedMetaParts(item, showHost, showAgent);
    const metaBits: string[] = [];
    if (parts.agent) {
      metaBits.push(`<span class="rs-session-agent-tag">${escapeHtml(parts.agent)}</span>`);
    }
    if (parts.host) {
      metaBits.push(`<span class="rs-session-host-tag rs-mono">${escapeHtml(parts.host)}</span>`);
    }
    if (parts.folder) metaBits.push(`<span class="rs-mono">${escapeHtml(parts.folder)}</span>`);
    if (parts.age) metaBits.push(`<span>${escapeHtml(parts.age)}</span>`);
    const pinPrefix = item.pinned
      ? `<span class="rs-pin-mark" title="Pinned">${lucideSvg('pin', 12)}</span>`
      : '';
    const liveDot = liveRank === 2
      ? '<span class="rs-live-dot" title="Running"></span>'
      : liveRank === 1
      ? `<span class="rs-live-dot is-live-ok" title="${
        item.live_state === 'live_external' ? 'Live · CLI' : 'Live'
      }"></span>`
      : '';
    const miniBtn = (act: string, title: string, icon: string, cls = ''): string =>
      `<button type="button" class="rs-mini-icon-btn${cls}" data-action="${act}" title="${title}" aria-label="${title}">${icon}</button>`;
    const handoffBtn = (showAgent || showHost)
      ? miniBtn('handoff', 'Switch agent — continue in this workspace', lucideSvg('bot', 13))
      : '';
    const teleportBtn = showHost && item.cwd
      ? miniBtn('teleport', 'Move to host — copy worktree', lucideSvg('monitorUp', 13))
      : '';
    const pinLabel = item.pinned ? 'Unpin session' : 'Pin session';
    const archLabel = item.archived ? 'Restore session' : 'Archive session';
    const actions = item.is_self
      ? `<div class="rs-row-actions"><button type="button" class="rs-mini-icon-btn rs-wt-clean-btn" data-action="cleanup-worktree" hidden></button>` +
        handoffBtn + teleportBtn +
        miniBtn('pin', pinLabel, lucideSvg('pin', 14), item.pinned ? ' active' : '') +
        miniBtn('archive', archLabel, lucideSvg(item.archived ? 'archiveRestore' : 'archive', 14)) +
        `</div>`
      : '';
    const snippet = item.is_self && query.trim()
      ? (state.searchSnippets[item.session_id] || '')
      : '';
    const snippetHtml = snippet
      ? `<div class="rs-session-snippet">${escapeHtml(snippet)}</div>`
      : '';
    return (
      `<div class="rs-session-row${isActive ? ' active' : ''}" tabindex="0" data-unified="1"` +
      ` data-session-id="${escapeHtml(item.session_id)}" data-agent-id="${
        escapeHtml(item.agent_id)
      }"` +
      ` data-is-self="${item.is_self ? '1' : '0'}" data-pinned="${item.pinned ? '1' : '0'}"` +
      ` data-archived="${item.archived ? '1' : '0'}" data-host-url="${
        escapeHtml(item.host_web_url)
      }"` +
      ` data-cwd="${escapeHtml(item.cwd ?? '')}"><div class="rs-session-meta">` +
      `<div class="rs-session-title">${liveDot}${pinPrefix}<span class="rs-session-title-text">${title}</span></div>` +
      `<div class="rs-session-submeta">${
        metaBits.join('<span class="rs-meta-sep">·</span>')
      }</div>` +
      `<div class="rs-session-wt" hidden></div>${snippetHtml}</div>${actions}</div>`
    );
  };

  const groups = partitionUnifiedLiveRecent(matched, filters.tab);
  const rowsHtml = groups.showDividers
    ? `<div class="rs-session-group-hdr" role="presentation">Live</div>` +
      groups.live.map(renderRow).join('') +
      `<div class="rs-session-group-hdr" role="presentation">Recent</div>` +
      groups.recent.map(renderRow).join('')
    : matched.map(renderRow).join('');
  list.innerHTML = errorsHtml + rowsHtml;

  list.querySelectorAll<HTMLElement>('.rs-session-row[data-is-self="1"]').forEach((row) => {
    const sid = row.dataset.sessionId;
    if (!sid) return;
    wt.patchSessionWorktreeUi(row, { sessionId: sid, cwd: row.dataset.cwd || null });
  });
  return true;
}

function overlayLocalLiveState(items: readonly UnifiedSessionRecord[]): UnifiedSessionRecord[] {
  const activeAgent = state.activeAgentId || '';
  const isActiveTurnsAuth = Boolean(
    state.ws?.readyState === WebSocket.OPEN && state.activeTurnsSynced &&
      (state.activeTurnsSyncedSeq || 0) > unifiedPayloadSyncedSeq,
  );
  const wasClearedAfterFleetFetch = (sid: string): boolean =>
    (state.clearedActiveTurnsAt.get(sid) ?? 0) > unifiedPayloadActiveTurnsSeq;
  const seenSelf = new Set<string>();
  const updated = items.map((item) => {
    if (!item.is_self) return item;
    seenSelf.add(item.session_id);
    const meta = state.meta[item.session_id];
    const rawTurn = state.activeTurns.get(item.session_id) ?? null;
    const localTurn =
      rawTurn && (!rawTurn.agent_id || !item.agent_id || rawTurn.agent_id === item.agent_id)
        ? rawTurn
        : null;
    const cleared = isActiveTurnsAuth || wasClearedAfterFleetFetch(item.session_id);
    const activeTurn = localTurn ?? (cleared ? null : (item.active_turn ?? null));
    const liveState = cleared && !activeTurn && item.live_state === 'active_turn'
      ? null
      : (item.live_state ?? null);
    return {
      ...item,
      pinned: meta?.pinned ?? item.pinned,
      archived: meta?.archived ?? item.archived,
      title: meta?.title || item.title,
      active_turn: activeTurn,
      live_state: liveState,
    };
  });
  if (unifiedPayload && activeAgent) {
    const activeLabel = state.agents.find((a) => a.id === activeAgent)?.label ?? activeAgent;
    for (const s of state.sessions) {
      if (!s.sessionId || seenSelf.has(s.sessionId)) continue;
      const meta = state.meta[s.sessionId];
      const localTurn = state.activeTurns.get(s.sessionId) ?? null;
      const cleared = isActiveTurnsAuth || wasClearedAfterFleetFetch(s.sessionId);
      const isLiveDraft = s.sessionId === state.sessionId ||
        hasDraftForAgent(s.sessionId, activeAgent, true);
      const liveState = cleared && !localTurn && s.liveState === 'active_turn'
        ? null
        : (s.liveState ?? (isLiveDraft ? 'live_local' : null));
      updated.unshift({
        host_id: unifiedPayload.self_host_id,
        host_name: unifiedPayload.self_host_name,
        host_web_url: '',
        host_ws_url: '',
        is_self: true,
        agent_id: activeAgent,
        agent_label: activeLabel,
        session_id: s.sessionId,
        title: meta?.title || s.title || null,
        cwd: meta?.cwd || s.cwd || null,
        updated_at: resolveLocalSessionUpdatedAt(
          s.updated_at ?? s.updatedAt,
          meta?.updated_at,
          appHooks.sessionRecencyScore(s),
        ),
        pinned: Boolean(meta?.pinned),
        archived: Boolean(meta?.archived),
        active_turn: localTurn,
        live_state: liveState,
      });
    }
  }
  return updated;
}

export function handleUnifiedRowSelection(row: HTMLElement, ev: MouseEvent | Event): boolean {
  if (row.dataset.unified !== '1') return false;
  const sid = (row.dataset.sessionId || '').trim();
  if (!sid) return false;
  const targetEl = ev.target instanceof Element ? ev.target : null;
  if (targetEl?.closest('button[data-action="handoff"]')) {
    ev.stopPropagation();
    void openHandoffDialog({
      cwd: row.dataset.cwd || state.cwd,
      sessionId: sid,
      sourceAgentId: row.dataset.agentId || state.activeAgentId,
    });
    return true;
  }
  if (targetEl?.closest('button[data-action="teleport"]')) {
    ev.stopPropagation();
    void openTeleportDialog({
      cwd: row.dataset.cwd || state.cwd,
      sessionId: sid,
      sourceAgentId: row.dataset.agentId || state.activeAgentId,
    });
    return true;
  }
  const agentId = (row.dataset.agentId || '').trim() || null;
  const isSelf = row.dataset.isSelf === '1';
  const hostUrl = (row.dataset.hostUrl || '').trim();
  const cwd = (row.dataset.cwd || '').trim() || undefined;
  getShellEl()?.classList.remove('show-mobile-sidebar');
  if (isSelf) {
    const existing = state.sessions.find((s) => s.sessionId === sid) ?? { sessionId: sid, cwd };
    if (agentId && agentId !== state.activeAgentId) {
      void appHooks.jumpToAgentSession(agentId, existing);
    } else {
      void appHooks.selectSession(existing);
    }
    return true;
  }
  const jumpUrl = buildRemoteJumpUrl(hostUrl, sid, agentId ?? undefined);
  if (isSafeHostJumpUrl(jumpUrl)) {
    const metaClick = ev instanceof MouseEvent && (ev.metaKey || ev.ctrlKey);
    if (metaClick) globalThis.open(jumpUrl, '_blank', 'noopener');
    else globalThis.location.assign(jumpUrl);
  }
  return true;
}

export function initUnifiedMenu(): void {
  if (menuInitialized || typeof document === 'undefined') return;
  menuInitialized = true;
  filters.tab = readStoredUnifiedTab();
  state.filter = filters.tab;
  $('rs-filter-chips')?.querySelectorAll<HTMLElement>('.rs-chip[data-filter]').forEach((c) => {
    c.classList.toggle('active', c.dataset.filter === filters.tab);
  });
  const filterBtn = $('rs-menu-filter-btn');
  const popover = $('rs-menu-filter-popover');
  const archivedCb = $<HTMLInputElement>('rs-filter-archived-cb');
  const resetBtn = $('rs-filter-reset-btn');

  filterBtn?.addEventListener('click', () => {
    if (!popover) return;
    const nextOpen = popover.hidden;
    popover.hidden = !nextOpen;
    filterBtn.setAttribute('aria-expanded', nextOpen ? 'true' : 'false');
    if (nextOpen) renderFilterPopoverControls();
  });

  archivedCb?.addEventListener('change', () => {
    filters.includeArchived = Boolean(archivedCb.checked);
    syncFilterUi();
    void refreshUnifiedSessions();
  });

  resetBtn?.addEventListener('click', () => {
    filters.hostId = null;
    filters.agentId = null;
    filters.includeArchived = false;
    syncFilterUi();
    void refreshUnifiedSessions();
  });

  syncTopbarHostAgent();
  void refreshUnifiedSessions();
}
