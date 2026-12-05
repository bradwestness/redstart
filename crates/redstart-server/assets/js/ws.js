function extractToolUpdatePayload(u) {
  const detail = extractToolDetail(u);
  const rawObj = (u.rawInput && typeof u.rawInput === 'object' && Object.keys(u.rawInput).length)
    ? u.rawInput
    : ((u.rawOutput && typeof u.rawOutput === 'object' && Object.keys(u.rawOutput).length) ? u.rawOutput : null);
  const uiCard = (u._meta && u._meta.redstart && u._meta.redstart.toolCard) || null;
  const planFromTool = (uiCard && uiCard.cardType === 'checklist' && uiCard.steps && uiCard.steps.length)
    ? uiCard.steps.map((s) => ({ title: s.content, status: s.status })) : extractPlanStepsFromObj(rawObj);
  const hideChecklist = Boolean((uiCard && uiCard.hideFromTimeline) || isChecklistToolTitle(u.title));
  return { detail, rawObj, uiCard, planFromTool, hideChecklist };
}

function handleWsMessage(raw) {
  let msg;
  try { msg = JSON.parse(raw); } catch { return; }
  if (!msg.method && msg.id != null) {
    const pending = state.pendingRpc.get(msg.id);
    if (pending) {
      state.pendingRpc.delete(msg.id);
      if (typeof applyUsageFromResult === 'function') applyUsageFromResult(msg.result);
      if (msg.error) pending.reject(new Error(formatRpcErrorMessage(msg.error)));
      else pending.resolve(msg.result);
    } else if (msg.result) {
      if (typeof applyUsageFromResult === 'function') applyUsageFromResult(msg.result);
      if (msg.result.stopReason && msg.result.stopReason !== 'queued' && msg.result.stopReason !== 'steered') {
        const explicitSid = msg.result.sessionId || null;
        if (explicitSid) {
          finishTurnForSession(explicitSid, msg.result.stopReason);
        } else if (state.sessionId && !state.localPromptSessions.has(state.sessionId) && state.activeTurns.size <= 1) {
          finishTurnForSession(state.sessionId, msg.result.stopReason);
        } else {
          syncActiveTurns();
          refreshSessions();
          refreshInspector();
        }
      }
    }
    return;
  }
  if (msg.method === 'account/rateLimits/updated' && msg.params && typeof applyUsageUpdate === 'function') {
    const target = (msg.params.rateLimits && (msg.params.rateLimits.primary || msg.params.rateLimits)) || msg.params;
    applyUsageUpdate({ _rateLimit: target });
    return;
  }
  if (msg.method === 'redstart/phone_action' && msg.params) {
    const action = msg.params.action;
    if (action === 'notify') {
      notifyBrowserAttention(msg.params.title || 'Redstart', msg.params.body || '', msg.params.sessionId || null);
      refreshSessions();
      const dlg = $('rs-schedules-dialog');
      if (dlg && dlg.open) refreshSchedules();
    } else if (action === 'turn_finished') {
      finishTurnForSession(msg.params.sessionId || null, msg.params.stopReason);
    } else if (action === 'active_turns_changed') {
      syncActiveTurns();
      const targetSid = msg.params.sessionId || null;
      if (targetSid && targetSid === state.sessionId && !state.localPromptSessions.has(targetSid)
        && typeof refreshCurrentSessionSnapshotSilently === 'function') {
        refreshCurrentSessionSnapshotSilently();
      }
    } else if (action === 'refresh_sessions') {
      refreshSessions();
      syncActiveTurns();
    } else if (action === 'refresh_schedules') {
      const dlg = $('rs-schedules-dialog');
      if (dlg && dlg.open) refreshSchedules();
    } else if (action === 'refresh_queue') {
      const targetSid = msg.params.sessionId || state.sessionId;
      if (targetSid && targetSid === state.sessionId && typeof fetchSessionQueue === 'function') {
        fetchSessionQueue(targetSid);
      } else if (targetSid) {
        state.promptQueues.delete(targetSid);
      }
    } else if (action === 'queued_dispatched') {
      if (typeof handleQueuedDispatchedAction === 'function') handleQueuedDispatchedAction(msg.params);
    } else if (action === 'steer_failed') {
      if (typeof handleSteerFailedAction === 'function') handleSteerFailedAction(msg.params);
    } else if (action === 'refresh_state') {
      apiGet('/api/state')
        .then((st) => {
          if (st && st.busy_send_mode && typeof applyBusySendModeFromServer === 'function') {
            applyBusySendModeFromServer(st.busy_send_mode);
          }
        })
        .catch(() => {});
    } else if (typeof handlePhoneBridgeAction === 'function') {
      handlePhoneBridgeAction(msg.params);
    }
    return;
  }
  if (typeof handleElicitationMessage === 'function' && handleElicitationMessage(msg)) {
    return;
  }
  if (msg.method === 'session/request_permission') {
    const tc = msg.params && msg.params.toolCall;
    const questions = (tc && tc._meta && Array.isArray(tc._meta.qwenQuestions) && tc._meta.qwenQuestions)
      || (tc && tc.rawInput && Array.isArray(tc.rawInput.questions) && tc.rawInput.questions)
      || [];
    const permTitle = (tc && tc.title) || 'Approve tool?';
    const permSid = (msg.params && msg.params.sessionId) || state.sessionId;
    const permItem = { type: 'permission', sessionId: permSid, requestId: msg.id, title: permTitle, options: (msg.params && msg.params.options) || [], questions };
    if (permSid) {
      const list = state.pendingPermissions.get(permSid) || [];
      if (!list.some((p) => p.requestId === permItem.requestId)) {
        list.push(permItem);
        state.pendingPermissions.set(permSid, list);
      }
      setSessionActiveTurn(permSid, 'Waiting for input…', state.activeAgentId);
    }
    const permSessionTitle = typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(permSid) : '';
    const permHeading = permSessionTitle ? `Action needed · ${permSessionTitle}` : 'Redstart · Needs your input';
    notifyBrowserAttention(permHeading, permTitle, permSid, { kind: 'attention' });
    if (!permSid || permSid === state.sessionId) {
      const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
      targetItems.push(permItem);
      if (!state.isReplaying) setLiveActivity('Waiting for input…');
      if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
      scheduleRenderTimeline();
    }
    return;
  }
  if (msg.method === 'session/update' && msg.params) {
    const sid = msg.params.sessionId;
    const u = msg.params.update || {};
    const kind = u.sessionUpdate;
    if ((kind === 'tool_call' || kind === 'tool_call_update') && isAskQuestionTitle(u.title) && (!u.status || u.status === 'in_progress' || u.status === 'pending')) {
      const qPreview = u.rawInput && Array.isArray(u.rawInput.questions) && u.rawInput.questions[0] ? u.rawInput.questions[0].question : 'Agent asked a question.';
      const qSid = sid || state.sessionId;
      const qSessionTitle = typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(qSid) : '';
      const qHeading = qSessionTitle ? `Action needed · ${qSessionTitle}` : 'Redstart · Needs your answer';
      notifyBrowserAttention(qHeading, qPreview, qSid, { kind: 'attention' });
    }
    if (kind === '_redstart_queue_update' && Array.isArray(u.items)) { if (typeof applyPushQueueUpdate === 'function') applyPushQueueUpdate(sid, u.items); return; }
    if ((kind === '_redstart_compaction_update' || kind === 'session_compaction' || kind === 'compaction') && typeof handleCompactionUpdate === 'function') { handleCompactionUpdate(sid, u); return; }
    if ((kind === '_redstart_subagent_update' || kind === 'subagent_update') && typeof handleSubagentUpdate === 'function') { handleSubagentUpdate(sid, u); return; }
    if (kind === '_redstart_auth_required' && typeof handleAuthRequiredUpdate === 'function') { handleAuthRequiredUpdate(u); return; }
    if (kind === '_redstart_interactive_resolved' && typeof handleInteractiveResolvedUpdate === 'function') { handleInteractiveResolvedUpdate(sid, u); return; }
    if (kind === 'session_info_update' && u.title) {
      if (!state.sessionId || sid === state.sessionId) {
        $('rs-session-title').textContent = u.title;
      }
      if (!state.isReplaying) {
        upsertLocalSession(sid, { title: u.title }, false);
      } else {
        const found = state.sessions.find((s) => s.sessionId === sid);
        if (found) found.title = u.title;
      }
      if (typeof syncTabStatus === 'function') syncTabStatus();
      return;
    }
    const isBackground = Boolean(sid && sid !== state.sessionId);
    if (sid && (state.loadingSessions.get(sid) || 0) > 0 && (isBackground || !state.isReplaying)) {
      return;
    }
    if (isBackground) {
      const bgCache = state.sessionCache.get(sid) || null;
      if (kind === 'user_message_chunk' && u.content && u.content.text) {
        if (bgCache) {
          bgCache.planSteps = [];
          const last = bgCache.items[bgCache.items.length - 1];
          if (last && last.type === 'user') {
            if (String(last.body || '').trim() !== u.content.text.trim()) last.body += u.content.text;
          } else {
            bgCache.items.push({ type: 'user', body: u.content.text });
          }
        }
      } else if (kind === 'agent_message_chunk' && u.content && u.content.text) {
        setSessionActiveTurn(sid, 'Responding…', state.activeAgentId);
        if (bgCache) {
          const last = bgCache.items[bgCache.items.length - 1];
          if (last && last.type === 'agent') last.body += u.content.text;
          else bgCache.items.push({ type: 'agent', thought: '', body: u.content.text });
        }
      } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
        setSessionActiveTurn(sid, 'Thinking…', state.activeAgentId);
        if (bgCache) {
          const last = bgCache.items[bgCache.items.length - 1];
          if (last && last.type === 'agent') last.thought += u.content.text;
          else bgCache.items.push({ type: 'agent', thought: u.content.text, body: '' });
        }
      } else if (kind === 'plan' && Array.isArray(u.entries) && bgCache) {
        const parsedPlan = extractPlanStepsFromObj({ entries: u.entries });
        if (parsedPlan) bgCache.planSteps = parsedPlan;
      } else if (kind === 'tool_call' || kind === 'tool_call_update') {
        const { detail, rawObj, uiCard, planFromTool, hideChecklist } = extractToolUpdatePayload(u);
        if (kind === 'tool_call_update' && !u.status && !u.title && !u.kind && !detail && !rawObj) return;
        const bgExisting = bgCache ? bgCache.items.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId) : null;
        if (u.status || u.title) {
          const st = (u.status || 'in_progress').toLowerCase();
          const titleHint = u.title || (bgExisting && bgExisting.title) || 'tool';
          setSessionActiveTurn(sid, (st === 'completed' || st === 'failed' || st === 'error') ? 'Working…' : `Running ${String(titleHint).slice(0, 32)}…`, state.activeAgentId);
        }
        if (planFromTool && bgCache) {
          bgCache.planSteps = planFromTool;
        }
        if (hideChecklist || (uiCard && uiCard.hideFromTimeline)) return;
        if (bgCache && bgCache.items.some((i) => i.type === 'subagent' && i.subagentId === u.toolCallId)) return;
        if (bgCache) {
          if (bgExisting) Object.assign(bgExisting, { ...(u.title ? { title: u.title } : {}), ...(u.kind ? { kind: u.kind } : {}), ...(u.status ? { status: u.status } : {}), ...(detail ? { detail } : {}), ...(rawObj ? { rawObj } : {}), ...(uiCard ? { uiCard } : {}) });
          else bgCache.items.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj, uiCard });
        }
      }
      return;
    }
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    if (kind === 'user_message_chunk' && u.content && u.content.text) {
      const last = targetItems[targetItems.length - 1];
      if (last && last.type === 'user') {
        if (!state.isReplaying && String(last.body || '').trim() === u.content.text.trim()) return;
        last.body += u.content.text;
      } else {
        if (state.isReplaying) state.replayPlanSteps = null;
        else { state.planSteps = []; state.planVisibleOverride = null; renderPlanBar(); }
        targetItems.push({ type: 'user', body: u.content.text });
        noteUnseenUpdate();
      }
      scheduleRenderTimeline();
    } else if (kind === 'agent_message_chunk') {
      if (u._meta && u._meta.usage && typeof applyUsageUpdate === 'function') {
        applyUsageUpdate({ ...u._meta.usage, _meta: u._meta });
      }
      if (u.content && u.content.text) {
        if (!state.isReplaying) {
          setLiveActivity('Responding…');
          if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Responding…', state.activeAgentId);
          ttsFeedDelta(u.content.text);
        }
        const last = targetItems[targetItems.length - 1];
        if (last && last.type === 'agent') last.body += u.content.text;
        else { targetItems.push({ type: 'agent', thought: '', body: u.content.text }); noteUnseenUpdate(); }
        scheduleRenderTimeline();
      }
    } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
      if (!state.isReplaying) {
        setLiveActivity('Thinking…');
        if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Thinking…', state.activeAgentId);
      }
      const last = targetItems[targetItems.length - 1];
      if (last && last.type === 'agent') last.thought += u.content.text;
      else { targetItems.push({ type: 'agent', thought: u.content.text, body: '' }); noteUnseenUpdate(); }
      scheduleRenderTimeline();
    } else if (kind === 'plan' && Array.isArray(u.entries)) {
      const parsedPlan = extractPlanStepsFromObj({ entries: u.entries });
      if (parsedPlan) {
        if (state.isReplaying) state.replayPlanSteps = parsedPlan;
        else applyPlanSteps(parsedPlan);
      }
    } else if (kind === 'tool_call' || kind === 'tool_call_update') {
      const { detail, rawObj, uiCard, planFromTool, hideChecklist } = extractToolUpdatePayload(u);
      if (kind === 'tool_call_update' && !u.status && !u.title && !u.kind && !detail && !rawObj) return;
      if (planFromTool) {
        if (state.isReplaying) state.replayPlanSteps = planFromTool;
        else applyPlanSteps(planFromTool);
      }
      if (hideChecklist || (uiCard && uiCard.hideFromTimeline)) {
        if (!state.isReplaying && planFromTool) setLiveActivity('Working…');
        return;
      }
      if (targetItems.some((i) => i.type === 'subagent' && i.subagentId === u.toolCallId)) return;
      const existing = targetItems.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
      if (!state.isReplaying && (u.status || u.title)) {
        const st = (u.status || 'in_progress').toLowerCase();
        const label = (st === 'completed' || st === 'failed' || st === 'error') ? 'Working…' : `Running ${String(u.title || (existing && existing.title) || 'tool').slice(0, 32)}…`;
        setLiveActivity(label);
        if (state.sessionId) setSessionActiveTurn(state.sessionId, label, state.activeAgentId);
      }
      if (existing) {
        Object.assign(existing, { ...(u.title ? { title: u.title } : {}), ...(u.kind ? { kind: u.kind } : {}), ...(u.status ? { status: u.status } : {}), ...(detail ? { detail } : {}), ...(rawObj ? { rawObj } : {}), ...(uiCard ? { uiCard } : {}) });
      } else {
        targetItems.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj, uiCard });
        noteUnseenUpdate();
      }
      scheduleRenderTimeline();
    } else if (kind === 'usage_update') {
      if (typeof applyUsageUpdate === 'function') applyUsageUpdate(u);
    } else if (kind === 'config_option_update' && Array.isArray(u.configOptions)) {
      const normalizedCfg = u.configOptions.map(normalizeConfigOption).filter(Boolean);
      if (state.isReplaying) {
        state.replayConfigOptions = normalizedCfg;
      } else {
        state.configOptions = normalizedCfg;
        renderConfigOptions();
      }
    } else if (kind === 'current_mode_update' && (u.currentModeId || u.modeId)) {
      applyCurrentModeUpdate(u.currentModeId || u.modeId);
    } else if (kind === 'available_commands_update' && Array.isArray(u.availableCommands)) {
      state.slashCommands = u.availableCommands.map((c) => ({
        name: String(c.name || '').startsWith('/') ? String(c.name) : `/${c.name || ''}`,
        description: c.description || '',
      })).filter((c) => c.name.length > 1);
      renderSlashPopup();
    }
  }
}

async function connectAgent(agentId) {
  if (typeof stopPtt === 'function' && pttState.active) stopPtt(true);
  saveCurrentDraft();
  saveSessionCache();
  if (typeof ttsStop === 'function') ttsStop();
  state.silentSnapshotPending = false;
  ++state.loadSeq;
  state.loadingSessions.clear();
  state.replayBuffer = null;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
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
  state.replayUsage = null;
  state.agentTier = null;
  state.usagePopoverOpen = false;
  state.isReplaying = false;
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
  syncActiveTurns();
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
  ws.onclose = () => {
    if (state.ws !== ws) return;
    state.loadingSessions.clear();
    rejectPendingRpcs('Disconnected');
    setLiveActivity(null);
    $('rs-conn-status').textContent = 'Paused';
    $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
    $('rs-continue-banner').hidden = false;
  };
  ws.onopen = async () => {
    if (state.ws !== ws) return;
    $('rs-continue-banner').hidden = true;
    try {
      const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true, elicitation: { form: {}, url: {} } }, clientInfo: { name: 'redstart-web', version: '0.1.0' }, _meta: { redstart: { supportedCanonicalVersions: [1] } } });
      if (state.ws !== ws) return;
      if (typeof applyAuthCapabilitiesFromInit === 'function') applyAuthCapabilitiesFromInit(init);
      const info = init.agentInfo || {};
      $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
      await Promise.all([refreshSessions(), syncActiveTurns()]);
      if (state.ws !== ws) return;
      const preferred = pickPreferredSession(agentId);
      if (preferred) await selectSession(preferred, true);
      else await startNewSession();
    } catch (e) {
      if (state.ws !== ws) return;
      renderTimeline();
      $('rs-conn-status').textContent = `Error: ${e.message}`;
    }
  };
}

async function ensureSessionConnectedForSend() {
  $('rs-continue-banner').hidden = true;
  if (state.ws && state.ws.readyState === WebSocket.OPEN && state.sessionId) {
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: state.sessionId, active_cwd: state.cwd });
    return true;
  }
  const targetAgent = state.activeAgentId;
  const targetSessionId = state.sessionId;
  const targetCwd = state.cwd;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (ok) => { if (!settled) { settled = true; resolve(ok); } };
    rejectPendingRpcs('Reconnecting');
    state.loadingSessions.clear();
    if (state.ws) { try { state.ws.close(); } catch {} }
    const ws = new WebSocket(wsUrlForAgent(targetAgent));
    state.ws = ws;
    ws.onmessage = (ev) => { if (state.ws === ws) handleWsMessage(ev.data); };
    ws.onclose = () => {
      finish(false);
      if (state.ws !== ws) return;
      state.loadingSessions.clear();
      rejectPendingRpcs('Disconnected');
      setLiveActivity(null);
      $('rs-conn-status').textContent = 'Paused';
      $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
      $('rs-continue-banner').hidden = false;
    };
    ws.onerror = () => finish(false);
    ws.onopen = async () => {
      if (state.ws !== ws) { finish(false); return; }
      $('rs-continue-banner').hidden = true;
      try {
        const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true, elicitation: { form: {}, url: {} } }, clientInfo: { name: 'redstart-web', version: '0.1.0' }, _meta: { redstart: { supportedCanonicalVersions: [1] } } });
        if (state.ws !== ws) { finish(false); return; }
        if (typeof applyAuthCapabilitiesFromInit === 'function') applyAuthCapabilitiesFromInit(init);
        const info = init.agentInfo || {};
        $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
        await refreshSessions();
        if (state.ws !== ws) { finish(false); return; }
        if (targetSessionId) {
          const match = state.sessions.find((s) => s.sessionId === targetSessionId);
          if (!match) { finish(false); return; }
          await selectSession(match, true);
        } else {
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
