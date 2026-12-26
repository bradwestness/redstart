/** Multi-host scope toggles for Notifications, Scheduled Tasks, Sidebar Search, and host jumps. */
import { setAttentionPopoverOpen } from '@rs/attention';
import { $, getBasePrefix, getShellEl } from '@rs/dom';
import { hasRemoteOnlyAttention, refreshFleetAttentionBadge } from '@rs/fleet_attention_badge';
import { initSidebarCrossHostSearch } from '@rs/sidebar_search';
import { appHooks, state } from '@rs/state';

interface HtmxLike {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: string; swap: string },
  ) => void;
}

function getHtmx(): HtmxLike | null {
  const candidate = (globalThis as { htmx?: unknown }).htmx;
  if (
    candidate &&
    typeof candidate === 'object' &&
    'ajax' in candidate &&
    typeof (candidate as { ajax?: unknown }).ajax === 'function'
  ) {
    return candidate as HtmxLike;
  }
  return null;
}

/** Validates that a peer redirect URL uses HTTPS or loopback HTTP only. */
export function isSafeHostJumpUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (!trimmed) return false;
  try {
    const u = new URL(trimmed);
    if (u.protocol === 'https:') return true;
    if (u.protocol === 'http:') {
      const host = u.hostname.toLowerCase();
      return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]';
    }
    return false;
  } catch {
    return false;
  }
}

export function buildRemoteJumpUrl(webUrl: string, sessionId: string, agentId?: string): string {
  const noHash = webUrl.trim().split('#')[0] || '';
  const base = noHash.endsWith('/ui/') ? noHash.slice(0, -1) : noHash;
  if (!base) return '';
  const encoded = encodeURIComponent(sessionId);
  const agentSuffix = agentId?.trim() ? `&agent=${encodeURIComponent(agentId.trim())}` : '';
  if (base.includes('?')) return `${base}&session=${encoded}${agentSuffix}`;
  const schemeIdx = base.indexOf('://');
  if (schemeIdx >= 0 && !base.slice(schemeIdx + 3).includes('/')) {
    return `${base}/?session=${encoded}${agentSuffix}`;
  }
  return `${base}?session=${encoded}${agentSuffix}`;
}

export interface ScopedHtmxXhr {
  abort?: () => void;
}

export interface ScopedHtmxEventDetail {
  target?: { id?: string } | null;
  xhr?: ScopedHtmxXhr | null;
  requestConfig?: { verb?: string } | null;
  shouldSwap?: boolean;
}

/**
 * Guards GET refreshes targeting a multi-host container so switching scopes, closing the
 * container, or submitting a mutation POST aborts/invalidates any in-flight GET without
 * cancelling user-submitted POST mutations.
 */
export function createScopedGetRequestGuard(targetId: string): {
  onBeforeRequest: (detail: ScopedHtmxEventDetail) => void;
  onBeforeSwap: (detail: ScopedHtmxEventDetail, isScopeActive: boolean) => void;
  onAfterRequest: (detail: ScopedHtmxEventDetail) => void;
  cancelGet: () => void;
} {
  let gen = 0;
  let activeGetXhr: ScopedHtmxXhr | null = null;
  const getXhrGen = new WeakMap<ScopedHtmxXhr, number>();

  const cancelGet = (): void => {
    gen += 1;
    const prev = activeGetXhr;
    activeGetXhr = null;
    try {
      prev?.abort?.();
    } catch {
      // Ignore abort errors from already-settled XHRs.
    }
  };

  return {
    onBeforeRequest(detail: ScopedHtmxEventDetail): void {
      if (detail.target?.id !== targetId) return;
      const verb = (detail.requestConfig?.verb || 'get').toLowerCase();
      const xhr = detail.xhr ?? null;
      if (verb !== 'get') {
        cancelGet();
        return;
      }
      if (activeGetXhr && activeGetXhr !== xhr) {
        try {
          activeGetXhr.abort?.();
        } catch {
          // Ignore abort errors from already-settled XHRs.
        }
      }
      gen += 1;
      activeGetXhr = xhr;
      if (xhr) getXhrGen.set(xhr, gen);
    },
    onBeforeSwap(detail: ScopedHtmxEventDetail, isScopeActive: boolean): void {
      if (detail.target?.id !== targetId) return;
      const xhr = detail.xhr ?? null;
      const tagged = xhr ? getXhrGen.get(xhr) : undefined;
      if (tagged !== undefined && (!isScopeActive || tagged !== gen)) {
        detail.shouldSwap = false;
      }
    },
    onAfterRequest(detail: ScopedHtmxEventDetail): void {
      if (detail.xhr && detail.xhr === activeGetXhr) {
        activeGetXhr = null;
      }
    },
    cancelGet,
  };
}

function closestEl<T extends Element>(target: EventTarget | null, selector: string): T | null {
  const candidate = target as Partial<Element> | null;
  return typeof candidate?.closest === 'function' ? candidate.closest<T>(selector) : null;
}

function bindScopedGuardEvents(
  host: EventTarget | null | undefined,
  guard: ReturnType<typeof createScopedGetRequestGuard>,
  isScopeActive: () => boolean,
): void {
  if (!host) return;
  host.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<ScopedHtmxEventDetail>).detail;
    if (detail) guard.onBeforeRequest(detail);
  });
  host.addEventListener('htmx:beforeSwap', (ev: Event) => {
    const detail = (ev as CustomEvent<ScopedHtmxEventDetail>).detail;
    if (detail) guard.onBeforeSwap(detail, isScopeActive());
  });
  host.addEventListener('htmx:afterRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<ScopedHtmxEventDetail>).detail;
    if (detail) guard.onAfterRequest(detail);
  });
}

function initAttentionScopeToggle(): void {
  const bar = $('rs-attention-scope-bar');
  const localBody = $('rs-attention-popover-body');
  const allBody = $('rs-attention-all-hosts-body');
  if (!bar || !localBody || !allBody) return;

  const pop = $('rs-attention-popover');
  const allTabBtn = bar.querySelector<HTMLButtonElement>('[data-attention-scope="all"]') ?? allBody;
  const guard = createScopedGetRequestGuard('rs-attention-all-hosts-body');

  let scope: 'local' | 'all' = 'local';
  const isAllVisible = (): boolean => scope === 'all' && !allBody.hidden && (!pop || !pop.hidden);
  const loadAll = (): void => {
    getHtmx()?.ajax('GET', `${getBasePrefix()}/partials/fleet/inbox`, {
      source: allTabBtn,
      target: '#rs-attention-all-hosts-body',
      swap: 'innerHTML',
    });
  };
  const setScope = (next: 'local' | 'all'): void => {
    scope = next;
    bar.querySelectorAll<HTMLButtonElement>('[data-attention-scope]').forEach((b) => {
      const active = b.dataset.attentionScope === next;
      b.classList.toggle('active', active);
      b.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    localBody.hidden = next !== 'local';
    allBody.hidden = next !== 'all';
    if (next === 'all') loadAll();
    else guard.cancelGet();
  };
  bar.addEventListener('click', (ev: MouseEvent) => {
    const btn = closestEl<HTMLButtonElement>(ev.target, '[data-attention-scope]');
    if (!btn) return;
    ev.stopPropagation();
    setScope(btn.dataset.attentionScope === 'all' ? 'all' : 'local');
  });
  const eventHost = pop ?? document.body;
  bindScopedGuardEvents(eventHost, guard, isAllVisible);
  eventHost?.addEventListener('htmx:afterRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<ScopedHtmxEventDetail>).detail;
    if (detail?.target?.id !== 'rs-attention-all-hosts-body') return;
    const verb = (detail.requestConfig?.verb || 'get').toLowerCase();
    if (verb !== 'get') {
      void refreshFleetAttentionBadge(true);
      appHooks.refreshAttentionInbox(true);
    }
  });
  document.body?.addEventListener('rs:attention-open', () => {
    if (scope === 'local' && hasRemoteOnlyAttention()) {
      setScope('all');
    } else if (scope === 'all') {
      loadAll();
    }
    void refreshFleetAttentionBadge(true);
  });
  document.body?.addEventListener('rs:attention-close', () => {
    guard.cancelGet();
  });
  void refreshFleetAttentionBadge(true);
}

function initSchedulesScopeToggle(): void {
  const bar = $('rs-sched-scope-bar');
  const localList = $('rs-schedules-list');
  const allList = $('rs-schedules-all-hosts');
  if (!bar || !localList || !allList) return;

  const dlg = $<HTMLDialogElement>('rs-schedules-dialog');
  const allTabBtn = bar.querySelector<HTMLButtonElement>('[data-sched-scope="all"]') ?? allList;
  const guard = createScopedGetRequestGuard('rs-schedules-all-hosts');

  let scope: 'local' | 'all' = 'local';
  const isAllVisible = (): boolean => scope === 'all' && !allList.hidden && (!dlg || dlg.open);
  const setScope = (next: 'local' | 'all'): void => {
    scope = next;
    bar.querySelectorAll<HTMLButtonElement>('[data-sched-scope]').forEach((b) => {
      const active = b.dataset.schedScope === next;
      b.classList.toggle('active', active);
      b.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    localList.hidden = next !== 'local';
    allList.hidden = next !== 'all';
    if (next === 'all') {
      getHtmx()?.ajax('GET', `${getBasePrefix()}/partials/fleet/schedules`, {
        source: allTabBtn,
        target: '#rs-schedules-all-hosts',
        swap: 'innerHTML',
      });
    } else {
      guard.cancelGet();
    }
  };
  bar.addEventListener('click', (ev: MouseEvent) => {
    const btn = closestEl<HTMLButtonElement>(ev.target, '[data-sched-scope]');
    if (!btn) return;
    setScope(btn.dataset.schedScope === 'all' ? 'all' : 'local');
  });
  bindScopedGuardEvents(dlg ?? document.body, guard, isAllVisible);
  dlg?.addEventListener('close', () => {
    guard.cancelGet();
  });
  document.body?.addEventListener('rs:schedules-reset-scope', () => setScope('local'));
}

function bindGlobalHostJumpDelegation(): void {
  document.addEventListener('click', (ev: MouseEvent) => {
    const target = typeof Element !== 'undefined' && ev.target instanceof Element
      ? ev.target
      : null;
    const jumpBtn = target?.closest<HTMLButtonElement>('[data-fleet-jump="1"]');
    if (!jumpBtn) return;
    ev.preventDefault();
    const isSelf = jumpBtn.dataset.fleetIsSelf === '1';
    const sid = (jumpBtn.dataset.fleetSession || '').trim();
    const agentId = (jumpBtn.dataset.fleetAgent || '').trim();
    const url = (jumpBtn.dataset.fleetUrl || '').trim();
    setAttentionPopoverOpen(false);
    $<HTMLDialogElement>('rs-hosts-dialog')?.close();
    getShellEl()?.classList.remove('show-mobile-sidebar');
    if (isSelf && sid) {
      const existing = state.sessions.find((s) => s.sessionId === sid) ?? { sessionId: sid };
      if (agentId) void appHooks.jumpToAgentSession(agentId, existing);
      else void appHooks.selectSession(existing);
    } else if (isSafeHostJumpUrl(url)) {
      if (ev.metaKey || ev.ctrlKey) {
        globalThis.open(url, '_blank', 'noopener');
      } else {
        globalThis.location.assign(url);
      }
    }
  });
}

/** Wires multi-host scope toggles for Notifications, Scheduled Tasks, Search, and cross-host jumps. */
export function initMultiHostScopes(): void {
  initAttentionScopeToggle();
  initSchedulesScopeToggle();
  initSidebarCrossHostSearch(buildRemoteJumpUrl);
  bindGlobalHostJumpDelegation();
}
