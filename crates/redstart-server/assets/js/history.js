function extractConfigOptions(res) {
  if (!res) return [];
  if (Array.isArray(res.configOptions) && res.configOptions.length) {
    return res.configOptions.map(normalizeConfigOption).filter(Boolean);
  }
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

function applySessionCatalog(catalog, agentId, activeSeqBefore) {
  const nextList = [];
  if (catalog && Array.isArray(catalog.sessions)) {
    state.meta = {};
    for (const s of catalog.sessions) {
      state.meta[s.session_id] = { session_id: s.session_id, pinned: Boolean(s.pinned), archived: Boolean(s.archived), title: s.title || null, cwd: s.cwd || null, updated_at: s.updated_at || 0 };
      nextList.push({ sessionId: s.session_id, title: s.title || null, cwd: s.cwd || null, updated_at: s.updated_at || 0 });
    }
    if (Array.isArray(catalog.active_turns)
      && (activeSeqBefore === undefined || (state.activeTurnsSeq || 0) === activeSeqBefore)) {
      const activeIds = new Set();
      let turnsChanged = false;
      for (const t of catalog.active_turns) {
        if (!t || !t.session_id) continue;
        activeIds.add(t.session_id);
        const prev = state.activeTurns.get(t.session_id);
        const nextLabel = t.label || (prev && prev.label) || 'Working…';
        const nextAgent = t.agent_id || (prev && prev.agent_id) || agentId || state.activeAgentId || '';
        if (!prev || prev.label !== nextLabel || prev.agent_id !== nextAgent) {
          state.activeTurns.set(t.session_id, {
            agent_id: nextAgent,
            session_id: t.session_id,
            label: nextLabel,
            started_at: (prev && prev.started_at) || Math.floor(Date.now() / 1000),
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
      if (turnsChanged) {
        if (state.sessionId && !state.isReplaying) {
          const wasGen = state.isGenerating;
          const curTurn = state.activeTurns.get(state.sessionId);
          const hasPendingInput = Boolean(
            (state.pendingPermissions && (state.pendingPermissions.get(state.sessionId) || []).length)
            || (state.pendingElicitations && (state.pendingElicitations.get(state.sessionId) || []).length),
          );
          if (curTurn) {
            if (typeof setLiveActivity === 'function') setLiveActivity(curTurn.label || 'Working…');
            if (!wasGen && !state.localPromptSessions.has(state.sessionId)
              && typeof refreshCurrentSessionSnapshotSilently === 'function') {
              refreshCurrentSessionSnapshotSilently();
            }
          } else if (wasGen && !state.localPromptSessions.has(state.sessionId) && !hasPendingInput) {
            if (typeof setLiveActivity === 'function') setLiveActivity(null);
            if (typeof refreshCurrentSessionSnapshotSilently === 'function') refreshCurrentSessionSnapshotSilently();
            if (typeof drainPromptQueue === 'function') drainPromptQueue(state.sessionId);
          }
        }
        if (typeof updateAgentChipActivity === 'function') updateAgentChipActivity();
        if (typeof scheduleActiveTurnsPoll === 'function') scheduleActiveTurnsPoll();
      }
    }
  }
  const prevById = new Map(state.sessions.map((s) => [s.sessionId, s]));
  if (state.sessionId && !nextList.some((s) => s.sessionId === state.sessionId)) {
    const prev = prevById.get(state.sessionId);
    const m = state.meta[state.sessionId] || {};
    nextList.unshift({ sessionId: state.sessionId, title: (prev && prev.title) || m.title || null, cwd: (prev && prev.cwd) || m.cwd || state.cwd || null });
  }
  state.sessions = nextList;
  renderSessions();
}

function attachPendingPermissions(items, sessionId) {
  const pendingPerms = sessionId && state.pendingPermissions.get(sessionId);
  if (Array.isArray(pendingPerms) && pendingPerms.length) {
    for (const p of pendingPerms) {
      if (!p.resolved && !items.some((i) => i.type === 'permission' && !i.resolved && i.requestId === p.requestId)) {
        items.push(p);
      }
    }
  }
  return items;
}

function renderTimelineLoadingShimmer() {
  return '<div class="rs-loading-stub rs-shimmer-stack" role="status" aria-label="Loading conversation">'
    + '<div class="rs-shimmer-block is-user"><div class="rs-shimmer-line" style="width:72%"></div><div class="rs-shimmer-line" style="width:46%"></div></div>'
    + '<div class="rs-shimmer-block"><div class="rs-shimmer-pill"></div><div class="rs-shimmer-line" style="width:94%"></div><div class="rs-shimmer-line" style="width:88%"></div><div class="rs-shimmer-line" style="width:62%"></div><div class="rs-shimmer-card"></div></div>'
    + '<div class="rs-shimmer-block is-user" style="max-width:62%"><div class="rs-shimmer-line" style="width:80%"></div></div>'
    + '<div class="rs-shimmer-block"><div class="rs-shimmer-line" style="width:91%"></div><div class="rs-shimmer-line" style="width:78%"></div><div class="rs-shimmer-line" style="width:52%"></div></div>'
    + '</div>';
}

async function selectSession(rawSession, persist = true) {
  const s = (typeof rawSession === 'string')
    ? { sessionId: rawSession, cwd: state.cwd, title: null }
    : normalizeSession(rawSession);
  if (!s || !s.sessionId) return;
  if (pttState.active) stopPtt(true);
  saveCurrentDraft();
  saveSessionCache();
  ttsStop();
  state.silentSnapshotPending = false;
  const seq = ++state.loadSeq;
  const ws = state.ws;
  state.sessionId = s.sessionId;
  if (typeof clearSessionBrowserNotification === 'function') clearSessionBrowserNotification(s.sessionId);
  const prevCwd = state.cwd;
  if (s.cwd) state.cwd = s.cwd;
  if (state.cwd !== prevCwd) state.historyPath = null;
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
  state.replayUsage = null;
  state.planVisibleOverride = null;
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.unseenUpdates = 0;
  restoreDraft(s.sessionId);
  if (typeof fetchSessionQueue === 'function') fetchSessionQueue(s.sessionId);
  state.isReplaying = true;
  setLiveActivity(knownActiveTurn ? (knownActiveTurn.label || 'Working…') : null);
  const initialTitle = s.title || (typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(s.sessionId) : '');
  $('rs-session-title').textContent = initialTitle || (cached ? s.sessionId.slice(0, 12) : 'Loading…');
  if (typeof syncTabStatus === 'function') syncTabStatus();
  renderSessions();

  const tl = $('rs-timeline');
  if (cached) {
    state.items = cached.items.map((it) => ({ ...it }));
    state.planSteps = cached.planSteps.map((st) => ({ ...st }));
    state.usage = cached.usage ? { ...cached.usage } : null;
    if (typeof renderUsagePill === 'function') renderUsagePill();
    state.isPinnedToBottom = cached.isPinnedToBottom;
    if (Array.isArray(cached.expandedDetails)) {
      cached.expandedDetails.forEach((k) => state.expandedDetails.add(k));
    }
    if (Array.isArray(cached.expandedTopLevelDetails)) {
      cached.expandedTopLevelDetails.forEach((k) => state.expandedTopLevelDetails.add(k));
    }
    if (cached.configOptions && cached.configOptions.length) {
      state.configOptions = cached.configOptions.slice();
      renderConfigOptions();
    }
    renderPlanBar();
    renderTimeline(true);
    if (tl) {
      tl.classList.remove('is-loading');
      if (!cached.isPinnedToBottom) tl.scrollTop = cached.scrollTop;
    }
  } else {
    state.items = [];
    state.planSteps = [];
    state.usage = null;
    if (typeof renderUsagePill === 'function') renderUsagePill();
    state.isPinnedToBottom = true;
    renderPlanBar();
    if (tl) {
      if (typeof teardownMediaElements === 'function') teardownMediaElements(tl);
      tl.classList.remove('is-loading');
      tl.innerHTML = renderTimelineLoadingShimmer();
      tl.scrollTop = tl.scrollHeight;
    }
    const bar = $('rs-live-progress');
    if (bar) bar.hidden = false;
  }

  const preFetchPending = typeof snapshotPendingInteractiveIds === 'function' ? snapshotPendingInteractiveIds(s.sessionId) : null;
  const activeSeqBefore = state.activeTurnsSeq || 0;
  const wsSeqBefore = state.wsLiveEventSeq || 0;
  const openPromise = (async () => {
    const snapshot = await apiPost(`/api/sessions/${encodeURIComponent(s.sessionId)}/open`, {
      agent_id: state.activeAgentId || null,
      cwd: state.cwd,
      mcp_servers: DEFAULT_MCP,
    }).catch(() => null);
    if (seq !== state.loadSeq || state.ws !== ws) return;

    const liveDeltas = state.replayBuffer || [];
    const livePlan = state.replayPlanSteps;
    const liveCfg = state.replayConfigOptions;
    state.replayBuffer = null;
    state.replayPlanSteps = null;
    state.replayConfigOptions = null;
    state.isReplaying = false;

    const snapCfg = (snapshot && Array.isArray(snapshot.config_options) && snapshot.config_options.length)
      ? snapshot.config_options.map(normalizeConfigOption).filter(Boolean)
      : [];
    if (snapCfg.length) {
      state.configOptions = snapCfg;
      renderConfigOptions();
    } else if (liveCfg && liveCfg.length) {
      state.configOptions = liveCfg.map(normalizeConfigOption).filter(Boolean);
      renderConfigOptions();
    }

    if (snapshot && Array.isArray(snapshot.available_commands) && typeof applyInlineAvailableCommands === 'function') {
      applyInlineAvailableCommands(snapshot.available_commands);
    }
    const snapItems = (snapshot && Array.isArray(snapshot.items))
      ? snapshot.items.map(snapshotItemToTimelineItem).filter(Boolean)
      : [];
    const baseItems = snapItems.length ? snapItems : cachedItemsSnapshot;
    const cachedEph = snapItems.length
      ? extractAnchoredEphemerals(cachedItemsSnapshot)
      : { dividers: [], others: [] };
    const pruned = (snapshot && typeof hydratePendingInteractiveFromSnapshot === 'function')
      ? hydratePendingInteractiveFromSnapshot(s.sessionId, snapshot, preFetchPending) : null;
    const cleanBase = typeof filterPrunedInteractiveItems === 'function' ? filterPrunedInteractiveItems(baseItems, pruned, s.sessionId) : baseItems;
    const cleanDeltas = typeof filterResolvedInteractiveItems === 'function' ? filterResolvedInteractiveItems(liveDeltas, s.sessionId) : liveDeltas;
    let merged = appendLiveDeltaItems(cleanBase, cachedEph.others.concat(cleanDeltas));
    merged = reinsertAnchoredDividers(merged, cachedEph.dividers);
    merged = attachPendingPermissions(merged, s.sessionId);
    if (typeof attachPendingElicitations === 'function') {
      merged = attachPendingElicitations(merged, s.sessionId);
    }
    state.items = merged;

    const snapPlan = (snapshot && Array.isArray(snapshot.plan) && snapshot.plan.length)
      ? snapshot.plan.map((st) => ({ title: st.content || st.title || '', status: st.status || 'pending' })).filter((st) => st.title)
      : [];
    state.planSteps = (livePlan && livePlan.length) ? livePlan : snapPlan;

    if (state.replayUsage) {
      state.usage = state.replayUsage;
      state.replayUsage = null;
    } else if (snapshot && snapshot.usage && typeof applyUsageUpdate === 'function') {
      applyUsageUpdate(snapshot.usage);
    }
    if (typeof renderUsagePill === 'function') renderUsagePill();
    if (tl) tl.classList.remove('is-loading');
    const activeTurnsChangedDuringOpen = (state.activeTurnsSeq || 0) !== activeSeqBefore;
    const hadLiveWsDuringOpen = (state.wsLiveEventSeq || 0) !== wsSeqBefore;
    const liveActiveTurn = state.activeTurns.get(s.sessionId) || null;
    const hasPendingInput = Boolean(
      (state.pendingPermissions && (state.pendingPermissions.get(s.sessionId) || []).length)
      || (state.pendingElicitations && (state.pendingElicitations.get(s.sessionId) || []).length),
    );
    const activeTurn = activeTurnsChangedDuringOpen
      ? liveActiveTurn
      : (snapshot ? (snapshot.active_turn || null) : liveActiveTurn);
    if (activeTurn) {
      setSessionActiveTurn(s.sessionId, activeTurn.label || 'Working…', activeTurn.agent_id || state.activeAgentId);
      setLiveActivity(activeTurn.label || 'Working…');
    } else if (hasPendingInput) {
      setLiveActivity('Waiting for input…');
    } else if (state.localPromptSessions.has(s.sessionId)) {
      setLiveActivity((liveActiveTurn && liveActiveTurn.label) || 'Working…');
    } else {
      if (snapshot && !activeTurnsChangedDuringOpen && !hadLiveWsDuringOpen && state.activeTurns.has(s.sessionId)
        && typeof clearSessionActiveTurn === 'function') {
        clearSessionActiveTurn(s.sessionId);
      }
      setLiveActivity(null);
      const bar = $('rs-live-progress');
      if (bar && !state.isGenerating) bar.hidden = true;
      if (!snapshot || hadLiveWsDuringOpen || activeTurnsChangedDuringOpen) syncActiveTurns();
    }
    const finalTitle = s.title || (typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(s.sessionId) : '');
    if ($('rs-session-title').textContent === 'Loading…') {
      $('rs-session-title').textContent = finalTitle || (state.items.length ? s.sessionId.slice(0, 12) : 'New session');
    }
    renderPlanBar();
    renderTimeline(!cached);
    if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
    saveSessionCache();
    refreshInspector();
  })();
  state.openSessionPromise = openPromise;
  try {
    await openPromise;
  } finally {
    if (state.openSessionPromise === openPromise) state.openSessionPromise = null;
  }
}

async function startNewSession(targetCwd) {
  if (pttState.active) stopPtt(true);
  saveCurrentDraft();
  saveSessionCache();
  ttsStop();
  state.silentSnapshotPending = false;
  const prevCwd = state.cwd;
  const nextCwd = (typeof targetCwd === 'string' && targetCwd.trim()) ? targetCwd.trim() : state.cwd;
  const startLoadSeq = state.loadSeq;
  const ws = state.ws;
  const newParams = { cwd: nextCwd, mcpServers: DEFAULT_MCP };
  if (typeof prefs !== 'undefined' && prefs.conciseMode && typeof CONCISE_MODE_SYSTEM_PROMPT === 'string') {
    newParams._meta = { redstart: { systemPromptAppend: CONCISE_MODE_SYSTEM_PROMPT } };
  }
  let res;
  try {
    res = await rpcCall('session/new', newParams);
    if (!res || !(res.sessionId || res.id)) throw new Error('Server did not return a session ID');
  } catch (err) {
    if (startLoadSeq === state.loadSeq && state.ws === ws) {
      const msg = String((err && err.message) || 'Could not start session');
      if (msg !== 'Connection switched' && msg !== 'Disconnected' && msg !== 'Reconnecting') {
        showTransientNotice(`New session failed: ${msg}`, 4500);
      }
      if (!state.openSessionPromise) {
        const titleEl = $('rs-session-title');
        const wasLoading = Boolean(state.isReplaying || (titleEl && titleEl.textContent === 'Loading…'));
        if (typeof resetReplayState === 'function') resetReplayState();
        else { state.isReplaying = false; state.replayBuffer = null; state.replayPlanSteps = null; state.replayConfigOptions = null; state.replayUsage = null; }
        const bar = $('rs-live-progress');
        if (bar && !state.isGenerating) bar.hidden = true;
        if (wasLoading && !state.sessionId) {
          if (titleEl && titleEl.textContent === 'Loading…') titleEl.textContent = 'New session';
          renderTimeline();
        }
      }
    }
    return null;
  }
  if (startLoadSeq !== state.loadSeq || state.ws !== ws) return null;
  const seq = ++state.loadSeq;
  if (typeof resetReplayState === 'function') resetReplayState();
  else { state.isReplaying = false; state.replayBuffer = null; state.replayPlanSteps = null; state.replayConfigOptions = null; state.replayUsage = null; }
  state.cwd = nextCwd;
  if (state.cwd !== prevCwd) state.historyPath = null;
  updateTopbarCwd();
  setLiveActivity(null);
  if (res && Array.isArray(res.availableCommands) && typeof applyInlineAvailableCommands === 'function') {
    applyInlineAvailableCommands(res.availableCommands);
  }
  const newId = res.sessionId || res.id;
  state.sessionId = newId;
  state.items = [];
  state.planSteps = [];
  state.usage = null;
  state.replayUsage = null;
  state.planVisibleOverride = null;
  if (typeof renderUsagePill === 'function') renderUsagePill();
  state.expandedDetails.clear();
  state.expandedTopLevelDetails.clear();
  state.isPinnedToBottom = true;
  state.unseenUpdates = 0;
  renderPlanBar();
  updateJumpLatestBtn();
  restoreDraft(newId);
  state.configOptions = extractConfigOptions(res);
  renderConfigOptions();
  $('rs-session-title').textContent = 'New session';
  if (typeof syncTabStatus === 'function') syncTabStatus();
  upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
  persistClientState({ active_agent_id: state.activeAgentId, active_session_id: newId, active_cwd: state.cwd });
  await refreshSessions();
  if (seq !== state.loadSeq || state.ws !== ws) return newId;
  renderTimeline(true);
  refreshInspector();
  return newId;
}

async function refreshCurrentSessionSnapshotSilently() {
  if (!state.sessionId || state.isReplaying) return;
  const ws = state.ws;
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  if (state.silentSnapshotInFlight) {
    state.silentSnapshotPending = true;
    return;
  }
  const sid = state.sessionId;
  const seq = state.loadSeq;
  const wsSeq = state.wsLiveEventSeq || 0;
  const activeSeq = state.activeTurnsSeq || 0;
  const agentId = state.activeAgentId || '';
  state.silentSnapshotInFlight = true;
  state.silentSnapshotPending = false;
  try {
    const q = agentId ? `?agent=${encodeURIComponent(agentId)}` : '';
    const preFetchPending = typeof snapshotPendingInteractiveIds === 'function' ? snapshotPendingInteractiveIds(sid) : null;
    const snapshot = await apiGet(`/api/sessions/${encodeURIComponent(sid)}/snapshot${q}`);
    if (!snapshot || state.sessionId !== sid || state.loadSeq !== seq || state.isReplaying
      || state.ws !== ws || ws.readyState !== WebSocket.OPEN) {
      return;
    }
    const pruned = typeof hydratePendingInteractiveFromSnapshot === 'function'
      ? hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchPending) : null;
    const snapItems = Array.isArray(snapshot.items)
      ? snapshot.items.map(snapshotItemToTimelineItem).filter(Boolean)
      : [];
    const eph = extractAnchoredEphemerals(state.items);
    let merged = appendLiveDeltaItems(snapItems, eph.others);
    merged = reinsertAnchoredDividers(merged, eph.dividers);
    merged = attachPendingPermissions(merged, sid);
    if (typeof attachPendingElicitations === 'function') {
      merged = attachPendingElicitations(merged, sid);
    }
    let changed = false;
    if (shouldApplySilentSnapshotItems(state.items, merged)) {
      state.items = merged;
      changed = true;
    } else if (state.items.length) {
      const baseCur = typeof filterPrunedInteractiveItems === 'function' ? filterPrunedInteractiveItems(state.items, pruned, sid) : state.items.slice();
      const withInteractive = typeof attachPendingElicitations === 'function'
        ? attachPendingElicitations(attachPendingPermissions(baseCur, sid), sid)
        : attachPendingPermissions(baseCur, sid);
      if (silentSnapshotSignature(withInteractive) !== silentSnapshotSignature(state.items)) {
        state.items = withInteractive;
        changed = true;
      }
    }
    if (Array.isArray(snapshot.plan) && snapshot.plan.length) {
      const nextPlan = snapshot.plan
        .map((st) => ({ title: st.content || st.title || '', status: st.status || 'pending' }))
        .filter((st) => st.title);
      if (nextPlan.length && typeof applyPlanSteps === 'function') applyPlanSteps(nextPlan);
    }
    if (snapshot.usage && typeof applyUsageUpdate === 'function') {
      applyUsageUpdate(snapshot.usage);
      if (typeof renderUsagePill === 'function') renderUsagePill();
    }
    const hadLiveWsDuringFetch = (state.wsLiveEventSeq || 0) !== wsSeq;
    const activeTurnsChangedDuringFetch = (state.activeTurnsSeq || 0) !== activeSeq;
    const hasPendingInput = Boolean(
      (state.pendingPermissions && (state.pendingPermissions.get(sid) || []).length)
      || (state.pendingElicitations && (state.pendingElicitations.get(sid) || []).length),
    );
    if (snapshot.active_turn) {
      if (!activeTurnsChangedDuringFetch && !hadLiveWsDuringFetch) {
        setSessionActiveTurn(sid, snapshot.active_turn.label || 'Working…', snapshot.active_turn.agent_id || state.activeAgentId);
        setLiveActivity(snapshot.active_turn.label || 'Working…');
      }
    } else if (!state.localPromptSessions.has(sid) && !hadLiveWsDuringFetch && !activeTurnsChangedDuringFetch && !hasPendingInput) {
      if (state.activeTurns.has(sid) && typeof clearSessionActiveTurn === 'function') {
        clearSessionActiveTurn(sid);
      }
      setLiveActivity(null);
    }
    if (changed) {
      scheduleRenderTimeline();
      saveSessionCache();
    }
    if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  } catch {} finally {
    state.silentSnapshotInFlight = false;
    if (state.silentSnapshotPending) {
      state.silentSnapshotPending = false;
      if (state.sessionId && !state.isReplaying && state.ws && state.ws.readyState === WebSocket.OPEN) {
        refreshCurrentSessionSnapshotSilently();
      }
    }
  }
}
