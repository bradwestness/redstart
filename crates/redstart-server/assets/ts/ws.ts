/** WebSocket connection lifecycle, reconnect-on-send, and Web UI bootstrap. */
import { apiGet, rejectPendingRpcs, rpcCall, wsUrlForAgent } from '@rs/api';
import { renderConfigOptions } from '@rs/config_popover';
import { $, getErrorMessage, getShellEl, isRecord } from '@rs/dom';
import { readDeepLinkAgentId, readDeepLinkSessionId } from '@rs/fleet';
import { selectSession, startNewSession } from '@rs/history';
import { renderSlashPopup } from '@rs/mentions';
import { applyAuthCapabilitiesFromInit, renderPrefsAuthSection } from '@rs/phase3';
import * as plan from '@rs/plan';
import { syncServerSelfUpdateUi } from '@rs/server_update';
import { refreshSessions, renderSessions } from '@rs/sessions';
import * as st from '@rs/state';
import { clearLocalAgentTabStatus, getSessionDisplayTitle, syncTabStatus } from '@rs/tab_status';
import { renderTimeline, renderTimelineLoadingShimmer, setLiveActivity } from '@rs/timeline';
import type { AgentDescriptor, SavedClientState, SessionRecord } from '@rs/types';
import { renderUsagePill, resetAgentQuotaState } from '@rs/usage';
import { refreshUnifiedSessions, syncTopbarHostAgent } from '@rs/unified_menu';
import * as hs from '@rs/ws_handshake';
import { handleWsMessage } from '@rs/ws_messages';

void syncServerSelfUpdateUi;

const { appHooks, state } = st;
const optStr = (v: unknown): string | null => (typeof v === 'string' ? v : null);
const setText = (id: string, text: string): void => {
  const el = $(id);
  if (el) el.textContent = text;
};
const replaceLoadingTitle = (text: string): void => {
  const el = $('rs-session-title');
  if (el && el.textContent === 'Loading…') el.textContent = text;
};
const setHidden = (id: string, hidden: boolean): void => {
  const el = $(id);
  if (el) el.hidden = hidden;
};
const closeWsQuietly = (ws: WebSocket | null): void => {
  try {
    ws?.close();
  } catch { /* ignore */ }
};

let pendingConnectTarget: { agent: string | null; session: SessionRecord | null } | null = null;

function stripDeepLinkUrlParams(): void {
  try {
    const url = new URL(globalThis.location.href);
    if (!url.searchParams.has('session') && !url.searchParams.has('agent')) return;
    url.searchParams.delete('session');
    url.searchParams.delete('agent');
    globalThis.history.replaceState({}, '', url.pathname + url.search + url.hash);
  } catch { /* ignore */ }
}

function formatAgentInfoLabel(init: unknown): string {
  const info = isRecord(init) && isRecord(init.agentInfo) ? init.agentInfo : null;
  return `${(info && optStr(info.name)) || 'ACP'} ${(info && optStr(info.version)) || ''}`.trim();
}

function parseSavedState(raw: unknown): SavedClientState | null {
  if (!isRecord(raw)) return null;
  const lastByAgent: Record<string, string> = {};
  if (isRecord(raw.last_sessions_by_agent)) {
    for (const [k, v] of Object.entries(raw.last_sessions_by_agent)) {
      if (typeof v === 'string' && v) lastByAgent[k] = v;
    }
  }
  return {
    active_agent_id: optStr(raw.active_agent_id),
    active_session_id: optStr(raw.active_session_id),
    active_cwd: optStr(raw.active_cwd),
    busy_send_mode: optStr(raw.busy_send_mode),
    last_sessions_by_agent: lastByAgent,
  };
}

function parseAgentCatalog(
  raw: unknown,
): { agents: AgentDescriptor[]; defaultAgent: string | null } {
  if (!isRecord(raw)) return { agents: [], defaultAgent: null };
  const agents: AgentDescriptor[] = Array.isArray(raw.agents)
    ? raw.agents
      .filter((i): i is Record<string, unknown> & { id: string } =>
        isRecord(i) && typeof i.id === 'string' && Boolean(i.id)
      )
      .map((i) => ({
        id: i.id,
        label: optStr(i.label) ?? undefined,
        name: optStr(i.name) ?? undefined,
        binary: optStr(i.binary) ?? undefined,
        available: typeof i.available === 'boolean' ? i.available : undefined,
        remote_host_id: optStr(i.remote_host_id) ?? undefined,
        remote_host_name: optStr(i.remote_host_name) ?? undefined,
        remote_agent_id: optStr(i.remote_agent_id) ?? undefined,
      }))
    : [];
  return { agents, defaultAgent: optStr(raw.default) || null };
}

function setConnStatus(text: string, isHealthy = false): void {
  setText('rs-conn-status', text);
  $('rs-conn-status')?.classList.toggle('is-healthy', isHealthy);
  $('rs-topbar-cwd-sep')?.classList.toggle('is-healthy', isHealthy);
}

async function initializeWsHandshake(
  ws: WebSocket,
  updateTitleOnHardIncompat: boolean,
): Promise<boolean> {
  const init = await rpcCall('initialize', hs.buildWebInitializeParams());
  if (state.ws !== ws) return false;
  if (hs.applyServerHandshakeFromInit(init).hardIncompatible) {
    setConnStatus('Reload required', false);
    if (updateTitleOnHardIncompat) {
      replaceLoadingTitle('Update required');
      renderTimeline();
    }
    closeWsQuietly(ws);
    return false;
  }
  applyAuthCapabilitiesFromInit(init);
  setConnStatus(formatAgentInfoLabel(init), true);
  appHooks.scheduleBackgroundServerUpdateCheck();
  return true;
}

export function handleWsClosed(ws: WebSocket): void {
  if (state.ws !== ws) return;
  state.loadingSessions.clear();
  hs.resetReplayState();
  if (state.activeTurnsTimer !== null) {
    clearTimeout(state.activeTurnsTimer);
    state.activeTurnsTimer = null;
  }
  state.activeTurnsSeq = (state.activeTurnsSeq || 0) + 1;
  state.activeTurnsSynced = false;
  state.activeTurns.clear();
  plan.updateAgentChipActivity();
  rejectPendingRpcs('Disconnected');
  setLiveActivity(null);
  if (hs.isHardIncompatibleServer()) {
    setConnStatus('Reload required', false);
    return setHidden('rs-continue-banner', true);
  }
  setConnStatus('Paused', false);
  setText('rs-continue-msg', 'Redstart is paused or active on another device.');
  setHidden('rs-continue-banner', false);
}

export function connectAgent(
  agentId: string | null,
  targetSession: SessionRecord | null = null,
): Promise<void> {
  if (appHooks.isPttActive()) appHooks.stopPtt({ cancel: true });
  plan.saveCurrentDraft();
  plan.saveSessionCache();
  appHooks.ttsStop();
  state.silentSnapshotPending = false;
  const connectLoadSeq = ++state.loadSeq;
  state.loadingSessions.clear();
  hs.resetReplayState();
  state.reconnectSendPromise = null;
  state.reconnectSendTarget = null;
  rejectPendingRpcs('Connection switched');
  closeWsQuietly(state.ws);
  state.activeAgentId = agentId;
  pendingConnectTarget = { agent: agentId, session: targetSession };
  st.applyAgentAccentTheme(agentId);
  Object.assign(state, {
    sessionId: null,
    sessions: [],
    items: [],
    planSteps: [],
    planVisibleOverride: null,
    isPinnedToBottom: true,
    unseenUpdates: 0,
    configOptions: [],
    authCaps: null,
    slashCommands: [],
    usage: null,
    agentTier: null,
    usagePopoverOpen: false,
    activeTurnsSynced: false,
  });
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  state.resolvedInteractiveIds.clear();
  clearLocalAgentTabStatus();
  plan.renderPlanBar();
  plan.updateJumpLatestBtn();
  plan.restoreDraft(null);
  renderPrefsAuthSection();
  renderSlashPopup();
  resetAgentQuotaState();
  setLiveActivity(null);
  renderConfigOptions();
  renderUsagePill();
  renderSessions();
  const deepLinkAgent = readDeepLinkAgentId();
  const deepLinkMatchesAgent = !deepLinkAgent || deepLinkAgent === agentId;
  const deepLinkSid = deepLinkMatchesAgent ? readDeepLinkSessionId() : '';
  const tabSid = st.getTabSessionForAgent(agentId);
  const rawExpectedSid = targetSession?.sessionId ||
    deepLinkSid ||
    tabSid ||
    (agentId && state.savedState.last_sessions_by_agent[agentId]) ||
    (state.savedState.active_agent_id === agentId ? state.savedState.active_session_id : null) ||
    null;
  const expectedSid = (targetSession?.sessionId || deepLinkSid)
    ? rawExpectedSid
    : (rawExpectedSid && !state.meta[rawExpectedSid]?.archived ? rawExpectedSid : null);
  const expectedCached = expectedSid ? state.sessionCache.get(expectedSid) ?? null : null;
  const tlEl = $('rs-timeline');
  if (expectedCached && tlEl) {
    state.items = expectedCached.items.map((it) => ({ ...it }));
    renderTimeline(true);
  } else if (tlEl) {
    tlEl.innerHTML = renderTimelineLoadingShimmer();
    tlEl.scrollTop = tlEl.scrollHeight;
  }
  getShellEl()?.classList.remove('show-mobile-sidebar');
  setText(
    'rs-session-title',
    (expectedSid ? getSessionDisplayTitle(expectedSid) : '') || 'Loading…',
  );
  syncTabStatus();
  syncTopbarHostAgent();
  setConnStatus('Connecting…', false);
  const ws = new WebSocket(wsUrlForAgent(agentId));
  state.ws = ws;
  ws.onmessage = (ev: MessageEvent) => {
    if (state.ws === ws) handleWsMessage(ev.data);
  };
  ws.onclose = () => handleWsClosed(ws);
  ws.onopen = async () => {
    if (state.ws !== ws) return;
    setHidden('rs-continue-banner', true);
    try {
      if (!await initializeWsHandshake(ws, true)) return;
      if (state.ws !== ws) return;
      const urlAgent = readDeepLinkAgentId();
      const deepLinkSid = (!urlAgent || urlAgent === agentId) ? readDeepLinkSessionId() : '';
      const immediateTarget = targetSession ??
        (deepLinkSid ? { sessionId: deepLinkSid } : null);
      if (state.loadSeq === connectLoadSeq && immediateTarget) {
        pendingConnectTarget = null;
        stripDeepLinkUrlParams();
        await Promise.all([
          plan.syncActiveTurns(),
          refreshSessions(),
          selectSession(immediateTarget, true),
        ]);
        if (state.ws === ws && state.sessionId === immediateTarget.sessionId) {
          const resolvedTitle = getSessionDisplayTitle(state.sessionId);
          if (resolvedTitle) {
            setText('rs-session-title', resolvedTitle);
            syncTabStatus();
          }
        }
        void refreshUnifiedSessions();
      } else {
        const [, catalogOk] = await Promise.all([plan.syncActiveTurns(), refreshSessions()]);
        void refreshUnifiedSessions();
        if (state.ws !== ws) return;
        if (state.loadSeq === connectLoadSeq) {
          pendingConnectTarget = null;
          stripDeepLinkUrlParams();
          const preferred = st.pickPreferredSession(agentId);
          if (preferred) await selectSession(preferred, true);
          else if (!catalogOk) {
            st.showTransientNotice('Could not load sessions — please retry.', 4500);
            replaceLoadingTitle('Sessions unavailable');
            renderTimeline();
          } else if (
            !await startNewSession() && state.ws === ws && state.loadSeq === connectLoadSeq &&
            !state.sessionId
          ) {
            replaceLoadingTitle('New session');
            renderTimeline();
          }
        }
      }
      if (state.ws !== ws) return;
      appHooks.refreshAttentionInbox(true);
    } catch (e) {
      if (state.ws !== ws) return;
      closeWsQuietly(ws);
      if (state.loadSeq === connectLoadSeq) renderTimeline();
      setConnStatus(`Error: ${getErrorMessage(e)}`, false);
    }
  };
  return Promise.resolve();
}

export async function ensureSessionConnectedForSend(): Promise<boolean> {
  if (hs.isHardIncompatibleServer()) return false;
  setHidden('rs-continue-banner', true);
  const pendingSid = state.sessionId;
  while (
    state.ws?.readyState === WebSocket.OPEN && state.isReplaying && state.openSessionPromise
  ) {
    const curOpen = state.openSessionPromise;
    try {
      await curOpen;
    } catch { /* ignore */ }
    if (state.sessionId !== pendingSid) return false;
    if (state.openSessionPromise === curOpen) break;
  }
  if (state.ws?.readyState === WebSocket.OPEN && state.sessionId && !state.isReplaying) {
    st.persistClientState({
      active_agent_id: state.activeAgentId,
      active_session_id: state.sessionId,
      active_cwd: state.cwd,
    });
    return true;
  }
  const targetAgent = state.activeAgentId;
  const pendingSession = pendingConnectTarget?.agent === targetAgent
    ? pendingConnectTarget.session
    : null;
  const targetSessionId = state.sessionId || pendingSession?.sessionId || null;
  const targetCwd = state.cwd || pendingSession?.cwd || null;
  if (
    state.reconnectSendPromise && state.reconnectSendTarget?.agent === targetAgent &&
    state.reconnectSendTarget.sessionId === targetSessionId
  ) return state.reconnectSendPromise;
  const promise = new Promise<boolean>((resolve) => {
    let settled = false;
    const finish = (ok: boolean): void => {
      if (settled) return;
      settled = true;
      if (state.reconnectSendPromise === promise) {
        state.reconnectSendPromise = null;
        state.reconnectSendTarget = null;
      }
      resolve(ok);
    };
    rejectPendingRpcs('Reconnecting');
    state.loadingSessions.clear();
    hs.resetReplayState();
    state.resolvedInteractiveIds.clear();
    closeWsQuietly(state.ws);
    const ws = new WebSocket(wsUrlForAgent(targetAgent));
    state.ws = ws;
    ws.onmessage = (ev: MessageEvent) => {
      if (state.ws === ws) handleWsMessage(ev.data);
    };
    ws.onclose = () => {
      finish(false);
      handleWsClosed(ws);
    };
    ws.onerror = () => finish(false);
    ws.onopen = async () => {
      if (state.ws !== ws) return finish(false);
      setHidden('rs-continue-banner', true);
      try {
        if (!await initializeWsHandshake(ws, false)) {
          if (state.ws === ws) closeWsQuietly(ws);
          return finish(false);
        }
        const catalogOk = await refreshSessions();
        if (state.ws !== ws) return finish(false);
        if (targetSessionId) {
          const stillTargetsSame = state.sessionId === targetSessionId ||
            (!state.sessionId && pendingSession?.sessionId === targetSessionId);
          const match = stillTargetsSame
            ? (state.sessions.find((s) => s.sessionId === targetSessionId) ??
              (pendingSession?.sessionId === targetSessionId ? pendingSession : null) ??
              (!catalogOk ? { sessionId: targetSessionId, cwd: targetCwd } : null))
            : null;
          if (!match) return finish(false);
          pendingConnectTarget = null;
          stripDeepLinkUrlParams();
          await selectSession(match, true);
        } else {
          if (state.sessionId) return finish(false);
          if (!catalogOk) {
            st.showTransientNotice('Could not load sessions — please retry.', 4500);
            return finish(false);
          }
          const preferred = st.pickPreferredSession(targetAgent);
          if (preferred) await selectSession(preferred, true);
          else await startNewSession(targetCwd);
        }
        finish(
          Boolean(state.sessionId && (!targetSessionId || state.sessionId === targetSessionId)),
        );
      } catch (err) {
        if (state.ws === ws) {
          closeWsQuietly(ws);
          const msg = getErrorMessage(err, 'Reconnect failed');
          setConnStatus(`Error: ${msg}`, false);
          if (!['Connection switched', 'Disconnected', 'Reconnecting'].includes(msg)) {
            st.showTransientNotice(`Reconnect failed: ${msg}`, 4500);
          }
        }
        finish(false);
      }
    };
  });
  state.reconnectSendPromise = promise;
  state.reconnectSendTarget = { agent: targetAgent, sessionId: targetSessionId };
  return promise;
}

export async function boot(): Promise<void> {
  try {
    const [rawCat, rawSaved] = await Promise.all([
      apiGet('/agents'),
      apiGet('/api/state').catch(() => null),
    ]);
    const saved = parseSavedState(rawSaved);
    if (saved) {
      state.savedState = saved;
      if (saved.active_cwd) state.cwd = saved.active_cwd;
      if (saved.busy_send_mode) {
        appHooks.applyBusySendModeFromServer(saved.busy_send_mode, { fromBoot: true });
      }
    }
    appHooks.updateTopbarCwd();
    const { agents, defaultAgent } = parseAgentCatalog(rawCat);
    state.agents = agents;
    const deepLinkAgent = readDeepLinkAgentId();
    const deepLinkSession = readDeepLinkSessionId();
    const hasDeepLinkAgent = Boolean(
      deepLinkAgent && state.agents.some((a) => a.id === deepLinkAgent),
    );
    const initialAgent = hasDeepLinkAgent
      ? deepLinkAgent
      : (saved?.active_agent_id && state.agents.some((a) => a.id === saved.active_agent_id)
        ? saved.active_agent_id
        : defaultAgent);
    const initialTarget: SessionRecord | null = deepLinkSession &&
        (!deepLinkAgent || hasDeepLinkAgent)
      ? { sessionId: deepLinkSession }
      : null;
    syncTopbarHostAgent();
    const wrap = $('rs-agent-chips');
    if (wrap) {
      wrap.innerHTML = '';
      for (const a of state.agents) {
        const b = document.createElement('button');
        b.type = 'button';
        b.dataset.agentId = a.id;
        b.className = 'rs-chip' + (a.id === initialAgent ? ' active' : '');
        b.textContent = a.label ?? a.name ?? a.id;
        b.onclick = () => {
          if (hs.isHardIncompatibleServer()) return;
          stripDeepLinkUrlParams();
          wrap.querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
          b.classList.add('active');
          st.persistClientState({ active_agent_id: a.id });
          void connectAgent(a.id);
        };
        wrap.appendChild(b);
      }
    }
    plan.updateAgentChipActivity();
    void connectAgent(initialAgent, initialTarget);
  } catch {
    void connectAgent(null);
  }
  void appHooks.refreshInspector();
}

export async function jumpToAgentSession(
  agentId: string | null,
  target: SessionRecord,
): Promise<void> {
  if (hs.isHardIncompatibleServer()) return;
  const cleanAgent = (agentId || '').trim() || null;
  if (!cleanAgent || cleanAgent === state.activeAgentId) {
    const existing = state.sessions.find((s) => s.sessionId === target.sessionId) ?? target;
    await selectSession(existing);
    return;
  }
  const wrap = $('rs-agent-chips');
  wrap?.querySelectorAll<HTMLElement>('.rs-chip').forEach((chip) =>
    chip.classList.toggle('active', chip.dataset.agentId === cleanAgent)
  );
  stripDeepLinkUrlParams();
  st.persistClientState({
    active_agent_id: cleanAgent,
    active_session_id: target.sessionId,
    ...(target.cwd ? { active_cwd: target.cwd } : {}),
  });
  await connectAgent(cleanAgent, target);
}

export function didOtherDeviceSwitchSession(latest: unknown): boolean {
  if (!isRecord(latest) || typeof latest.active_session_id !== 'string') return false;
  const sid = latest.active_session_id;
  if (!sid || sid === state.sessionId) return false;
  const remoteAgent = typeof latest.active_agent_id === 'string' ? latest.active_agent_id : '';
  return !remoteAgent || !state.activeAgentId || remoteAgent === state.activeAgentId;
}

Object.assign(appHooks, { boot, connectAgent, jumpToAgentSession, ensureSessionConnectedForSend });
