/** Host telemetry inspector panel polling, time-window selection, and HTMX race guards. */
import { $, getBasePrefix, getShellEl } from '@rs/dom';
import { dispatchPanelAction, getPanelStoreState } from '@rs/panel_store';
import { appHooks, state } from '@rs/state';

export type HostWindow = '3m' | '15m' | '1h' | '24h';

interface HtmxApi {
  trigger: (elt: EventTarget, eventName: string) => void;
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: Element | string; swap: string },
  ) => Promise<unknown> | void;
}

const globalWithHtmx = globalThis as typeof globalThis & { htmx?: HtmxApi };

export interface HostTrackedXhr extends XMLHttpRequest {
  _rsHostSeq?: number;
}

export interface HtmxPanelElement extends HTMLElement {
  'htmx-internal-data'?: { xhr?: XMLHttpRequest | null };
}

export interface HtmxEventDetail {
  target?: (EventTarget & { id?: string }) | null;
  xhr?: HostTrackedXhr | null;
  shouldSwap?: boolean;
}

export interface HtmxCustomEvent extends Event {
  detail?: HtmxEventDetail;
}

let hostPollTimer: ReturnType<typeof setInterval> | null = null;
let hostPollIntervalActiveMs = 0;
let hostPollFallbackTimer: ReturnType<typeof setTimeout> | null = null;
const boundVisibilityDocs = new WeakSet<Document>();

const isHostWindow = (v: string | null | undefined): v is HostWindow =>
  v === '3m' || v === '15m' || v === '1h' || v === '24h';

function clearHostFallbackTimer(): void {
  if (hostPollFallbackTimer !== null) {
    clearTimeout(hostPollFallbackTimer);
    hostPollFallbackTimer = null;
  }
}

function getHostDetail(ev: Event): HtmxEventDetail | null {
  const detail = (ev as HtmxCustomEvent).detail;
  return detail?.target?.id === 'rs-inspector-panel-host' ? detail : null;
}

export function currentHostWindow(): HostWindow {
  if (isHostWindow(state.hostWindow)) return state.hostWindow;
  let win: HostWindow = '3m';
  try {
    const saved = globalThis.localStorage?.getItem('rs_host_window');
    if (isHostWindow(saved)) win = saved;
  } catch { /* localStorage unavailable */ }
  state.hostWindow = win;
  return win;
}

export function hostPollIntervalMs(win: HostWindow | string): number {
  if (win === '15m') return 10_000;
  if (win === '1h') return 15_000;
  if (win === '24h') return 30_000;
  return 3_000;
}

export function currentHostTheme(): 'light' | 'dark' {
  if (typeof document === 'undefined') return 'dark';
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

export function expectedHostSig(): string {
  return `host:${state.cwd}:${currentHostTheme()}:${currentHostWindow()}`;
}

export function isHostPanelVisible(): boolean {
  if (typeof document === 'undefined' || document.hidden || state.inspectorTab !== 'host') {
    return false;
  }
  const shell = getShellEl();
  if (!shell) return false;
  const isNarrow = typeof globalThis.innerWidth === 'number' && globalThis.innerWidth <= 1024;
  return isNarrow
    ? shell.classList.contains('show-mobile-inspector')
    : !shell.classList.contains('hide-inspector');
}

export function abortActiveHostXhr(panel: HtmxPanelElement | null | undefined): void {
  if (!panel) return;
  globalWithHtmx.htmx?.trigger(panel, 'htmx:abort');
  const xhr = panel['htmx-internal-data']?.xhr;
  if (xhr && xhr.readyState !== 4) {
    try {
      xhr.abort();
    } catch { /* ignore abort error */ }
  }
}

export function abortInFlightHostPoll(): void {
  const hostPanel = $<HtmxPanelElement>('rs-inspector-panel-host');
  const hadInFlight = getPanelStoreState().host.inFlight;
  dispatchPanelAction({ type: 'host_request_aborted' });
  clearHostFallbackTimer();
  state.inspectorPanelSigs.host = '';
  if (hadInFlight || hostPanel) abortActiveHostXhr(hostPanel);
}

export function syncHostLivePolling(skipImmediateRefresh = false): void {
  appHooks.syncChangesLivePolling();
  if (isHostPanelVisible()) {
    const wasStopped = hostPollTimer === null;
    const desiredMs = hostPollIntervalMs(currentHostWindow());
    if (hostPollTimer === null || hostPollIntervalActiveMs !== desiredMs) {
      if (hostPollTimer !== null) clearInterval(hostPollTimer);
      hostPollIntervalActiveMs = desiredMs;
      hostPollTimer = setInterval(() => {
        if (!isHostPanelVisible()) {
          syncHostLivePolling();
          return;
        }
        if (!getPanelStoreState().host.inFlight) appHooks.loadHtmxPanel('host');
      }, desiredMs);
    }
    if (!skipImmediateRefresh && wasStopped) appHooks.loadHtmxPanel('host', true);
  } else {
    if (hostPollTimer !== null) {
      clearInterval(hostPollTimer);
      hostPollTimer = null;
      hostPollIntervalActiveMs = 0;
    }
    abortInFlightHostPoll();
  }
}

export function refreshHostPanelForTheme(): void {
  state.inspectorPanelSigs.host = '';
  if (isHostPanelVisible()) appHooks.loadHtmxPanel('host', true);
}

export function selectHostWindow(nextWin: string | null | undefined): void {
  if (!isHostWindow(nextWin)) return;
  state.hostWindow = nextWin;
  try {
    globalThis.localStorage?.setItem('rs_host_window', nextWin);
  } catch { /* localStorage unavailable */ }
  syncHostLivePolling(true);
  appHooks.loadHtmxPanel('host', true);
}

export function bindHostPanelEvents(body: HTMLElement): void {
  const finishIfCurrent = (ev: Event, nextSig?: string): void => {
    const detail = getHostDetail(ev);
    const curSeq = getPanelStoreState().host.requestSeq;
    if (!detail || (detail.xhr && detail.xhr._rsHostSeq !== curSeq)) return;
    dispatchPanelAction({ type: 'host_request_finished', seq: curSeq });
    clearHostFallbackTimer();
    if (nextSig !== undefined) state.inspectorPanelSigs.host = nextSig;
  };
  body.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = getHostDetail(ev);
    if (detail?.xhr) detail.xhr._rsHostSeq = getPanelStoreState().host.requestSeq;
  });
  body.addEventListener('htmx:beforeSwap', (ev: Event) => {
    const detail = getHostDetail(ev);
    if (detail?.xhr && detail.xhr._rsHostSeq !== getPanelStoreState().host.requestSeq) {
      detail.shouldSwap = false;
    }
  });
  body.addEventListener('htmx:afterSwap', (ev: Event) => finishIfCurrent(ev, expectedHostSig()));
  const clearHostError = (ev: Event): void => finishIfCurrent(ev, '');
  for (const evt of ['htmx:sendError', 'htmx:responseError', 'htmx:timeout', 'htmx:sendAbort']) {
    body.addEventListener(evt, clearHostError);
  }
  body.addEventListener('htmx:afterRequest', (ev: Event) => finishIfCurrent(ev));
}

export function requestHostPanel(panel: HtmxPanelElement | null | undefined, force = false): void {
  const htmx = globalWithHtmx.htmx;
  if (!panel || !htmx || (!force && getPanelStoreState().host.inFlight)) return;
  panel.setAttribute('hx-sync', 'this:replace');
  const reqSeq = dispatchPanelAction({ type: 'host_request_started' }).host.requestSeq;
  abortActiveHostXhr(panel);
  const url = `${getBasePrefix()}/partials/host?cwd=${encodeURIComponent(state.cwd)}&theme=${
    encodeURIComponent(currentHostTheme())
  }&window=${encodeURIComponent(currentHostWindow())}`;
  clearHostFallbackTimer();
  hostPollFallbackTimer = setTimeout(() => {
    hostPollFallbackTimer = null;
    if (reqSeq === getPanelStoreState().host.requestSeq) {
      dispatchPanelAction({ type: 'host_request_aborted' });
      state.inspectorPanelSigs.host = '';
      abortActiveHostXhr(panel);
    }
  }, 10_000);
  const req = htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') {
    req.catch(() => {
      if (reqSeq === getPanelStoreState().host.requestSeq) state.inspectorPanelSigs.host = '';
    }).finally(() => {
      if (reqSeq === getPanelStoreState().host.requestSeq) {
        dispatchPanelAction({ type: 'host_request_finished', seq: reqSeq });
        clearHostFallbackTimer();
      }
    });
  }
}

export function bindHostVisibilityListener(): void {
  if (typeof document === 'undefined' || boundVisibilityDocs.has(document)) return;
  boundVisibilityDocs.add(document);
  document.addEventListener('visibilitychange', () => {
    syncHostLivePolling();
    if (isHostPanelVisible() && !getPanelStoreState().host.inFlight) {
      appHooks.loadHtmxPanel('host', true);
    }
  });
}

export function resetHostStatsForTest(): void {
  if (hostPollTimer !== null) {
    clearInterval(hostPollTimer);
    hostPollTimer = null;
  }
  hostPollIntervalActiveMs = 0;
  clearHostFallbackTimer();
  dispatchPanelAction({ type: 'host_reset' });
}

appHooks.refreshHostPanelForTheme = refreshHostPanelForTheme;
appHooks.syncHostLivePolling = syncHostLivePolling;
