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

function snapshotItemToTimelineItem(ev) {
  if (!ev || !ev.kind) return null;
  if (ev.kind === 'user') return { type: 'user', body: ev.body || '' };
  if (ev.kind === 'agent') return { type: 'agent', thought: ev.thought || '', body: ev.body || '' };
  if (ev.kind === 'tool') {
    let rawObj = null;
    if (ev.raw_json) {
      try { rawObj = JSON.parse(ev.raw_json); } catch {}
    }
    const uiCard = ev.ui_card || null;
    if ((uiCard && uiCard.hideFromTimeline) || (isChecklistToolTitle(ev.title) && extractPlanStepsFromObj(rawObj))) {
      return null;
    }
    return {
      type: 'tool',
      toolCallId: ev.tool_call_id || ev.id,
      title: ev.title || 'Tool call',
      kind: ev.tool_kind || '',
      status: ev.status || 'completed',
      detail: ev.detail || ev.body || '',
      rawObj,
      uiCard,
    };
  }
  return null;
}

function appendLiveDeltaItems(base, deltas) {
  if (!Array.isArray(deltas) || !deltas.length) return base;
  const out = base.map((it) => ({ ...it }));
  for (const d of deltas) {
    if (!d) continue;
    if (d.type === 'tool' && d.toolCallId) {
      if (out.some((i) => i.type === 'subagent' && i.subagentId === d.toolCallId)) continue;
      const existing = out.find((i) => i.type === 'tool' && i.toolCallId === d.toolCallId);
      if (existing) {
        if (d.title) existing.title = d.title;
        if (d.kind) existing.kind = d.kind;
        if (d.status) existing.status = d.status;
        if (d.detail) existing.detail = d.detail;
        if (d.rawObj) existing.rawObj = d.rawObj;
        if (d.uiCard) existing.uiCard = d.uiCard;
      } else {
        out.push({ ...d });
      }
    } else if (d.type === 'subagent' && d.subagentId) {
      const existing = out.find((i) => i.type === 'subagent' && i.subagentId === d.subagentId);
      if (existing) {
        Object.assign(existing, d);
      } else {
        const toolIdx = out.findIndex((i) => i.type === 'tool' && i.toolCallId === d.subagentId);
        if (toolIdx >= 0) out.splice(toolIdx, 1, { ...d });
        else out.push({ ...d });
      }
    } else if (d.type === 'user') {
      const last = out[out.length - 1];
      if (!last || last.type !== 'user' || String(last.body || '').trim() !== String(d.body || '').trim()) {
        out.push({ ...d });
      }
    } else if (d.type === 'agent') {
      const last = out[out.length - 1];
      if (last && last.type === 'agent') {
        if (d.thought && !String(last.thought || '').endsWith(d.thought)) last.thought = (last.thought || '') + d.thought;
        if (d.body && !String(last.body || '').endsWith(d.body)) last.body = (last.body || '') + d.body;
      } else {
        out.push({ ...d });
      }
    } else if (d.type === 'permission') {
      if (!out.some((i) => i.type === 'permission' && i.requestId === d.requestId)) out.push({ ...d });
    } else if (d.type === 'elicitation') {
      const idx = out.findIndex((i) => i.type === 'elicitation' && i.requestId === d.requestId);
      if (idx >= 0) out[idx] = { ...out[idx], ...d };
      else out.push({ ...d });
    } else if (d.type === 'auth_required') {
      if (!out.some((i) => i.type === 'auth_required' && i.id === d.id)) out.push({ ...d });
    } else {
      out.push({ ...d });
    }
  }
  return out;
}

function applySessionCatalog(catalog, agentId) {
  const nextList = [];
  if (catalog && Array.isArray(catalog.sessions)) {
    state.meta = {};
    for (const s of catalog.sessions) {
      state.meta[s.session_id] = { session_id: s.session_id, pinned: Boolean(s.pinned), archived: Boolean(s.archived), title: s.title || null, cwd: s.cwd || null, updated_at: s.updated_at || 0 };
      nextList.push({ sessionId: s.session_id, title: s.title || null, cwd: s.cwd || null, updated_at: s.updated_at || 0 });
    }
    if (Array.isArray(catalog.active_turns)) {
      const activeIds = new Set();
      for (const t of catalog.active_turns) {
        if (t && t.session_id) { activeIds.add(t.session_id); setSessionActiveTurn(t.session_id, t.label || 'Working…', t.agent_id || agentId); }
      }
      for (const sid of Array.from(state.activeTurns.keys())) {
        if (!activeIds.has(sid) && !state.localPromptSessions.has(sid)) state.activeTurns.delete(sid);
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
      if (!p.resolved && !items.some((i) => i.type === 'permission' && i.requestId === p.requestId)) {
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
      tl.classList.remove('is-loading');
      tl.innerHTML = renderTimelineLoadingShimmer();
      tl.scrollTop = tl.scrollHeight;
    }
    const bar = $('rs-live-progress');
    if (bar) bar.hidden = false;
  }

  const preFetchPending = typeof snapshotPendingInteractiveIds === 'function' ? snapshotPendingInteractiveIds(s.sessionId) : null;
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
  const activeTurn = (snapshot && snapshot.active_turn) || state.activeTurns.get(s.sessionId) || null;
  const snapItems = (snapshot && Array.isArray(snapshot.items))
    ? snapshot.items.map(snapshotItemToTimelineItem).filter(Boolean)
    : [];
  const baseItems = snapItems.length ? snapItems : cachedItemsSnapshot;
  const cachedEphemerals = snapItems.length
    ? cachedItemsSnapshot.filter((it) => it && (
      it.type === 'divider'
      || it.type === 'subagent'
      || (it.type === 'auth_required' && !it.resolved)
    ))
    : [];
  const pruned = (snapshot && typeof hydratePendingInteractiveFromSnapshot === 'function')
    ? hydratePendingInteractiveFromSnapshot(s.sessionId, snapshot, preFetchPending) : null;
  const cleanBase = typeof filterPrunedInteractiveItems === 'function' ? filterPrunedInteractiveItems(baseItems, pruned) : baseItems;
  let merged = appendLiveDeltaItems(cleanBase, cachedEphemerals.concat(liveDeltas));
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
  if (activeTurn) {
    setSessionActiveTurn(s.sessionId, activeTurn.label || 'Working…', state.activeAgentId);
    setLiveActivity(activeTurn.label || 'Working…');
  } else {
    const bar = $('rs-live-progress');
    if (bar && !state.isGenerating) bar.hidden = true;
    syncActiveTurns();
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
}

async function startNewSession(targetCwd) {
  if (pttState.active) stopPtt(true);
  saveCurrentDraft();
  saveSessionCache();
  ttsStop();
  state.silentSnapshotPending = false;
  const seq = ++state.loadSeq;
  const ws = state.ws;
  state.isReplaying = false;
  state.replayBuffer = null;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  const nextCwd = (typeof targetCwd === 'string' && targetCwd.trim()) ? targetCwd.trim() : state.cwd;
  state.cwd = nextCwd;
  updateTopbarCwd();
  setLiveActivity(null);
  const newParams = { cwd: state.cwd, mcpServers: DEFAULT_MCP };
  if (typeof prefs !== 'undefined' && prefs.conciseMode && typeof CONCISE_MODE_SYSTEM_PROMPT === 'string') {
    newParams._meta = { redstart: { systemPromptAppend: CONCISE_MODE_SYSTEM_PROMPT } };
  }
  const res = await rpcCall('session/new', newParams);
  if (seq !== state.loadSeq || state.ws !== ws) return;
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
  renderTimeline(true);
  refreshInspector();
}

function isTerminalToolStatus(status) {
  const s = String(status || '').toLowerCase();
  return s === 'completed' || s === 'failed' || s === 'error' || s === 'cancelled' || s === 'canceled';
}

function silentSnapshotSignature(items) {
  return items.map((it) => {
    if (!it) return '';
    const key = it.toolCallId || it.subagentId || it.requestId || it.elicitationId || '';
    const blen = typeof it.body === 'string' ? it.body.length : 0;
    const tlen = typeof it.thought === 'string' ? it.thought.length : 0;
    const dlen = typeof it.detail === 'string' ? it.detail.length : 0;
    const slen = typeof it.summary === 'string' ? it.summary.length : 0;
    const mlen = typeof it.message === 'string' ? it.message.length : 0;
    return `${it.type || ''}:${key}:${it.status || ''}:${blen}:${tlen}:${dlen}:${slen}:${mlen}:${it.resolved ? 1 : 0}:${it.label || ''}`;
  }).join('|');
}

function isInteractiveItem(it) {
  return Boolean(it && (it.type === 'permission' || it.type === 'elicitation' || it.type === 'auth_required'));
}

function shouldApplySilentSnapshotItems(current, next) {
  const curList = Array.isArray(current) ? current.filter((it) => !isInteractiveItem(it)) : [];
  const nxtList = Array.isArray(next) ? next.filter((it) => !isInteractiveItem(it)) : [];
  if (!nxtList.length) return false;
  if (!curList.length) return true;
  if (nxtList.length > curList.length) return true;
  if (nxtList.length < curList.length) return false;
  for (let i = 0; i < curList.length; i += 1) {
    const cur = curList[i];
    const nxt = nxtList[i];
    if (!cur || !nxt || cur.type !== nxt.type) continue;
    if (cur.type === 'user' || cur.type === 'agent') {
      if ((nxt.body || '').length < (cur.body || '').length) return false;
      if ((nxt.thought || '').length < (cur.thought || '').length) return false;
    } else if (cur.type === 'tool' && cur.toolCallId === nxt.toolCallId) {
      if ((nxt.detail || '').length < (cur.detail || '').length) return false;
      if (isTerminalToolStatus(cur.status) && !isTerminalToolStatus(nxt.status)) return false;
    }
  }
  if (silentSnapshotSignature(nxtList) !== silentSnapshotSignature(curList)) return true;
  return typeof hasDroppedUnresolvedInteractive === 'function' && hasDroppedUnresolvedInteractive(current, next);
}

async function refreshCurrentSessionSnapshotSilently() {
  if (!state.sessionId || state.isReplaying) return;
  if (state.silentSnapshotInFlight) {
    state.silentSnapshotPending = true;
    return;
  }
  const sid = state.sessionId;
  const seq = state.loadSeq;
  const agentId = state.activeAgentId || '';
  state.silentSnapshotInFlight = true;
  state.silentSnapshotPending = false;
  try {
    const q = agentId ? `?agent=${encodeURIComponent(agentId)}` : '';
    const preFetchPending = typeof snapshotPendingInteractiveIds === 'function' ? snapshotPendingInteractiveIds(sid) : null;
    const snapshot = await apiGet(`/api/sessions/${encodeURIComponent(sid)}/snapshot${q}`);
    if (!snapshot || state.sessionId !== sid || state.loadSeq !== seq || state.isReplaying) return;
    const pruned = typeof hydratePendingInteractiveFromSnapshot === 'function'
      ? hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchPending) : null;
    const snapItems = Array.isArray(snapshot.items)
      ? snapshot.items.map(snapshotItemToTimelineItem).filter(Boolean)
      : [];
    const ephemerals = state.items.filter((it) => it && (
      it.type === 'divider'
      || it.type === 'subagent'
      || (it.type === 'auth_required' && !it.resolved)
    ));
    let merged = appendLiveDeltaItems(snapItems, ephemerals);
    merged = attachPendingPermissions(merged, sid);
    if (typeof attachPendingElicitations === 'function') {
      merged = attachPendingElicitations(merged, sid);
    }
    let changed = false;
    if (shouldApplySilentSnapshotItems(state.items, merged)) {
      state.items = merged;
      changed = true;
    } else if (state.items.length) {
      const baseCur = typeof filterPrunedInteractiveItems === 'function' ? filterPrunedInteractiveItems(state.items, pruned) : state.items.slice();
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
    if (snapshot.active_turn) {
      setSessionActiveTurn(sid, snapshot.active_turn.label || 'Working…', snapshot.active_turn.agent_id || state.activeAgentId);
      setLiveActivity(snapshot.active_turn.label || 'Working…');
    } else if (!state.localPromptSessions.has(sid)) {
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
      if (state.sessionId && !state.isReplaying) refreshCurrentSessionSnapshotSilently();
    }
  }
}
