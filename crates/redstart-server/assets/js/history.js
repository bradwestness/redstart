function extractConfigOptions(res) {
  if (!res) return [];
  if (Array.isArray(res.configOptions) && res.configOptions.length) return res.configOptions;
  const out = [];
  if (res.modes && Array.isArray(res.modes.availableModes) && res.modes.availableModes.length) {
    out.push({
      id: 'mode',
      name: 'Mode',
      currentValue: res.modes.currentModeId || res.modes.availableModes[0].id,
      options: res.modes.availableModes.map((m) => ({ value: m.id, name: m.name || m.id })),
    });
  }
  if (res.models && Array.isArray(res.models.availableModels) && res.models.availableModels.length) {
    out.push({
      id: 'model',
      name: 'Model',
      currentValue: res.models.currentModelId || res.models.availableModels[0].modelId,
      options: res.models.availableModels.map((m) => ({ value: m.modelId || m.id, name: m.name || m.modelId || m.id })),
    });
  }
  return out;
}

const LOCAL_MCP_URL = (window.location.hostname === '127.0.0.1' || window.location.hostname === 'localhost')
  ? `${window.location.origin}${basePrefix}/mcp`
  : 'http://127.0.0.1:9123/mcp';
const DEFAULT_MCP = [{ type: 'http', name: 'redstart-server', url: LOCAL_MCP_URL, headers: [] }];

function persistedEventToTimelineItem(ev) {
  if (!ev || !ev.kind) return null;
  if (ev.kind === 'user') {
    return { type: 'user', body: ev.body || '' };
  }
  if (ev.kind === 'agent') {
    return { type: 'agent', thought: ev.thought || '', body: ev.body || '' };
  }
  if (ev.kind === 'tool') {
    let rawObj = null;
    if (ev.raw_json) {
      try { rawObj = JSON.parse(ev.raw_json); } catch {}
    }
    if (isChecklistToolTitle(ev.title) && extractPlanStepsFromObj(rawObj)) {
      return null;
    }
    return {
      type: 'tool',
      toolCallId: ev.tool_call_id || ev.item_key,
      title: ev.title || 'Tool call',
      kind: ev.tool_kind || '',
      status: ev.status || 'completed',
      detail: ev.body || '',
      rawObj,
    };
  }
  return null;
}

function isTerminalToolStatus(st) {
  const low = String(st || '').toLowerCase();
  return low === 'completed' || low === 'failed' || low === 'error' || low === 'cancelled' || low === 'canceled';
}

function itemMatchKey(item) {
  if (!item) return '';
  if (item.type === 'tool' && item.toolCallId) return `tool:${item.toolCallId}`;
  if (item.type === 'user') return `user:${String(item.body || '').trim().slice(0, 160)}`;
  if (item.type === 'agent') {
    const b = String(item.body || '').trim().slice(0, 160);
    const t = String(item.thought || '').trim().slice(0, 80);
    return `agent:${b || t}`;
  }
  return '';
}

function mergeTailItems(base, extra) {
  if (!Array.isArray(extra) || !extra.length) return base;
  if (!base.length) return extra.map((it) => ({ ...it }));
  const merged = base.slice();
  const extraToolsById = new Map();
  for (const p of extra) {
    if (p.type === 'tool' && p.toolCallId) extraToolsById.set(p.toolCallId, p);
  }
  for (const item of merged) {
    if (item.type === 'tool' && item.toolCallId && extraToolsById.has(item.toolCallId)) {
      const p = extraToolsById.get(item.toolCallId);
      if (!isTerminalToolStatus(item.status) && isTerminalToolStatus(p.status)) {
        item.status = p.status;
      }
      if ((!item.detail || (p.detail && p.detail.length > item.detail.length)) && p.detail) item.detail = p.detail;
      if (!item.rawObj && p.rawObj) item.rawObj = p.rawObj;
    }
  }
  const mergedKeys = new Set(merged.map(itemMatchKey).filter(Boolean));
  let anchorIdx = -1;
  for (let i = extra.length - 1; i >= 0; i -= 1) {
    const k = itemMatchKey(extra[i]);
    if (k && mergedKeys.has(k)) {
      anchorIdx = i;
      break;
    }
  }
  if (anchorIdx >= 0 && anchorIdx < extra.length - 1) {
    const tail = extra.slice(anchorIdx + 1);
    for (const p of tail) {
      const k = itemMatchKey(p);
      if (k && mergedKeys.has(k)) continue;
      merged.push({ ...p });
      if (k) mergedKeys.add(k);
    }
  } else if (anchorIdx === -1 && extra.length > merged.length) {
    for (const p of extra.slice(merged.length)) {
      const k = itemMatchKey(p);
      if (k && mergedKeys.has(k)) continue;
      merged.push({ ...p });
      if (k) mergedKeys.add(k);
    }
  }
  return merged;
}

function reconcileSessionHistory(replayedItems, persistedHistory, cachedItems = []) {
  const persistedRaw = (persistedHistory && Array.isArray(persistedHistory.items)) ? persistedHistory.items : [];
  const persistedItems = persistedRaw.map(persistedEventToTimelineItem).filter(Boolean);
  const hasActiveTurn = Boolean(persistedHistory && persistedHistory.active_turn);

  let merged;
  if (replayedItems.length) {
    merged = replayedItems.slice();
    merged = mergeTailItems(merged, persistedItems);
    merged = mergeTailItems(merged, cachedItems);
  } else if (cachedItems.length) {
    merged = cachedItems.map((it) => ({ ...it }));
    merged = mergeTailItems(merged, persistedItems);
  } else {
    merged = persistedItems;
  }

  if (!hasActiveTurn) {
    for (const item of merged) {
      if (item.type === 'tool' && !isTerminalToolStatus(item.status)) {
        item.status = 'cancelled';
      }
    }
  }
  return merged;
}

function renderTimelineLoadingShimmer() {
  return `
    <div class="rs-loading-stub rs-shimmer-stack" role="status" aria-label="Loading conversation">
      <div class="rs-shimmer-block is-user">
        <div class="rs-shimmer-line" style="width:72%"></div>
        <div class="rs-shimmer-line" style="width:46%"></div>
      </div>
      <div class="rs-shimmer-block">
        <div class="rs-shimmer-pill"></div>
        <div class="rs-shimmer-line" style="width:94%"></div>
        <div class="rs-shimmer-line" style="width:88%"></div>
        <div class="rs-shimmer-line" style="width:62%"></div>
        <div class="rs-shimmer-card"></div>
      </div>
      <div class="rs-shimmer-block is-user" style="max-width:62%">
        <div class="rs-shimmer-line" style="width:80%"></div>
      </div>
      <div class="rs-shimmer-block">
        <div class="rs-shimmer-line" style="width:91%"></div>
        <div class="rs-shimmer-line" style="width:78%"></div>
        <div class="rs-shimmer-line" style="width:52%"></div>
      </div>
    </div>`;
}

async function selectSession(rawSession, persist = true) {
  const s = (typeof rawSession === 'string')
    ? { sessionId: rawSession, cwd: state.cwd, title: null }
    : normalizeSession(rawSession);
  if (!s || !s.sessionId) return;
  saveCurrentDraft();
  saveSessionCache();
  ttsStop();
  if (pttState.active) stopPtt(true);
  const seq = ++state.loadSeq;
  state.sessionId = s.sessionId;
  if (typeof clearSessionBrowserNotification === 'function') clearSessionBrowserNotification(s.sessionId);
  if (s.cwd) state.cwd = s.cwd;
  updateTopbarCwd();
  if (persist) {
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: s.sessionId, active_cwd: state.cwd });
  }
  upsertLocalSession(s.sessionId, { cwd: s.cwd || state.cwd, title: s.title || undefined }, false);
  const cached = state.sessionCache.get(s.sessionId) || null;
  const cachedItemsSnapshot = cached ? cached.items.map((it) => ({ ...it })) : [];
  const knownActiveTurn = state.activeTurns.get(s.sessionId) || null;
  state.replayBuffer = [];
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  state.planVisibleOverride = null;
  state.expandedDetails.clear();
  state.unseenUpdates = 0;
  restoreDraft(s.sessionId);
  if (typeof fetchSessionQueue === 'function') fetchSessionQueue(s.sessionId);
  state.isReplaying = true;
  setLiveActivity(knownActiveTurn ? (knownActiveTurn.label || 'Working…') : null);
  $('rs-session-title').textContent = s.title || s.sessionId.slice(0, 12);
  renderSessions();

  const tl = $('rs-timeline');
  if (cached) {
    state.items = cached.items.map((it) => ({ ...it }));
    state.planSteps = cached.planSteps.map((st) => ({ ...st }));
    state.isPinnedToBottom = cached.isPinnedToBottom;
    if (cached.configOptions && cached.configOptions.length) {
      state.configOptions = cached.configOptions.slice();
      renderConfigOptions();
    }
    renderPlanBar();
    renderTimeline(false);
    if (tl) {
      tl.classList.remove('is-loading');
      if (!cached.isPinnedToBottom) tl.scrollTop = cached.scrollTop;
    }
  } else {
    state.items = [];
    state.isPinnedToBottom = true;
    if (tl) {
      tl.classList.remove('is-loading');
      tl.innerHTML = renderTimelineLoadingShimmer();
      tl.scrollTop = tl.scrollHeight;
    }
    const bar = $('rs-live-progress');
    if (bar) bar.hidden = false;
  }

  const historyPromise = apiGet(`/api/sessions/${encodeURIComponent(s.sessionId)}/history`).catch(() => null);
  let loadRes = null;
  if (!knownActiveTurn) {
    try {
      loadRes = await rpcCall('session/load', { sessionId: s.sessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
    } catch (_) {
      // If the ACP agent cannot replay this session, fall back cleanly to persisted SQLite history.
    }
  } else {
    loadRes = { _redstartActiveTurn: true };
  }
  if (seq !== state.loadSeq) return;
  const persisted = await historyPromise;
  if (seq !== state.loadSeq) return;

  const replayed = state.replayBuffer || [];
  const replayedPlan = state.replayPlanSteps;
  const replayedCfg = state.replayConfigOptions;
  state.replayBuffer = null;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  state.isReplaying = false;

  const shortCircuited = Boolean(loadRes && loadRes._redstartActiveTurn);
  if (loadRes && !shortCircuited) {
    const nextCfg = extractConfigOptions(loadRes);
    if (nextCfg.length) {
      state.configOptions = nextCfg;
      renderConfigOptions();
    }
  } else if (replayedCfg && replayedCfg.length) {
    state.configOptions = replayedCfg;
    renderConfigOptions();
  }
  const activeTurn = (persisted && persisted.active_turn) || state.activeTurns.get(s.sessionId) || null;
  const reconciledPersisted = activeTurn && persisted && !persisted.active_turn
    ? { ...persisted, active_turn: activeTurn }
    : persisted;
  state.items = reconcileSessionHistory(replayed, reconciledPersisted, cachedItemsSnapshot);
  let persistedPlan = null;
  if (persisted && persisted.plan_json) {
    try {
      persistedPlan = extractPlanStepsFromObj(JSON.parse(persisted.plan_json));
    } catch {
      persistedPlan = null;
    }
  }
  state.planSteps = reconcilePlanSteps(replayedPlan, persistedPlan, Boolean(activeTurn));
  if (tl) tl.classList.remove('is-loading');
  if (activeTurn) {
    setSessionActiveTurn(s.sessionId, activeTurn.label || 'Working…', state.activeAgentId);
    setLiveActivity(activeTurn.label || 'Working…');
  } else {
    const bar = $('rs-live-progress');
    if (bar && !state.isGenerating) bar.hidden = true;
    syncActiveTurns();
  }
  renderPlanBar();
  renderTimeline(false);
  saveSessionCache();
  refreshInspector();
}

async function startNewSession(targetCwd) {
  saveCurrentDraft();
  const nextCwd = (typeof targetCwd === 'string' && targetCwd.trim()) ? targetCwd.trim() : state.cwd;
  state.cwd = nextCwd;
  updateTopbarCwd();
  setLiveActivity(null);
  const res = await rpcCall('session/new', { cwd: state.cwd, mcpServers: DEFAULT_MCP });
  const newId = res.sessionId || res.id;
  state.sessionId = newId;
  state.items = [];
  state.planSteps = [];
  state.planVisibleOverride = null;
  state.expandedDetails.clear();
  state.isPinnedToBottom = true;
  state.unseenUpdates = 0;
  renderPlanBar();
  updateJumpLatestBtn();
  restoreDraft(newId);
  state.configOptions = extractConfigOptions(res);
  renderConfigOptions();
  $('rs-session-title').textContent = 'New session';
  upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
  persistClientState({ active_agent_id: state.activeAgentId, active_session_id: newId, active_cwd: state.cwd });
  await refreshSessions();
  renderTimeline();
  refreshInspector();
}
