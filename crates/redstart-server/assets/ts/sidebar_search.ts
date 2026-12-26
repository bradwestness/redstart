/** Unified sidebar search controller coordinating local `/api/search` and `/api/fleet/search`. */
import { apiGet } from '@rs/api';
import { $, escapeHtml, isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import { formatUnifiedSessionTitle } from '@rs/unified_menu_logic';

interface FleetSearchHitJson {
  host_id: string;
  host_name: string;
  host_web_url: string;
  is_self: boolean;
  session_id: string;
  agent_id?: string | null;
  session_title?: string | null;
  cwd?: string | null;
  snippet: string;
  from_local_index?: boolean;
}

interface FleetSearchJson {
  query?: string;
  hits?: FleetSearchHitJson[];
  searched_hosts?: number;
}

interface ActiveCrossHostSearch {
  scheduleMicrotaskSync: () => void;
  cancelAndClearRemote: () => void;
}

let activeCrossHost: ActiveCrossHostSearch | null = null;
let localSearchTimer: ReturnType<typeof setTimeout> | null = null;
let localSearchSeq = 0;
let localSearchBound = false;

/** Resets module-level sidebar search timers and handles between unit tests. */
export function resetSidebarSearchForTest(): void {
  localSearchSeq += 1;
  if (localSearchTimer !== null) {
    clearTimeout(localSearchTimer);
    localSearchTimer = null;
  }
  localSearchBound = false;
  activeCrossHost?.cancelAndClearRemote();
  activeCrossHost = null;
}

/** Returns true when cross-host fleet search owns local snippet population for the current view. */
export function isFleetSearchHandlingLocal(): boolean {
  const toggleBtn = $('rs-search-all-hosts-btn');
  if (!$('rs-remote-search-list')) return false;
  const allHostsActive = !toggleBtn || toggleBtn.classList.contains('active');
  const tabAllowed = Boolean(toggleBtn) || state.filter === 'recent' || state.filter === 'all';
  return allHostsActive && tabAllowed;
}

function parseLocalSnippets(hits: unknown): Record<string, string> {
  const next: Record<string, string> = {};
  for (const h of Array.isArray(hits) ? hits : []) {
    if (isRecord(h) && typeof h.session_id === 'string' && typeof h.snippet === 'string') {
      next[h.session_id] = h.snippet;
    }
  }
  return next;
}

function cancelLocalSearch(): void {
  localSearchSeq += 1;
  if (localSearchTimer !== null) {
    clearTimeout(localSearchTimer);
    localSearchTimer = null;
  }
}

function runLocalSearchNow(rawQuery: string): void {
  const trimmed = rawQuery.trim();
  if (trimmed.length < 2 || isFleetSearchHandlingLocal()) {
    cancelLocalSearch();
    return;
  }
  const mySeq = ++localSearchSeq;
  void apiGet<unknown>(`/api/search?q=${encodeURIComponent(trimmed)}`)
    .then((hits) => {
      if (
        mySeq !== localSearchSeq ||
        state.searchQuery.trim() !== trimmed ||
        isFleetSearchHandlingLocal()
      ) {
        return;
      }
      state.searchSnippets = parseLocalSnippets(hits);
      appHooks.renderSessions();
    })
    .catch(() => {
      if (
        mySeq !== localSearchSeq ||
        state.searchQuery.trim() !== trimmed ||
        isFleetSearchHandlingLocal()
      ) {
        return;
      }
      state.searchSnippets = {};
      appHooks.renderSessions();
    });
}

/**
 * Reconciles pending local vs cross-host search requests whenever the active session tab
 * or legacy cross-host scope toggle changes.
 */
export function syncSidebarSearchOnFilterChange(): void {
  cancelLocalSearch();
  if (isFleetSearchHandlingLocal()) {
    activeCrossHost?.scheduleMicrotaskSync();
    return;
  }
  activeCrossHost?.cancelAndClearRemote();
  if (!localSearchBound) return;
  const trimmed = state.searchQuery.trim();
  if (trimmed.length >= 2) {
    runLocalSearchNow(trimmed);
  }
}

/** Binds `#rs-search-input` for local session filtering and `/api/search` when fleet search is inactive. */
export function bindLocalSidebarSearch(): () => void {
  cancelLocalSearch();
  const searchInp = $<HTMLInputElement>('rs-search-input');
  if (!searchInp) {
    localSearchBound = false;
    return () => {
      cancelLocalSearch();
    };
  }
  localSearchBound = true;
  let lastTrimmed = state.searchQuery.trim();

  const onInput = (): void => {
    const nextRaw = searchInp.value;
    const nextTrimmed = nextRaw.trim();
    state.searchQuery = nextRaw;
    cancelLocalSearch();
    if (nextTrimmed !== lastTrimmed) {
      state.searchSnippets = {};
      lastTrimmed = nextTrimmed;
    }
    if (nextTrimmed.length < 2) {
      state.searchSnippets = {};
      appHooks.renderSessions();
      return;
    }
    if (isFleetSearchHandlingLocal()) {
      appHooks.renderSessions();
      return;
    }
    localSearchTimer = setTimeout(() => {
      localSearchTimer = null;
      runLocalSearchNow(state.searchQuery);
    }, 150);
    appHooks.renderSessions();
  };

  searchInp.addEventListener('input', onInput);
  return () => {
    cancelLocalSearch();
    searchInp.removeEventListener('input', onInput);
    localSearchBound = false;
  };
}

/** Binds cross-host `/api/fleet/search` with stale-response guards and legacy `/api/search` fallback. */
export function initSidebarCrossHostSearch(
  buildRemoteJumpUrl: (webUrl: string, sessionId: string, agentId?: string) => string,
): void {
  const btn = $<HTMLButtonElement>('rs-search-all-hosts-btn');
  const inp = $<HTMLInputElement>('rs-search-input');
  const remoteList = $('rs-remote-search-list');
  if (!inp || !remoteList) return;

  // When the legacy toggle button is absent (Stage 3 unified menu), cross-host search is always on.
  let allHosts = !btn;
  let searchSeq = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let microtaskQueued = false;
  let lastHits: FleetSearchHitJson[] = [];
  let lastHostCount = 1;
  let lastQuery = '';
  let lastInputTrimmed = inp.value.trim();

  const clearRemote = (): void => {
    remoteList.hidden = true;
    remoteList.innerHTML = '';
  };

  const cancelAndClearRemote = (): void => {
    clearTimeout(timer);
    timer = undefined;
    searchSeq += 1;
    lastQuery = '';
    lastHits = [];
    clearRemote();
  };

  const readActiveChipFilter = (containerId: string, attr: string): string | null => {
    const active = $(containerId)?.querySelector<HTMLElement>('.active');
    const val = (active?.getAttribute(attr) || '').trim();
    return val || null;
  };

  const renderHits = (hits: FleetSearchHitJson[], hostCount: number): void => {
    const hostFilter = readActiveChipFilter('rs-filter-host-chips', 'data-host-id');
    const agentFilter = readActiveChipFilter('rs-filter-agent-chips', 'data-agent-id');
    const selfHostId = ($('rs-filter-host-chips')?.querySelector<HTMLElement>('[data-is-self="1"]')
      ?.getAttribute('data-host-id') || '').trim();
    if (hostFilter && selfHostId && hostFilter === selfHostId) {
      clearRemote();
      return;
    }
    const remoteOnly = hits.filter((h) => {
      if (h.is_self) return false;
      if (hostFilter && h.host_id !== hostFilter) return false;
      if (agentFilter && (h.agent_id || '').trim() !== agentFilter) return false;
      return true;
    });
    if (!remoteOnly.length) {
      if (!btn && (hostCount <= 1 || hostFilter || agentFilter)) {
        clearRemote();
        return;
      }
      remoteList.innerHTML =
        `<div class="rs-remote-search-divider">Other hosts (${hostCount} searched)</div>` +
        `<div class="rs-muted" style="padding:0.35rem 0.55rem;font-size:0.78rem;">No matches on other hosts.</div>`;
      remoteList.hidden = false;
      return;
    }
    const rows = remoteOnly.map((hit) => {
      const title = escapeHtml(
        formatUnifiedSessionTitle(hit.session_title, hit.cwd, hit.session_id),
      );
      const badge = escapeHtml(hit.from_local_index ? `${hit.host_name} · Cached` : hit.host_name);
      const snip = escapeHtml(hit.snippet || '');
      const agentId = (hit.agent_id || '').trim();
      const jumpUrl = escapeHtml(buildRemoteJumpUrl(hit.host_web_url, hit.session_id, agentId));
      return (
        `<button type="button" class="rs-remote-search-row" data-fleet-jump="1"` +
        ` data-fleet-is-self="0" data-fleet-url="${jumpUrl}"` +
        ` data-fleet-session="${escapeHtml(hit.session_id)}"` +
        ` data-fleet-agent="${escapeHtml(agentId)}">` +
        `<div style="display:flex;align-items:center;gap:0.35rem;min-width:0;">` +
        `<span class="rs-host-pill rs-mono">${badge}</span>` +
        `<span class="rs-session-title" style="flex:1;min-width:0;">${title}</span>` +
        `</div>` +
        (snip ? `<div class="rs-session-snippet">${snip}</div>` : '') +
        `</button>`
      );
    }).join('');
    remoteList.innerHTML = `<div class="rs-remote-search-divider">Other hosts</div>${rows}`;
    remoteList.hidden = false;
  };

  const isRemoteSearchTabAllowed = (): boolean =>
    Boolean(btn) || state.filter === 'recent' || state.filter === 'all';

  const applyLocalSnippetsFromFleet = (hits: FleetSearchHitJson[]): void => {
    const next: Record<string, string> = {};
    for (const h of hits) {
      if (h.is_self && h.session_id && h.snippet) {
        next[h.session_id] = h.snippet;
      }
    }
    state.searchSnippets = next;
    appHooks.renderSessions();
  };

  const fallbackLocalSearch = (q: string, mySeq: number): void => {
    void apiGet<unknown>(`/api/search?q=${encodeURIComponent(q)}`)
      .then((hits) => {
        if (mySeq !== searchSeq || inp.value.trim() !== q) return;
        state.searchSnippets = parseLocalSnippets(hits);
        appHooks.renderSessions();
      })
      .catch(() => {
        if (mySeq !== searchSeq || inp.value.trim() !== q) return;
        state.searchSnippets = {};
        appHooks.renderSessions();
      });
  };

  const runSearch = (): void => {
    const q = inp.value.trim();
    if (!allHosts || !isRemoteSearchTabAllowed() || q.length < 2) {
      cancelAndClearRemote();
      return;
    }
    if (q === lastQuery && lastHits.length > 0) {
      searchSeq += 1;
      applyLocalSnippetsFromFleet(lastHits);
      renderHits(lastHits, lastHostCount);
      return;
    }
    const mySeq = ++searchSeq;
    void apiGet<FleetSearchJson>(`/api/fleet/search?q=${encodeURIComponent(q)}&limit=12`)
      .then((res) => {
        if (
          mySeq !== searchSeq ||
          inp.value.trim() !== q ||
          !allHosts ||
          !isRemoteSearchTabAllowed()
        ) {
          return;
        }
        lastQuery = q;
        lastHits = Array.isArray(res?.hits) ? res.hits : [];
        lastHostCount = res?.searched_hosts ?? 1;
        applyLocalSnippetsFromFleet(lastHits);
        renderHits(lastHits, lastHostCount);
      })
      .catch(() => {
        if (mySeq !== searchSeq || inp.value.trim() !== q) return;
        clearRemote();
        fallbackLocalSearch(q, mySeq);
      });
  };

  const scheduleMicrotaskSync = (): void => {
    if (microtaskQueued) return;
    microtaskQueued = true;
    queueMicrotask(() => {
      microtaskQueued = false;
      clearTimeout(timer);
      timer = undefined;
      runSearch();
    });
  };

  activeCrossHost = { scheduleMicrotaskSync, cancelAndClearRemote };

  btn?.addEventListener('click', () => {
    allHosts = !allHosts;
    btn.classList.toggle('active', allHosts);
    btn.setAttribute('aria-pressed', allHosts ? 'true' : 'false');
    clearTimeout(timer);
    timer = undefined;
    if (allHosts) {
      cancelLocalSearch();
      runSearch();
    } else {
      syncSidebarSearchOnFilterChange();
    }
  });

  inp.addEventListener('input', () => {
    clearTimeout(timer);
    timer = undefined;
    searchSeq += 1;
    const nextTrimmed = inp.value.trim();
    if (nextTrimmed !== lastInputTrimmed) {
      state.searchSnippets = {};
      lastInputTrimmed = nextTrimmed;
    }
    if (!allHosts || !isRemoteSearchTabAllowed() || nextTrimmed.length < 2) {
      lastQuery = '';
      lastHits = [];
      clearRemote();
      return;
    }
    timer = setTimeout(runSearch, 220);
  });

  document.addEventListener('click', (ev: MouseEvent) => {
    const raw = ev.target;
    if (
      !raw || typeof raw !== 'object' || !('closest' in raw) || typeof raw.closest !== 'function'
    ) {
      return;
    }
    const hit = raw.closest('[data-filter]') ||
      raw.closest('#rs-filter-host-chips') ||
      raw.closest('#rs-filter-agent-chips') ||
      raw.closest('#rs-filter-reset-btn');
    if (!hit) return;
    scheduleMicrotaskSync();
  }, { capture: true });
}
