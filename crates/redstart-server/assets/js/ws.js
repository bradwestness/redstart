function resetReplayState() {
  state.isReplaying = false;
  state.replayBuffer = null;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  state.replayUsage = null;
}

const MAX_HANDSHAKE_U32 = 0xFFFFFFFF;
const MAX_HANDSHAKE_TOKEN_LEN = 64;
const MAX_HANDSHAKE_CAPABILITIES = 64;
const SAFE_SERVER_VERSION_RE = /^[A-Za-z0-9._+-]+$/;
const SAFE_CAPABILITY_RE = /^[A-Za-z0-9_./-]+$/;
const ALLOWED_HOST_OS = new Set(['linux', 'macos', 'windows', 'freebsd']);

function parsePositiveU32(val, fallback) {
  return (typeof val === 'number' && Number.isInteger(val) && val >= 1 && val <= MAX_HANDSHAKE_U32)
    ? val
    : fallback;
}

function sanitizeServerVersion(raw) {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > MAX_HANDSHAKE_TOKEN_LEN) return null;
  return SAFE_SERVER_VERSION_RE.test(trimmed) ? trimmed : null;
}

function sanitizeCapabilities(rawList) {
  if (!Array.isArray(rawList)) return [];
  const out = [];
  const seen = new Set();
  const limit = Math.min(rawList.length, MAX_HANDSHAKE_CAPABILITIES);
  for (let i = 0; i < limit; i += 1) {
    const item = rawList[i];
    if (typeof item !== 'string') continue;
    const trimmed = item.trim();
    if (!trimmed || trimmed.length > MAX_HANDSHAKE_TOKEN_LEN || !SAFE_CAPABILITY_RE.test(trimmed)) continue;
    if (!seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

function sanitizeHostOs(raw) {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  if (!norm) return null;
  return ALLOWED_HOST_OS.has(norm) ? norm : 'other';
}

function parseServerHandshakeFromInit(init) {
  const rs = init && init._meta && init._meta.redstart && typeof init._meta.redstart === 'object'
    ? init._meta.redstart
    : null;
  const rawApi = rs ? parsePositiveU32(rs.apiVersion, 0) : 0;
  const minClient = rs ? parsePositiveU32(rs.minClientApiVersion, 1) : 1;
  const serverVersion = rs ? sanitizeServerVersion(rs.serverVersion) : null;
  const capabilities = rs ? sanitizeCapabilities(rs.capabilities) : [];
  const hostOs = rs ? sanitizeHostOs(rs.hostOs) : null;
  return {
    serverVersion,
    apiVersion: rawApi,
    minClientApiVersion: minClient,
    capabilities,
    hostOs,
    legacyUnversioned: rawApi === 0,
    hardIncompatible: false,
  };
}

function isHardIncompatibleServer() {
  return Boolean(state.serverHandshake && state.serverHandshake.hardIncompatible);
}

function buildWebInitializeParams() {
  const pageVersion = sanitizeServerVersion(shell && shell.dataset && shell.dataset.serverVersion) || '0.1.0';
  const pageApi = parsePositiveU32(
    Number.parseInt((shell && shell.dataset && shell.dataset.apiVersion) || '1', 10),
    1,
  );
  return {
    protocolVersion: 1,
    clientCapabilities: { terminal: true, elicitation: { form: {}, url: {} } },
    clientInfo: { name: 'redstart-web', version: pageVersion },
    _meta: {
      redstart: {
        supportedCanonicalVersions: [1],
        clientApiVersion: pageApi,
        minServerApiVersion: 1,
      },
    },
  };
}

function hasServerCapability(cap) {
  return Boolean(state.serverHandshake && Array.isArray(state.serverHandshake.capabilities) && state.serverHandshake.capabilities.includes(cap));
}

function applyServerHandshakeFromInit(init) {
  const hs = parseServerHandshakeFromInit(init);
  const pageVersion = sanitizeServerVersion(shell && shell.dataset && shell.dataset.serverVersion) || '';
  const pageApi = parsePositiveU32(
    Number.parseInt((shell && shell.dataset && shell.dataset.apiVersion) || '1', 10),
    1,
  );
  let hard = false;
  let message = '';
  if (!hs.legacyUnversioned && pageApi < hs.minClientApiVersion) {
    hard = true;
    message = `Redstart server${hs.serverVersion ? ` v${hs.serverVersion}` : ''} requires Web UI API v${hs.minClientApiVersion} (loaded tab is v${pageApi}). Reload to update.`;
  } else if (!hs.legacyUnversioned && (hs.apiVersion !== pageApi || (pageVersion && hs.serverVersion && hs.serverVersion !== pageVersion))) {
    message = `Redstart server updated${hs.serverVersion ? ` to v${hs.serverVersion}` : ''}. Reload this tab for the latest UI.`;
  }
  const prevHandshake = state.serverHandshake;
  const prevVersion = prevHandshake && prevHandshake.serverVersion ? prevHandshake.serverVersion : '';
  const nextVersion = hs.serverVersion || '';
  const versionChanged = Boolean(prevHandshake && prevVersion !== nextVersion);
  hs.hardIncompatible = hard;
  state.serverHandshake = hs;
  if (versionChanged) {
    state.serverUpdateAvailable = false;
    if (!state.serverUpdateBusy) {
      const statusEl = $('rs-server-update-status');
      if (statusEl) statusEl.textContent = 'In-place updates are enabled on this host.';
    }
  }
  if (typeof syncServerSelfUpdateUi === 'function') syncServerSelfUpdateUi();
  if (hard) {
    if (typeof stopPtt === 'function' && typeof pttState !== 'undefined' && pttState.active) stopPtt(true);
    const cont = $('rs-continue-banner');
    if (cont) cont.hidden = true;
  }
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (typeof renderPromptQueue === 'function') renderPromptQueue();
  const banner = $('rs-compat-banner');
  const msgEl = $('rs-compat-msg');
  const dismissBtn = $('rs-compat-dismiss-btn');
  const reloadBtn = $('rs-compat-reload-btn');
  if (!banner || !msgEl) return hs;
  const key = `${hs.serverVersion || ''}:${hs.apiVersion}:${hs.minClientApiVersion}:${hard ? 'hard' : 'soft'}`;
  if (!message || (!hard && state.compatBannerDismissedKey === key)) {
    banner.hidden = true;
    return hs;
  }
  msgEl.textContent = message;
  banner.hidden = false;
  if (reloadBtn && !reloadBtn._rsBound) {
    reloadBtn._rsBound = true;
    reloadBtn.addEventListener('click', () => window.location.reload());
  }
  if (dismissBtn) {
    dismissBtn.hidden = hard;
    dismissBtn.onclick = () => {
      state.compatBannerDismissedKey = key;
      banner.hidden = true;
    };
  }
  return hs;
}

function handleWsClosed(ws) {
  if (state.ws !== ws) return;
  state.loadingSessions.clear();
  resetReplayState();
  if (state.activeTurnsTimer) { clearTimeout(state.activeTurnsTimer); state.activeTurnsTimer = null; }
  state.activeTurnsSeq = (state.activeTurnsSeq || 0) + 1;
  state.activeTurns.clear();
  if (typeof updateAgentChipActivity === 'function') updateAgentChipActivity();
  rejectPendingRpcs('Disconnected');
  setLiveActivity(null);
  if (isHardIncompatibleServer()) {
    $('rs-conn-status').textContent = 'Reload required';
    $('rs-continue-banner').hidden = true;
    return;
  }
  $('rs-conn-status').textContent = 'Paused';
  $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
  $('rs-continue-banner').hidden = false;
}

async function connectAgent(agentId) {
  if (typeof stopPtt === 'function' && pttState.active) stopPtt(true);
  saveCurrentDraft();
  saveSessionCache();
  if (typeof ttsStop === 'function') ttsStop();
  state.silentSnapshotPending = false;
  ++state.loadSeq;
  state.loadingSessions.clear();
  resetReplayState();
  state.reconnectSendPromise = null;
  state.reconnectSendTarget = null;
  rejectPendingRpcs('Connection switched');
  if (state.ws) { try { state.ws.close(); } catch {} }
  state.activeAgentId = agentId;
  applyAgentAccentTheme(agentId);
  state.sessionId = null;
  state.sessions = [];
  state.items = [];
  state.planSteps = [];
  state.planVisibleOverride = null;
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  if (state.resolvedInteractiveIds) state.resolvedInteractiveIds.clear();
  state.isPinnedToBottom = true;
  state.unseenUpdates = 0;
  renderPlanBar();
  updateJumpLatestBtn();
  restoreDraft(null);
  state.configOptions = [];
  state.authCaps = null;
  state.slashCommands = [];
  if (typeof renderPrefsAuthSection === 'function') renderPrefsAuthSection();
  if (typeof renderSlashPopup === 'function') renderSlashPopup();
  state.usage = null;
  state.agentTier = null;
  state.usagePopoverOpen = false;
  if (typeof resetAgentQuotaState === 'function') resetAgentQuotaState();
  setLiveActivity(null);
  renderConfigOptions();
  if (typeof renderUsagePill === 'function') renderUsagePill();
  renderSessions();
  renderTimeline(true);
  const expectedSid = (state.savedState && state.savedState.last_sessions_by_agent && agentId && state.savedState.last_sessions_by_agent[agentId])
    || (state.savedState && state.savedState.active_agent_id === agentId ? state.savedState.active_session_id : null)
    || null;
  const expectedCached = expectedSid ? state.sessionCache.get(expectedSid) : null;
  const tlEl = $('rs-timeline');
  if (expectedCached && tlEl) {
    state.items = expectedCached.items.map((it) => ({ ...it }));
    renderTimeline(true);
  } else if (tlEl && typeof renderTimelineLoadingShimmer === 'function') {
    tlEl.innerHTML = renderTimelineLoadingShimmer();
    tlEl.scrollTop = tlEl.scrollHeight;
  }
  shell.classList.remove('show-mobile-sidebar');
  const expectedTitle = expectedSid && typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(expectedSid) : '';
  $('rs-session-title').textContent = expectedTitle || 'Loading…';
  if (typeof syncTabStatus === 'function') syncTabStatus();
  $('rs-conn-status').textContent = 'Connecting…';
  const ws = new WebSocket(wsUrlForAgent(agentId));
  state.ws = ws;
  ws.onmessage = (ev) => {
    if (state.ws !== ws) return;
    handleWsMessage(ev.data);
  };
  ws.onclose = () => handleWsClosed(ws);
  ws.onopen = async () => {
    if (state.ws !== ws) return;
    $('rs-continue-banner').hidden = true;
    try {
      const init = await rpcCall('initialize', buildWebInitializeParams());
      if (state.ws !== ws) return;
      const hs = applyServerHandshakeFromInit(init);
      if (hs && hs.hardIncompatible) {
        $('rs-conn-status').textContent = 'Reload required';
        const titleEl = $('rs-session-title');
        if (titleEl && titleEl.textContent === 'Loading…') titleEl.textContent = 'Update required';
        renderTimeline();
        try { ws.close(); } catch {}
        return;
      }
      if (typeof applyAuthCapabilitiesFromInit === 'function') applyAuthCapabilitiesFromInit(init);
      const info = init.agentInfo || {};
      $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
      await Promise.all([refreshSessions(), syncActiveTurns()]);
      if (state.ws !== ws) return;
      const preferred = pickPreferredSession(agentId);
      if (preferred) await selectSession(preferred, true);
      else {
        const created = await startNewSession();
        if (!created && state.ws === ws && !state.sessionId) {
          const titleEl = $('rs-session-title');
          if (titleEl && titleEl.textContent === 'Loading…') titleEl.textContent = 'New session';
          renderTimeline();
        }
      }
    } catch (e) {
      if (state.ws !== ws) return;
      renderTimeline();
      $('rs-conn-status').textContent = `Error: ${e.message}`;
    }
  };
}

async function ensureSessionConnectedForSend() {
  if (isHardIncompatibleServer()) return false;
  $('rs-continue-banner').hidden = true;
  const pendingSid = state.sessionId;
  while (state.ws && state.ws.readyState === WebSocket.OPEN && state.isReplaying && state.openSessionPromise) {
    const curOpen = state.openSessionPromise;
    try { await curOpen; } catch {}
    if (state.sessionId !== pendingSid) return false;
    if (state.openSessionPromise === curOpen) break;
  }
  if (state.ws && state.ws.readyState === WebSocket.OPEN && state.sessionId && !state.isReplaying) {
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: state.sessionId, active_cwd: state.cwd });
    return true;
  }
  const targetAgent = state.activeAgentId;
  const targetSessionId = state.sessionId;
  const targetCwd = state.cwd;
  if (state.reconnectSendPromise && state.reconnectSendTarget
    && state.reconnectSendTarget.agent === targetAgent && state.reconnectSendTarget.sessionId === targetSessionId) {
    return state.reconnectSendPromise;
  }
  const promise = new Promise((resolve) => {
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      if (state.reconnectSendPromise === promise) { state.reconnectSendPromise = null; state.reconnectSendTarget = null; }
      resolve(ok);
    };
    rejectPendingRpcs('Reconnecting');
    state.loadingSessions.clear();
    resetReplayState();
    if (state.resolvedInteractiveIds) state.resolvedInteractiveIds.clear();
    if (state.ws) { try { state.ws.close(); } catch {} }
    const ws = new WebSocket(wsUrlForAgent(targetAgent));
    state.ws = ws;
    ws.onmessage = (ev) => { if (state.ws === ws) handleWsMessage(ev.data); };
    ws.onclose = () => { finish(false); handleWsClosed(ws); };
    ws.onerror = () => finish(false);
    ws.onopen = async () => {
      if (state.ws !== ws) { finish(false); return; }
      $('rs-continue-banner').hidden = true;
      try {
        const init = await rpcCall('initialize', buildWebInitializeParams());
        if (state.ws !== ws) { finish(false); return; }
        const hs = applyServerHandshakeFromInit(init);
        if (hs && hs.hardIncompatible) {
          $('rs-conn-status').textContent = 'Reload required';
          try { ws.close(); } catch {}
          finish(false);
          return;
        }
        if (typeof applyAuthCapabilitiesFromInit === 'function') applyAuthCapabilitiesFromInit(init);
        const info = init.agentInfo || {};
        $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
        await refreshSessions();
        if (state.ws !== ws) { finish(false); return; }
        if (targetSessionId) {
          if (state.sessionId !== targetSessionId) { finish(false); return; }
          const match = state.sessions.find((s) => s.sessionId === targetSessionId);
          if (!match) { finish(false); return; }
          await selectSession(match, true);
        } else {
          if (state.sessionId) { finish(false); return; }
          const preferred = state.sessions.find((s) => !(state.meta[s.sessionId] || {}).archived);
          if (preferred) await selectSession(preferred, true);
          else await startNewSession(targetCwd);
        }
        finish(Boolean(state.sessionId && (!targetSessionId || state.sessionId === targetSessionId)));
      } catch {
        finish(false);
      }
    };
  });
  state.reconnectSendPromise = promise;
  state.reconnectSendTarget = { agent: targetAgent, sessionId: targetSessionId };
  return promise;
}

async function boot() {
  try {
    const [cat, saved] = await Promise.all([
      apiGet('/agents'),
      apiGet('/api/state').catch(() => null),
    ]);
    if (saved) {
      state.savedState = saved;
      if (saved.active_cwd) state.cwd = saved.active_cwd;
      if (saved.busy_send_mode && typeof applyBusySendModeFromServer === 'function') {
        applyBusySendModeFromServer(saved.busy_send_mode);
      }
    }
    updateTopbarCwd();
    state.agents = cat.agents || [];
    const initialAgent = (saved && saved.active_agent_id && state.agents.some((a) => a.id === saved.active_agent_id))
      ? saved.active_agent_id
      : (cat.default || null);
    const wrap = $('rs-agent-chips');
    wrap.innerHTML = '';
    for (const a of state.agents) {
      const b = document.createElement('button');
      b.type = 'button';
      b.dataset.agentId = a.id;
      b.className = 'rs-chip' + (a.id === initialAgent ? ' active' : '');
      b.textContent = a.label;
      b.onclick = () => {
        if (isHardIncompatibleServer()) return;
        wrap.querySelectorAll('.rs-chip').forEach((c) => c.classList.remove('active'));
        b.classList.add('active');
        persistClientState({ active_agent_id: a.id });
        connectAgent(a.id);
      };
      wrap.appendChild(b);
    }
    updateAgentChipActivity();
    connectAgent(initialAgent);
  } catch {
    connectAgent(null);
  }
  refreshInspector();
}
