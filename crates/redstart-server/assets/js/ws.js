function handleWsMessage(raw) {
  let msg;
  try { msg = JSON.parse(raw); } catch { return; }
  if (!msg.method && msg.id != null) {
    const pending = state.pendingRpc.get(msg.id);
    if (pending) {
      state.pendingRpc.delete(msg.id);
      if (msg.error) pending.reject(new Error(msg.error.message || JSON.stringify(msg.error)));
      else pending.resolve(msg.result);
    } else if (msg.result && msg.result.stopReason) {
      const stoppedSid = msg.result.sessionId || state.sessionId;
      if (stoppedSid) clearSessionActiveTurn(stoppedSid);
      if (!stoppedSid || stoppedSid === state.sessionId) {
        ttsFlush();
        if (state.planSteps && state.planSteps.length && typeof finalizePlanSteps === 'function') {
          state.planSteps = finalizePlanSteps(state.planSteps, msg.result.stopReason);
        }
        setLiveActivity(null);
        renderPlanBar();
      }
      syncActiveTurns();
      refreshSessions();
      refreshInspector();
    }
    return;
  }
  if (msg.method === 'redstart/phone_action' && msg.params) {
    const action = msg.params.action;
    if (action === 'notify') {
      const title = msg.params.title || 'Redstart';
      const body = msg.params.body || '';
      notifyBrowserAttention(title, body, msg.params.sessionId || null);
      refreshSessions();
      const dlg = $('rs-schedules-dialog');
      if (dlg && dlg.open) refreshSchedules();
    } else if (action === 'refresh_sessions') {
      refreshSessions();
    } else if (action === 'refresh_schedules') {
      const dlg = $('rs-schedules-dialog');
      if (dlg && dlg.open) refreshSchedules();
    } else if (action === 'refresh_queue') {
      const targetSid = msg.params.sessionId || state.sessionId;
      if (targetSid && targetSid === state.sessionId && typeof fetchSessionQueue === 'function') {
        fetchSessionQueue(targetSid);
      }
    } else if (action === 'queued_dispatched') {
      const targetSid = msg.params.sessionId;
      if (targetSid && targetSid === state.sessionId) {
        const body = msg.params.text || msg.params.displayLabel || '';
        state.planSteps = [];
        state.planVisibleOverride = null;
        renderPlanBar();
        if (body) {
          state.items.push({ type: 'user', body });
          renderTimeline();
        }
        setLiveActivity('Thinking…');
        if (typeof fetchSessionQueue === 'function') fetchSessionQueue(targetSid);
      }
    } else if (action === 'refresh_state') {
      apiGet('/api/state')
        .then((st) => {
          if (st && st.busy_send_mode && typeof applyBusySendModeFromServer === 'function') {
            applyBusySendModeFromServer(st.busy_send_mode);
          }
        })
        .catch(() => {});
    }
    return;
  }
  if (msg.method === 'session/request_permission') {
    const tc = msg.params && msg.params.toolCall;
    const questions = (tc && tc._meta && Array.isArray(tc._meta.qwenQuestions) && tc._meta.qwenQuestions)
      || (tc && tc.rawInput && Array.isArray(tc.rawInput.questions) && tc.rawInput.questions)
      || [];
    const permTitle = (tc && tc.title) || 'Approve tool?';
    notifyBrowserAttention('Redstart · Needs your input', permTitle, (msg.params && msg.params.sessionId) || state.sessionId);
    setLiveActivity('Waiting for input…');
    state.items.push({ type: 'permission', requestId: msg.id, title: permTitle, options: (msg.params && msg.params.options) || [], questions });
    renderTimeline();
    return;
  }
  if (msg.method === 'session/update' && msg.params) {
    const sid = msg.params.sessionId;
    const u = msg.params.update || {};
    const kind = u.sessionUpdate;
    if ((kind === 'tool_call' || kind === 'tool_call_update') && isAskQuestionTitle(u.title) && (!u.status || u.status === 'in_progress' || u.status === 'pending')) {
      const qPreview = u.rawInput && Array.isArray(u.rawInput.questions) && u.rawInput.questions[0] ? u.rawInput.questions[0].question : 'Agent asked a question.';
      notifyBrowserAttention('Redstart · Needs your answer', qPreview, sid || state.sessionId);
    }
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
      return;
    }
    const isBackground = Boolean(state.sessionId && sid && sid !== state.sessionId);
    if (isBackground) {
      const bgCache = state.sessionCache.get(sid) || null;
      if (kind === 'agent_message_chunk' && u.content && u.content.text) {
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
        const st = (u.status || 'in_progress').toLowerCase();
        const label = (st === 'completed' || st === 'failed' || st === 'error')
          ? 'Working…'
          : `Running ${u.title ? String(u.title).slice(0, 32) : 'tool'}…`;
        setSessionActiveTurn(sid, label, state.activeAgentId);
        const rawObj = (u.rawInput && typeof u.rawInput === 'object') ? u.rawInput : ((u.rawOutput && typeof u.rawOutput === 'object') ? u.rawOutput : null);
        const planFromTool = extractPlanStepsFromObj(rawObj);
        if (planFromTool && bgCache) {
          bgCache.planSteps = planFromTool;
          if (isChecklistToolTitle(u.title)) return;
        }
        if (bgCache) {
          const detail = formatToolOutput(u.content ?? u.rawOutput ?? u.rawInput);
          const existing = bgCache.items.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
          if (existing) {
            if (u.title) existing.title = u.title;
            if (u.kind) existing.kind = u.kind;
            if (u.status) existing.status = u.status;
            if (detail) existing.detail = detail;
            if (rawObj) existing.rawObj = rawObj;
          } else {
            bgCache.items.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj });
          }
        }
      }
      return;
    }
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    if (kind === 'user_message_chunk' && u.content && u.content.text) {
      const last = targetItems[targetItems.length - 1];
      if (last && last.type === 'user') last.body += u.content.text;
      else {
        if (state.isReplaying) state.replayPlanSteps = null;
        targetItems.push({ type: 'user', body: u.content.text });
        noteUnseenUpdate();
      }
      scheduleRenderTimeline();
    } else if (kind === 'agent_message_chunk' && u.content && u.content.text) {
      if (!state.isReplaying) {
        setLiveActivity('Responding…');
        if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Responding…', state.activeAgentId);
        ttsFeedDelta(u.content.text);
      }
      const last = targetItems[targetItems.length - 1];
      if (last && last.type === 'agent') last.body += u.content.text;
      else { targetItems.push({ type: 'agent', thought: '', body: u.content.text }); noteUnseenUpdate(); }
      scheduleRenderTimeline();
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
      const detail = formatToolOutput(u.content ?? u.rawOutput ?? u.rawInput);
      const rawObj = (u.rawInput && typeof u.rawInput === 'object') ? u.rawInput : ((u.rawOutput && typeof u.rawOutput === 'object') ? u.rawOutput : null);
      const planFromTool = extractPlanStepsFromObj(rawObj);
      if (planFromTool) {
        if (state.isReplaying) state.replayPlanSteps = planFromTool;
        else applyPlanSteps(planFromTool);
        if (isChecklistToolTitle(u.title)) {
          if (!state.isReplaying) setLiveActivity('Working…');
          return;
        }
      }
      if (!state.isReplaying) {
        const st = (u.status || 'in_progress').toLowerCase();
        const label = (st === 'completed' || st === 'failed' || st === 'error')
          ? 'Working…'
          : `Running ${u.title ? String(u.title).slice(0, 32) : 'tool'}…`;
        setLiveActivity(label);
        if (state.sessionId) setSessionActiveTurn(state.sessionId, label, state.activeAgentId);
      }
      const existing = targetItems.find((i) => i.type === 'tool' && i.toolCallId === u.toolCallId);
      if (existing) {
        if (u.title) existing.title = u.title;
        if (u.kind) existing.kind = u.kind;
        if (u.status) existing.status = u.status;
        if (detail) existing.detail = detail;
        if (rawObj) existing.rawObj = rawObj;
      } else {
        targetItems.push({ type: 'tool', toolCallId: u.toolCallId, title: u.title || 'Tool call', kind: u.kind || '', status: u.status || 'in_progress', detail, rawObj });
        noteUnseenUpdate();
      }
      scheduleRenderTimeline();
    } else if (kind === 'config_option_update' && u.configOptions) {
      if (state.isReplaying) {
        state.replayConfigOptions = u.configOptions;
      } else {
        state.configOptions = u.configOptions;
        renderConfigOptions();
      }
    } else if (kind === 'available_commands_update' && Array.isArray(u.availableCommands)) {
      state.slashCommands = u.availableCommands.map((c) => ({
        name: String(c.name || '').startsWith('/') ? String(c.name) : `/${c.name || ''}`,
        description: c.description || '',
      })).filter((c) => c.name.length > 1);
      renderSlashPopup();
    }
  }
}

function rejectPendingRpcs(reason) {
  for (const [, pending] of state.pendingRpc.entries()) {
    pending.reject(new Error(reason));
  }
  state.pendingRpc.clear();
}

function canonicalAgentBrand(agentId) {
  const raw = String(agentId || '').trim().toLowerCase();
  if (!raw) return 'agy';
  if (raw.includes('qwen')) return 'qwen';
  if (raw.includes('claude')) return 'claude';
  if (raw.includes('codex')) return 'codex';
  if (raw.includes('gemini')) return 'gemini';
  if (raw.includes('opencode')) return 'opencode';
  if (raw.includes('goose')) return 'goose';
  return 'agy';
}

function applyAgentAccentTheme(agentId) {
  document.documentElement.setAttribute('data-agent', canonicalAgentBrand(agentId));
}

async function connectAgent(agentId) {
  saveCurrentDraft();
  saveSessionCache();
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
  state.isPinnedToBottom = true;
  state.unseenUpdates = 0;
  renderPlanBar();
  updateJumpLatestBtn();
  restoreDraft(null);
  state.configOptions = [];
  state.isReplaying = false;
  setLiveActivity(null);
  renderConfigOptions();
  renderSessions();
  renderTimeline();
  const expectedSid = (state.savedState && state.savedState.last_sessions_by_agent && agentId && state.savedState.last_sessions_by_agent[agentId])
    || (state.savedState && state.savedState.active_session_id)
    || null;
  const expectedCached = expectedSid ? state.sessionCache.get(expectedSid) : null;
  const tlEl = $('rs-timeline');
  if (expectedCached && tlEl) {
    state.items = expectedCached.items.map((it) => ({ ...it }));
    renderTimeline(false);
  } else if (tlEl && typeof renderTimelineLoadingShimmer === 'function') {
    tlEl.innerHTML = renderTimelineLoadingShimmer();
    tlEl.scrollTop = tlEl.scrollHeight;
  }
  syncActiveTurns();
  shell.classList.remove('show-mobile-sidebar');
  $('rs-session-title').textContent = 'Redstart';
  $('rs-conn-status').textContent = 'Connecting…';
  const ws = new WebSocket(wsUrlForAgent(agentId));
  state.ws = ws;
  ws.onmessage = (ev) => {
    if (state.ws !== ws) return;
    handleWsMessage(ev.data);
  };
  ws.onclose = () => {
    if (state.ws !== ws) return;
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
      const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true }, clientInfo: { name: 'redstart-web', version: '0.1.0' } });
      if (state.ws !== ws) return;
      const info = init.agentInfo || {};
      $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
      await Promise.all([refreshSessions(), syncActiveTurns()]);
      if (state.ws !== ws) return;
      const savedForAgent = agentId && state.savedState.last_sessions_by_agent
        ? state.savedState.last_sessions_by_agent[agentId]
        : state.savedState.active_session_id;
      const preferred = (savedForAgent && state.sessions.find((s) => s.sessionId === savedForAgent))
        || state.sessions.find((s) => !(state.meta[s.sessionId] || {}).archived);
      if (preferred) await selectSession(preferred, true);
      else await startNewSession();
    } catch (e) {
      if (state.ws !== ws) return;
      renderTimeline();
      $('rs-conn-status').textContent = `Error: ${e.message}`;
    }
  };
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
