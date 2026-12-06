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
  if (msg.method === undefined && msg.id != null) {
    const pending = state.pendingRpc.get(msg.id);
    if (pending) {
      state.pendingRpc.delete(msg.id);
      if ((!pending.sessionId || pending.sessionId === state.sessionId) && typeof applyUsageFromResult === 'function') {
        applyUsageFromResult(msg.result);
      }
      if (msg.error) pending.reject(new Error(formatRpcErrorMessage(msg.error)));
      else pending.resolve(msg.result);
    } else if (msg.result) {
      const explicitSid = msg.result.sessionId || null;
      const matchesCurrent = Boolean(
        state.sessionId && (
          explicitSid === state.sessionId
          || (!explicitSid && !state.localPromptSessions.has(state.sessionId) && state.activeTurns.size === 1 && state.activeTurns.has(state.sessionId))
        ),
      );
      if (matchesCurrent && typeof applyUsageFromResult === 'function') applyUsageFromResult(msg.result);
      if (msg.result.stopReason && msg.result.stopReason !== 'queued' && msg.result.stopReason !== 'steered') {
        if (explicitSid) {
          finishTurnForSession(explicitSid, msg.result.stopReason);
        } else if (matchesCurrent) {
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
      if (!msg.params.sessionId || msg.params.sessionId === state.sessionId) {
        state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
      }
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
    if (permSid && typeof unmarkInteractiveResolved === 'function') {
      unmarkInteractiveResolved(permSid, 'p', msg.id);
    }
    let permItem = { type: 'permission', sessionId: permSid, requestId: msg.id, title: permTitle, options: (msg.params && msg.params.options) || [], questions };
    if (permSid) {
      const list = state.pendingPermissions.get(permSid) || [];
      const existing = list.find((p) => !p.resolved && p.requestId === permItem.requestId);
      if (existing) {
        permItem = existing;
      } else {
        list.push(permItem);
        state.pendingPermissions.set(permSid, list);
      }
      setSessionActiveTurn(permSid, 'Waiting for input…', state.activeAgentId);
    }
    const permSessionTitle = typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(permSid) : '';
    const permHeading = permSessionTitle ? `Action needed · ${permSessionTitle}` : 'Redstart · Needs your input';
    notifyBrowserAttention(permHeading, permTitle, permSid, { kind: 'attention' });
    if (!permSid || permSid === state.sessionId) {
      state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
      const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
      if (!targetItems.some((i) => i.type === 'permission' && !i.resolved && i.requestId === permItem.requestId)) {
        targetItems.push(permItem);
      }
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
    state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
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
        if (last && last.type === 'agent') {
          last.body += u.content.text;
          if (state.isReplaying) (last._chunks = last._chunks || []).push(u.content.text);
        } else {
          const item = { type: 'agent', thought: '', body: u.content.text };
          if (state.isReplaying) item._chunks = [u.content.text];
          targetItems.push(item);
          noteUnseenUpdate();
        }
        scheduleRenderTimeline();
      }
    } else if (kind === 'agent_thought_chunk' && u.content && u.content.text) {
      if (!state.isReplaying) {
        setLiveActivity('Thinking…');
        if (state.sessionId) setSessionActiveTurn(state.sessionId, 'Thinking…', state.activeAgentId);
      }
      const last = targetItems[targetItems.length - 1];
      if (last && last.type === 'agent') {
        last.thought += u.content.text;
        if (state.isReplaying) (last._thoughtChunks = last._thoughtChunks || []).push(u.content.text);
      } else {
        const item = { type: 'agent', thought: u.content.text, body: '' };
        if (state.isReplaying) item._thoughtChunks = [u.content.text];
        targetItems.push(item);
        noteUnseenUpdate();
      }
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
