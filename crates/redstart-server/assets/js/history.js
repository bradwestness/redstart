function isConfigOptionAvailable(opt) {
  if (!opt || typeof opt !== 'object') return false;
  if (!opt._meta || typeof opt._meta !== 'object') return true;
  return !Object.values(opt._meta).some((v) => v && typeof v === 'object' && v.available === false);
}

function showTransientNotice(msg, ms = 3500) {
  const pill = $('rs-activity-pill');
  if (!pill || !msg) return;
  pill.textContent = msg;
  pill.hidden = false;
  setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, ms);
}

async function fetchMergedAgentSessions(agentId) {
  const calls = [rpcCall('session/list', {}).catch(() => ({ sessions: [] }))];
  if (canonicalAgentBrand(agentId) === 'qwen' && state.cwd && state.cwd !== '.') {
    calls.push(rpcCall('session/list', { cwd: state.cwd }).catch(() => ({ sessions: [] })));
  }
  const results = await Promise.all(calls);
  const seen = new Set();
  const out = [];
  for (const res of results) {
    for (const raw of ((res && res.sessions) || [])) {
      const s = normalizeSession(raw);
      if (s && !seen.has(s.sessionId)) { seen.add(s.sessionId); out.push(s); }
    }
  }
  return out;
}

function extractConfigOptions(res) {
  if (!res) return [];
  if (Array.isArray(res.configOptions) && res.configOptions.length) {
    return res.configOptions.filter(isConfigOptionAvailable);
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

function sameOrExtendedAgent(baseItem, extraItem) {
  if (!baseItem || !extraItem || baseItem.type !== 'agent' || extraItem.type !== 'agent') return false;
  const bb = String(baseItem.body || '').trim();
  const eb = String(extraItem.body || '').trim();
  const bt = String(baseItem.thought || '').trim();
  const et = String(extraItem.thought || '').trim();
  if (bb && eb && (eb.startsWith(bb) || bb.startsWith(eb))) return true;
  if (!bb && bt && et && (et.startsWith(bt) || bt.startsWith(et))) return true;
  return false;
}

function mergeAgentInPlace(target, incoming) {
  const tb = String(target.body || '');
  const ib = String(incoming.body || '');
  const tt = String(target.thought || '');
  const it = String(incoming.thought || '');
  if (ib.length > tb.length) target.body = ib;
  if (it.length > tt.length) target.thought = it;
}

function mergeTailItems(base, extra) {
  if (!Array.isArray(extra) || !extra.length) return base;
  if (!base.length) return extra.map((it) => ({ ...it }));
  const merged = base.map((it) => ({ ...it }));
  const existingToolIds = new Set();
  const extraToolsById = new Map();
  for (const p of extra) {
    if (p.type === 'tool' && p.toolCallId) extraToolsById.set(p.toolCallId, p);
  }
  for (const item of merged) {
    if (item.type === 'tool' && item.toolCallId) {
      existingToolIds.add(item.toolCallId);
      if (extraToolsById.has(item.toolCallId)) {
        const p = extraToolsById.get(item.toolCallId);
        if (!isTerminalToolStatus(item.status) && isTerminalToolStatus(p.status)) {
          item.status = p.status;
        }
        if ((!item.detail || (p.detail && p.detail.length > item.detail.length)) && p.detail) item.detail = p.detail;
        if (!item.rawObj && p.rawObj) item.rawObj = p.rawObj;
      }
    }
  }
  // Suffix alignment against the trailing window of `merged` avoids false matches on
  // earlier repeated short messages like "ok" / "yes" / "continue".
  const tailStart = Math.max(0, merged.length - 6);
  let anchorExtraIdx = -1;
  let anchorBaseIdx = -1;
  for (let b = merged.length - 1; b >= tailStart; b -= 1) {
    const bk = itemMatchKey(merged[b]);
    for (let e = extra.length - 1; e >= 0; e -= 1) {
      const ek = itemMatchKey(extra[e]);
      if ((bk && bk === ek) || sameOrExtendedAgent(merged[b], extra[e])) {
        anchorBaseIdx = b;
        anchorExtraIdx = e;
        break;
      }
    }
    if (anchorExtraIdx >= 0) break;
  }
  if (anchorExtraIdx >= 0) {
    if (merged[anchorBaseIdx].type === 'agent' && extra[anchorExtraIdx].type === 'agent') {
      mergeAgentInPlace(merged[anchorBaseIdx], extra[anchorExtraIdx]);
    }
    if (anchorExtraIdx < extra.length - 1) {
      for (const p of extra.slice(anchorExtraIdx + 1)) {
        if (p.type === 'tool' && p.toolCallId && existingToolIds.has(p.toolCallId)) continue;
        merged.push({ ...p });
        if (p.type === 'tool' && p.toolCallId) existingToolIds.add(p.toolCallId);
      }
    }
  } else if (extra.length > merged.length) {
    for (const p of extra.slice(merged.length)) {
      if (p.type === 'tool' && p.toolCallId && existingToolIds.has(p.toolCallId)) continue;
      merged.push({ ...p });
      if (p.type === 'tool' && p.toolCallId) existingToolIds.add(p.toolCallId);
    }
  }
  return merged;
}

function appendLiveDeltaItems(base, deltas) {
  if (!Array.isArray(deltas) || !deltas.length) return base;
  const out = base.map((it) => ({ ...it }));
  for (const d of deltas) {
    if (!d) continue;
    if (d.type === 'tool' && d.toolCallId) {
      const existing = out.find((i) => i.type === 'tool' && i.toolCallId === d.toolCallId);
      if (existing) {
        if (d.title) existing.title = d.title;
        if (d.kind) existing.kind = d.kind;
        if (d.status) existing.status = d.status;
        if (d.detail) existing.detail = d.detail;
        if (d.rawObj) existing.rawObj = d.rawObj;
      } else {
        out.push({ ...d });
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
    } else {
      out.push({ ...d });
    }
  }
  return out;
}

function reconcileSessionHistory(replayedItems, persistedHistory, cachedItems = [], shortCircuited = false, forceHasActiveTurn = false, sessionId = null) {
  const persistedRaw = (persistedHistory && Array.isArray(persistedHistory.items)) ? persistedHistory.items : [];
  const persistedItems = persistedRaw.map(persistedEventToTimelineItem).filter(Boolean);
  const hasActiveTurn = Boolean(forceHasActiveTurn || (persistedHistory && persistedHistory.active_turn));

  let merged;
  if (shortCircuited) {
    const base = persistedItems.length
      ? mergeTailItems(persistedItems, cachedItems)
      : cachedItems.map((it) => ({ ...it }));
    merged = appendLiveDeltaItems(base, replayedItems);
  } else if (replayedItems.length) {
    merged = replayedItems.slice();
    merged = mergeTailItems(merged, persistedItems);
    merged = mergeTailItems(merged, cachedItems);
  } else if (persistedItems.length) {
    merged = mergeTailItems(persistedItems, cachedItems);
  } else {
    merged = cachedItems.map((it) => ({ ...it }));
  }

  const pendingPerms = sessionId && state.pendingPermissions.get(sessionId);
  if (Array.isArray(pendingPerms) && pendingPerms.length) {
    for (const p of pendingPerms) {
      if (!p.resolved && !merged.some((i) => i.type === 'permission' && i.requestId === p.requestId)) {
        merged.push(p);
      }
    }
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
  $('rs-session-title').textContent = s.title || s.sessionId.slice(0, 12);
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

  const historyPromise = apiGet(`/api/sessions/${encodeURIComponent(s.sessionId)}/history`).catch(() => null);
  let loadRes = null;
  if (!knownActiveTurn) {
    state.loadingSessions.set(s.sessionId, (state.loadingSessions.get(s.sessionId) || 0) + 1);
    try {
      loadRes = await rpcCall('session/load', { sessionId: s.sessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
    } catch (_) {
      // If the ACP agent cannot replay this session, fall back cleanly to persisted SQLite history.
    } finally {
      const rem = (state.loadingSessions.get(s.sessionId) || 1) - 1;
      if (rem > 0) state.loadingSessions.set(s.sessionId, rem);
      else state.loadingSessions.delete(s.sessionId);
    }
  } else {
    loadRes = { _redstartActiveTurn: true };
  }
  if (seq !== state.loadSeq || state.ws !== ws) return;
  const persisted = await historyPromise;
  if (seq !== state.loadSeq || state.ws !== ws) return;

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
  state.items = reconcileSessionHistory(replayed, persisted, cachedItemsSnapshot, shortCircuited, Boolean(activeTurn), s.sessionId);
  let persistedPlan = null;
  if (persisted && persisted.plan_json) {
    try {
      persistedPlan = extractPlanStepsFromObj(JSON.parse(persisted.plan_json));
    } catch {
      persistedPlan = null;
    }
  }
  state.planSteps = reconcilePlanSteps(replayedPlan, persistedPlan, Boolean(activeTurn));
  if (state.replayUsage) {
    state.usage = state.replayUsage;
    state.replayUsage = null;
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
  renderPlanBar();
  renderTimeline(!cached);
  saveSessionCache();
  refreshInspector();
}

async function startNewSession(targetCwd) {
  saveCurrentDraft();
  saveSessionCache();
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
  const res = await rpcCall('session/new', { cwd: state.cwd, mcpServers: DEFAULT_MCP });
  if (seq !== state.loadSeq || state.ws !== ws) return;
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
