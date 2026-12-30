/** Bounded automatic WebSocket reconnect backoff, tab-scoped session storage, and WS chrome helpers. */
import { $, isRecord } from '@rs/dom';
import type { AgentDescriptor, SavedClientState, SessionRecord } from '@rs/types';

export const WS_RECONNECT_DELAYS_MS: readonly number[] = [500, 1_000, 2_000, 4_000, 8_000];
export const WS_RECONNECT_BANNER_GRACE_MS = 6_000;

let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let bannerGraceTimer: ReturnType<typeof setTimeout> | null = null;
let reconnectAttempt = 0;
let bannerShown = false;
let deferredWhileHidden = false;
let reconnectEpoch = 0;

function tabStorageGet(key: string): string | null {
  try {
    return sessionStorage.getItem(key) || null;
  } catch {
    return null;
  }
}

function tabStorageSet(key: string, value: string): void {
  try {
    sessionStorage.setItem(key, value);
  } catch {
    /* sessionStorage unavailable */
  }
}

/** Reads the agent ID pinned to the current browser tab via `sessionStorage`. */
export function getTabAgent(): string | null {
  return tabStorageGet('rs_tab_agent');
}

/** Pins `agentId` to the current browser tab so reloads do not follow another device's agent switch. */
export function setTabAgent(agentId: string | null): void {
  if (agentId) tabStorageSet('rs_tab_agent', agentId);
}

/** Reads the last active session ID for `agentId` in the current browser tab. */
export function getTabSessionForAgent(agentId: string | null): string | null {
  return tabStorageGet(`rs_tab_session:${agentId || 'default'}`);
}

/** Persists `sessionId` for `agentId` in the current browser tab's `sessionStorage`. */
export function setTabSessionForAgent(agentId: string | null, sessionId: string | null): void {
  if (sessionId) tabStorageSet(`rs_tab_session:${agentId || 'default'}`, sessionId);
}

/** Returns the backoff delay in milliseconds for zero-based `attempt`. */
export function wsReconnectDelayMs(attempt: number): number {
  const idx = Math.max(0, Math.min(Math.floor(attempt), WS_RECONNECT_DELAYS_MS.length - 1));
  return WS_RECONNECT_DELAYS_MS[idx] ?? 8_000;
}

function isDocumentHidden(): boolean {
  return typeof document !== 'undefined' && document.visibilityState === 'hidden';
}

function clearReconnectTimer(): void {
  if (reconnectTimer !== null) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
}

function clearBannerGraceTimer(): void {
  if (bannerGraceTimer !== null) {
    clearTimeout(bannerGraceTimer);
    bannerGraceTimer = null;
  }
}

/** Cancels pending reconnect and banner timers; resets backoff when `resetAttempts` is true. */
export function cancelWsAutoReconnect(resetAttempts = false): void {
  reconnectEpoch += 1;
  clearReconnectTimer();
  clearBannerGraceTimer();
  deferredWhileHidden = false;
  if (resetAttempts) {
    reconnectAttempt = 0;
    bannerShown = false;
  }
}

/**
 * Schedules a single automatic reconnect attempt with bounded exponential backoff and starts
 * the grace timer before surfacing the disconnect banner.
 *
 * When the tab is backgrounded (`visibilityState === 'hidden'`), backoff timers are deferred
 * until the tab becomes visible again so background tabs do not spin reconnect loops.
 */
export function scheduleWsAutoReconnect(
  onTriggerReconnect: () => void,
  onShowBanner: () => void,
): { scheduled: boolean; deferred: boolean; delayMs: number | null } {
  if (isDocumentHidden()) {
    clearReconnectTimer();
    clearBannerGraceTimer();
    deferredWhileHidden = true;
    return { scheduled: false, deferred: true, delayMs: null };
  }
  deferredWhileHidden = false;
  const myEpoch = reconnectEpoch;
  if (bannerShown) {
    onShowBanner();
  } else if (bannerGraceTimer === null) {
    bannerGraceTimer = setTimeout(() => {
      bannerGraceTimer = null;
      if (myEpoch !== reconnectEpoch || isDocumentHidden()) return;
      bannerShown = true;
      onShowBanner();
    }, WS_RECONNECT_BANNER_GRACE_MS);
  }
  if (reconnectTimer !== null) {
    return { scheduled: false, deferred: false, delayMs: null };
  }
  const delayMs = wsReconnectDelayMs(reconnectAttempt);
  reconnectAttempt = Math.min(reconnectAttempt + 1, WS_RECONNECT_DELAYS_MS.length - 1);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    if (myEpoch !== reconnectEpoch) return;
    if (isDocumentHidden()) {
      deferredWhileHidden = true;
      return;
    }
    onTriggerReconnect();
  }, delayMs);
  return { scheduled: true, deferred: false, delayMs };
}

/**
 * Arms the disconnect-banner grace timer (if not already shown/armed) and triggers an
 * immediate reconnect attempt with reset backoff (used on tab focus, network online, and
 * manual Reconnect clicks).
 */
export function triggerImmediateWsReconnect(
  onTriggerReconnect: () => void,
  onShowBanner?: () => void,
): void {
  clearReconnectTimer();
  deferredWhileHidden = false;
  reconnectAttempt = 0;
  const myEpoch = reconnectEpoch;
  if (onShowBanner && !bannerShown && bannerGraceTimer === null && !isDocumentHidden()) {
    bannerGraceTimer = setTimeout(() => {
      bannerGraceTimer = null;
      if (myEpoch !== reconnectEpoch || isDocumentHidden()) return;
      bannerShown = true;
      onShowBanner();
    }, WS_RECONNECT_BANNER_GRACE_MS);
  }
  onTriggerReconnect();
}

export function setWsText(id: string, text: string): void {
  const el = $(id);
  if (el) el.textContent = text;
}

export function setWsHidden(id: string, hidden: boolean): void {
  const el = $(id);
  if (el) el.hidden = hidden;
}

export function replaceLoadingTitle(text: string): void {
  const el = $('rs-session-title');
  if (el?.textContent === 'Loading…') el.textContent = text;
}

export function closeWsQuietly(ws: WebSocket | null): void {
  try {
    ws?.close();
  } catch { /* ignore */ }
}

export function stripDeepLinkUrlParams(): void {
  try {
    const url = new URL(globalThis.location.href);
    if (!url.searchParams.has('session') && !url.searchParams.has('agent')) return;
    url.searchParams.delete('session');
    url.searchParams.delete('agent');
    globalThis.history.replaceState({}, '', url.pathname + url.search + url.hash);
  } catch { /* ignore */ }
}

export function formatAgentInfoLabel(init: unknown): string {
  const info = isRecord(init) && isRecord(init.agentInfo) ? init.agentInfo : null;
  const name = info && typeof info.name === 'string' ? info.name : '';
  const version = info && typeof info.version === 'string' ? info.version : '';
  return `${name || 'ACP'} ${version}`.trim();
}

export function setConnStatus(text: string, isHealthy = false): void {
  setWsText('rs-conn-status', text);
  $('rs-conn-status')?.classList.toggle('is-healthy', isHealthy);
  $('rs-topbar-cwd-sep')?.classList.toggle('is-healthy', isHealthy);
  const hostAgentEl = $('rs-topbar-host-agent');
  if (hostAgentEl) hostAgentEl.title = isHealthy ? text : '';
}

export function showDisconnectBannerIfUnconnected(
  blocked: boolean,
  isOpen: boolean,
  msg = 'Connection lost — reconnecting…',
): void {
  if (blocked || isOpen) return;
  setWsText('rs-continue-msg', msg);
  setWsText('rs-continue-btn', 'Reconnect');
  setWsHidden('rs-continue-banner', false);
}

export function markVisibleDisconnectBannerReconnecting(): void {
  const banner = $('rs-continue-banner');
  if (banner && !banner.hidden) setWsText('rs-continue-msg', 'Reconnecting…');
}

/**
 * Resolves the initial agent & optional deep-linked session on Web UI boot:
 * deep-link query params > per-tab `sessionStorage` agent > server `/api/state` > server default.
 */
export function resolveInitialBootTarget(
  agents: readonly AgentDescriptor[],
  defaultAgent: string | null,
  saved: SavedClientState | null,
  deepLinkAgent: string | null,
  deepLinkSession: string | null,
): { initialAgent: string | null; initialTarget: SessionRecord | null } {
  const hasAgent = (id: string | null): id is string =>
    Boolean(id && agents.some((a) => a.id === id));
  const hasDeepLinkAgent = hasAgent(deepLinkAgent);
  const tabAgent = getTabAgent();
  const initialAgent = hasDeepLinkAgent
    ? deepLinkAgent
    : hasAgent(tabAgent)
    ? tabAgent
    : hasAgent(saved?.active_agent_id ?? null)
    ? saved!.active_agent_id
    : defaultAgent;
  const initialTarget: SessionRecord | null = deepLinkSession &&
      (!deepLinkAgent || hasDeepLinkAgent)
    ? { sessionId: deepLinkSession }
    : null;
  return { initialAgent, initialTarget };
}

/**
 * Resolves the session ID expected to open during `connectAgent` for instant cached preview
 * hydration before the WebSocket handshake completes.
 */
export function resolveExpectedSessionId(
  agentId: string | null,
  targetSession: SessionRecord | null,
  deepLinkAgent: string | null,
  deepLinkSession: string | null,
  savedState: SavedClientState,
  meta: Record<string, { archived?: boolean }>,
): { tabSid: string | null; expectedSid: string | null } {
  const deepLinkSid = (!deepLinkAgent || deepLinkAgent === agentId) ? (deepLinkSession || '') : '';
  const tabSid = getTabSessionForAgent(agentId);
  const rawExpectedSid = targetSession?.sessionId ||
    deepLinkSid ||
    tabSid ||
    (agentId && savedState.last_sessions_by_agent[agentId]) ||
    (savedState.active_agent_id === agentId ? savedState.active_session_id : null) ||
    null;
  const expectedSid = (targetSession?.sessionId || deepLinkSid)
    ? rawExpectedSid
    : (rawExpectedSid && !meta[rawExpectedSid]?.archived ? rawExpectedSid : null);
  return { tabSid, expectedSid };
}

export function renderBootAgentChips(
  agents: readonly AgentDescriptor[],
  initialAgent: string | null,
  onSelectAgent: (agentId: string) => boolean,
): void {
  const wrap = $('rs-agent-chips');
  if (!wrap) return;
  wrap.innerHTML = '';
  for (const a of agents) {
    const b = document.createElement('button');
    b.type = 'button';
    b.dataset.agentId = a.id;
    b.className = 'rs-chip' + (a.id === initialAgent ? ' active' : '');
    b.textContent = a.label ?? a.name ?? a.id;
    b.onclick = () => {
      if (!onSelectAgent(a.id)) return;
      wrap.querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
      b.classList.add('active');
    };
    wrap.appendChild(b);
  }
}

export function getWsReconnectDebugState(): {
  attempt: number;
  hasReconnectTimer: boolean;
  hasBannerGraceTimer: boolean;
  bannerShown: boolean;
  deferredWhileHidden: boolean;
} {
  return {
    attempt: reconnectAttempt,
    hasReconnectTimer: reconnectTimer !== null,
    hasBannerGraceTimer: bannerGraceTimer !== null,
    bannerShown,
    deferredWhileHidden,
  };
}

export function resetWsReconnectForTest(): void {
  cancelWsAutoReconnect(true);
}
