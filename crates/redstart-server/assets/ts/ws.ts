/** WebSocket connection lifecycle, reconnect-on-send, and Web UI bootstrap. */
import { apiGet, rejectPendingRpcs, rpcCall, wsUrlForAgent } from '@rs/api';
import { renderConfigOptions } from '@rs/config_popover';
import { $, getErrorMessage, getShellEl, isRecord } from '@rs/dom';
import { readDeepLinkAgentId, readDeepLinkSessionId } from '@rs/fleet';
import { renderTimelineLoadingShimmer, selectSession, startNewSession } from '@rs/history';
import { renderSlashPopup } from '@rs/mentions';
import { applyAuthCapabilitiesFromInit, renderPrefsAuthSection } from '@rs/phase3';
import * as plan from '@rs/plan';
import { syncServerSelfUpdateUi } from '@rs/server_update';
import { refreshSessions, renderSessions } from '@rs/sessions';
import {
  appHooks,
  applyAgentAccentTheme,
  persistClientState,
  pickPreferredSession,
  state,
} from '@rs/state';
import { clearLocalAgentTabStatus, getSessionDisplayTitle, syncTabStatus } from '@rs/tab_status';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import type { AgentDescriptor, SavedClientState, SessionRecord } from '@rs/types';
import { renderUsagePill, resetAgentQuotaState } from '@rs/usage';
import { refreshUnifiedSessions, syncTopbarHostAgent } from '@rs/unified_menu';
import * as hs from '@rs/ws_handshake';
import { handleWsMessage } from '@rs/ws_messages';

void syncServerSelfUpdateUi;

const optStr = (v: unknown): string | null => (typeof v === 'string' ? v : null);
const setText = (id: string, text: string): void => {
  const el = $(id);
  if (el) el.textContent = text;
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
      }))
    : [];
  return { agents, defaultAgent: optStr(raw.default) || null };
}

async function initializeWsHandshake(
  ws: WebSocket,
  updateTitleOnHardIncompat: boolean,
): Promise<boolean> {
  const init = await rpcCall('initialize', hs.buildWebInitializeParams());
  if (state.ws !== ws) return false;
  if (hs.applyServerHandshakeFromInit(init).hardIncompatible) {
    setText('rs-conn-status', 'Reload required');
    if (updateTitleOnHardIncompat) {
      const curTitle = $('rs-session-title');
      if (curTitle && curTitle.textContent === 'Loading…') curTitle.textContent = 'Update required';
      renderTimeline();
    }
    closeWsQuietly(ws);
    return false;
  }
  applyAuthCapabilitiesFromInit(init);
  setText('rs-conn-status', formatAgentInfoLabel(init));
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
  state.activeTurns.clear();
  plan.updateAgentChipActivity();
  rejectPendingRpcs('Disconnected');
  setLiveActivity(null);
  if (hs.isHardIncompatibleServer()) {
    setText('rs-conn-status', 'Reload required');
    return setHidden('rs-continue-banner', true);
  }
  setText('rs-conn-status', 'Paused');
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
  applyAgentAccentTheme(agentId);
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
  renderTimeline(true);
  const rawExpectedSid = targetSession?.sessionId ||
    (agentId && state.savedState.last_sessions_by_agent[agentId]) ||
    (state.savedState.active_agent_id === agentId ? state.savedState.active_session_id : null) ||
    null;
  const expectedSid = targetSession?.sessionId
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
  setText('rs-conn-status', 'Connecting…');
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
      await Promise.all([refreshSessions(), plan.syncActiveTurns()]);
      void refreshUnifiedSessions();
      if (state.ws !== ws) return;
      if (state.loadSeq === connectLoadSeq) {
        const deepLinkSid = readDeepLinkSessionId();
        let preferred = targetSession
          ? (state.sessions.find((s) => s.sessionId === targetSession.sessionId) ?? targetSession)
          : null;
        if (!preferred && deepLinkSid) {
          preferred = state.sessions.find((s) => s.sessionId === deepLinkSid) ?? {
            sessionId: deepLinkSid,
          };
          try {
            const url = new URL(globalThis.location.href);
            url.searchParams.delete('session');
            globalThis.history.replaceState({}, '', url.pathname + url.search + url.hash);
          } catch { /* ignore */ }
        }
        if (!preferred) preferred = pickPreferredSession(agentId);
        if (preferred) await selectSession(preferred, true);
        else if (
          !await startNewSession() && state.ws === ws && state.loadSeq === connectLoadSeq &&
          !state.sessionId
        ) {
          const curTitle = $('rs-session-title');
          if (curTitle && curTitle.textContent === 'Loading…') curTitle.textContent = 'New session';
          renderTimeline();
        }
      }
      if (state.ws !== ws) return;
      appHooks.refreshAttentionInbox(true);
    } catch (e) {
      if (state.ws !== ws) return;
      if (state.loadSeq === connectLoadSeq) renderTimeline();
      setText('rs-conn-status', `Error: ${getErrorMessage(e)}`);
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
    persistClientState({
      active_agent_id: state.activeAgentId,
      active_session_id: state.sessionId,
      active_cwd: state.cwd,
    });
    return true;
  }
  const targetAgent = state.activeAgentId;
  const targetSessionId = state.sessionId;
  const targetCwd = state.cwd;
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
        if (!await initializeWsHandshake(ws, false)) return finish(false);
        await refreshSessions();
        if (state.ws !== ws) return finish(false);
        if (targetSessionId) {
          const match = state.sessionId === targetSessionId
            ? state.sessions.find((s) => s.sessionId === targetSessionId)
            : null;
          if (!match) return finish(false);
          await selectSession(match, true);
        } else {
          if (state.sessionId) return finish(false);
          const preferred = state.sessions.find((s) => !state.meta[s.sessionId]?.archived);
          if (preferred) await selectSession(preferred, true);
          else await startNewSession(targetCwd);
        }
        finish(
          Boolean(state.sessionId && (!targetSessionId || state.sessionId === targetSessionId)),
        );
      } catch {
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
    const hasDeepLinkAgent = Boolean(
      deepLinkAgent && state.agents.some((a) => a.id === deepLinkAgent),
    );
    if (hasDeepLinkAgent) {
      try {
        const url = new URL(globalThis.location.href);
        url.searchParams.delete('agent');
        globalThis.history.replaceState({}, '', url.pathname + url.search + url.hash);
      } catch { /* ignore */ }
    }
    const initialAgent = hasDeepLinkAgent
      ? deepLinkAgent
      : (saved?.active_agent_id && state.agents.some((a) => a.id === saved.active_agent_id)
        ? saved.active_agent_id
        : defaultAgent);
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
          wrap.querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
          b.classList.add('active');
          persistClientState({ active_agent_id: a.id });
          void connectAgent(a.id);
        };
        wrap.appendChild(b);
      }
    }
    plan.updateAgentChipActivity();
    void connectAgent(initialAgent);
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
  persistClientState({
    active_agent_id: cleanAgent,
    active_session_id: target.sessionId,
    ...(target.cwd ? { active_cwd: target.cwd } : {}),
  });
  await connectAgent(cleanAgent, target);
}

appHooks.boot = boot;
appHooks.connectAgent = connectAgent;
appHooks.jumpToAgentSession = jumpToAgentSession;
appHooks.ensureSessionConnectedForSend = ensureSessionConnectedForSend;
