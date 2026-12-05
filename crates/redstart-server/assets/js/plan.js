function updateJumpLatestBtn() {
  const btn = $('rs-jump-latest-btn');
  if (!btn) return;
  const visible = !state.isPinnedToBottom;
  btn.classList.toggle('is-visible', visible);
  btn.disabled = !visible;
  btn.tabIndex = visible ? 0 : -1;
  btn.setAttribute('aria-hidden', visible ? 'false' : 'true');
  if (!visible) return;
  const label = state.unseenUpdates > 0
    ? `View latest ${state.unseenUpdates === 1 ? 'update' : `${state.unseenUpdates} updates`}`
    : 'Jump to latest';
  btn.innerHTML = `${lucideSvg('arrowDown', 14)}<span>${escapeHtml(label)}</span>`;
}

function noteUnseenUpdate() {
  if (!state.isReplaying && !state.isPinnedToBottom) {
    state.unseenUpdates += 1;
    updateJumpLatestBtn();
  }
}

function extractPlanStepsFromObj(rawObj) {
  if (!rawObj || typeof rawObj !== 'object' || Array.isArray(rawObj)) return null;
  const arr = rawObj.steps || rawObj.todos || rawObj.plan || rawObj.entries;
  if (!Array.isArray(arr)) return null;
  const steps = arr
    .filter((s) => s && (s.title || s.content || s.step || s.description))
    .map((s) => ({
      title: String(s.title || s.content || s.step || s.description).trim(),
      status: String(s.status || 'pending').toLowerCase(),
    }))
    .filter((s) => s.title.length > 0);
  return steps.length ? steps : null;
}

function isChecklistToolTitle(title) {
  const low = String(title || '').toLowerCase();
  return low.includes('update_steps')
    || low.includes('update_plan')
    || low.includes('todo_write')
    || low.includes('todowrite')
    || low.includes('write_todos');
}

let planBarDelegated = false;
function ensurePlanBarStructure(bar) {
  if (!bar) return null;
  if (!planBarDelegated) {
    planBarDelegated = true;
    bar.addEventListener('click', (ev) => {
      if (ev.target.closest('.rs-plan-hdr')) {
        state.planExpanded = !state.planExpanded;
        renderPlanBar();
      }
    });
  }
  if (!bar.querySelector('.rs-plan-hdr')) {
    bar.innerHTML = '<div class="rs-plan-hdr" id="rs-plan-toggle"><span class="rs-plan-chev"></span><strong class="rs-mono rs-plan-count" style="flex-shrink:0;"></strong><span class="rs-plan-summary" style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;"></span></div><div class="rs-plan-progress-track"><div class="rs-plan-progress-fill"></div></div><div class="rs-plan-steps" hidden></div>';
  }
  return {
    chev: bar.querySelector('.rs-plan-chev'),
    count: bar.querySelector('.rs-plan-count'),
    summary: bar.querySelector('.rs-plan-summary'),
    fill: bar.querySelector('.rs-plan-progress-fill'),
    stepsEl: bar.querySelector('.rs-plan-steps'),
  };
}

function isTerminalPlanStatus(status) {
  const s = String(status || '').toLowerCase();
  return s === 'done' || s === 'completed' || s === 'skipped' || s === 'failed' || s === 'cancelled' || s === 'canceled';
}

function finalizePlanSteps(steps, stopReason) {
  if (!Array.isArray(steps) || !steps.length) return [];
  const lowReason = String(stopReason || '').toLowerCase();
  const isCancelled = lowReason === 'cancelled' || lowReason === 'canceled' || lowReason === 'error';
  if (isCancelled) {
    return steps.map((s) => (isTerminalPlanStatus(s.status) ? { ...s } : { ...s, status: 'cancelled' }));
  }
  const hasPending = steps.some((s) => {
    const st = String(s.status || '').toLowerCase();
    return !st || st === 'pending';
  });
  if (hasPending) return steps.map((s) => ({ ...s }));
  return steps.map((s) => {
    const st = String(s.status || '').toLowerCase();
    return (st === 'in_progress' || st === 'in-progress' || st === 'active')
      ? { ...s, status: 'completed' }
      : { ...s };
  });
}

function reconcilePlanSteps(replayedPlan, persistedPlan, hasActiveTurn) {
  const rep = Array.isArray(replayedPlan) ? replayedPlan : [];
  const per = Array.isArray(persistedPlan) ? persistedPlan : [];
  let chosen;
  if (rep.length && per.length) {
    const repResolved = rep.filter((s) => isTerminalPlanStatus(s.status)).length;
    const perResolved = per.filter((s) => isTerminalPlanStatus(s.status)).length;
    chosen = (perResolved >= repResolved) ? per : rep;
  } else {
    chosen = per.length ? per : rep;
  }
  return hasActiveTurn ? chosen : finalizePlanSteps(chosen, 'end_turn');
}

function renderPlanBar() {
  const bar = $('rs-plan-bar');
  const chip = $('rs-plan-chip');
  const steps = state.planSteps || [];
  if (!steps.length) {
    if (bar) bar.hidden = true;
    if (chip) { chip.hidden = true; chip.textContent = ''; }
    return;
  }
  const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
  const allResolved = steps.every((s) => isTerminalPlanStatus(s.status));
  const allDone = done === steps.length;
  const showBar = state.planVisibleOverride !== null
    ? state.planVisibleOverride
    : (Boolean(state.isGenerating) && !allResolved);
  if (chip) {
    chip.hidden = false;
    chip.className = 'rs-plan-chip rs-mono' + (allDone ? ' done' : '') + (showBar ? ' active' : '');
    chip.innerHTML = allDone
      ? `${lucideSvg('check', 12)}<span>Plan ${done}/${steps.length}</span>`
      : `<span>Plan ${done}/${steps.length}</span>`;
    chip.title = showBar ? 'Hide plan card' : 'Show plan card';
    chip.onclick = () => {
      state.planVisibleOverride = !showBar;
      renderPlanBar();
    };
  }
  if (!bar) return;
  if (!showBar) {
    bar.hidden = true;
    return;
  }
  bar.hidden = false;
  const parts = ensurePlanBarStructure(bar);
  if (!parts) return;
  const active = steps.find((s) => s.status === 'in_progress' || s.status === 'in-progress' || s.status === 'active')
    || steps.find((s) => !isTerminalPlanStatus(s.status));
  const pct = Math.round((done / steps.length) * 100);
  const accent = allDone ? '#4ade80' : 'var(--rs-accent)';
  const chevHtml = lucideSvg(state.planExpanded ? 'chevronDown' : 'chevronRight', 14);
  if (parts.chev && parts.chev.innerHTML !== chevHtml) parts.chev.innerHTML = chevHtml;
  if (parts.count) {
    const countText = `Plan ${done}/${steps.length}`;
    if (parts.count.textContent !== countText) parts.count.textContent = countText;
    parts.count.style.color = accent;
  }
  if (parts.summary) {
    const summaryText = active
      ? `· ${active.title}`
      : (allDone ? '· All steps complete' : '· Plan finished');
    if (parts.summary.textContent !== summaryText) parts.summary.textContent = summaryText;
    parts.summary.className = active ? 'rs-plan-summary rs-muted' : 'rs-plan-summary';
    parts.summary.style.color = active ? '' : (allDone ? '#4ade80' : 'var(--rs-muted)');
    parts.summary.style.fontWeight = active ? '' : '500';
  }
  if (parts.fill) {
    parts.fill.style.width = `${pct}%`;
    parts.fill.style.background = accent;
  }
  if (parts.stepsEl) {
    parts.stepsEl.hidden = !state.planExpanded;
    if (state.planExpanded) {
      const stepsHtml = steps.map((s) => {
        const st = String(s.status || '').toLowerCase();
        const isDone = st === 'done' || st === 'completed';
        const isSkipped = st === 'skipped';
        const isCancelled = st === 'cancelled' || st === 'canceled';
        const isActive = st === 'in_progress' || st === 'in-progress' || st === 'active';
        const isFailed = st === 'failed';
        const mark = isDone
          ? `<span style="color:#4ade80;display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('check', 13)}</span>`
          : (isActive ? `<span style="color:var(--rs-accent);display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('chevronRight', 13)}</span>`
            : (isFailed || isCancelled ? `<span style="color:#f87171;display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('x', 13)}</span>`
              : (isSkipped ? `<span class="rs-muted" style="display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('minus', 13)}</span>`
                : `<span class="rs-muted" style="display:inline-flex;align-items:center;margin-top:0.18rem;flex-shrink:0;">${lucideSvg('circle', 11)}</span>`)));
        const cls = (isDone || isSkipped || isCancelled) ? 'rs-plan-step done' : (isActive ? 'rs-plan-step active' : 'rs-plan-step');
        return `<div class="${cls}">${mark}<span>${escapeHtml(s.title)}</span></div>`;
      }).join('');
      if (parts.stepsEl.innerHTML !== stepsHtml) parts.stepsEl.innerHTML = stepsHtml;
    }
  }
}

function applyPlanSteps(nextSteps) {
  const prevIncomplete = (state.planSteps || []).some((s) => !isTerminalPlanStatus(s.status));
  const nextIncomplete = nextSteps.some((s) => !isTerminalPlanStatus(s.status));
  state.planSteps = nextSteps;
  if (nextIncomplete !== prevIncomplete) {
    state.planVisibleOverride = null;
  }
  renderPlanBar();
}

function updateAgentChipActivity() {
  const wrap = $('rs-agent-chips');
  if (!wrap) return;
  const busyAgents = new Set();
  for (const t of state.activeTurns.values()) {
    if (t && t.agent_id) busyAgents.add(t.agent_id);
  }
  wrap.querySelectorAll('button[data-agent-id]').forEach((btn) => {
    const aid = btn.dataset.agentId;
    const busy = busyAgents.has(aid);
    let dot = btn.querySelector('.rs-chip-live-dot');
    if (busy && !dot) {
      dot = document.createElement('span');
      dot.className = 'rs-chip-live-dot';
      dot.title = 'Agent is working in background';
      btn.appendChild(dot);
    } else if (!busy && dot) {
      dot.remove();
    }
  });
}

function scheduleActiveTurnsPoll() {
  const shouldPoll = Boolean(
    state.ws && state.ws.readyState === WebSocket.OPEN
    && (state.activeTurns.size > 0 || state.localPromptSessions.size > 0 || state.isGenerating),
  );
  if (!shouldPoll) {
    if (state.activeTurnsTimer) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    return;
  }
  if (state.activeTurnsTimer) return;
  state.activeTurnsTimer = setTimeout(() => {
    state.activeTurnsTimer = null;
    syncActiveTurns();
  }, 4000);
}

function setSessionActiveTurn(sid, label, agentId) {
  if (!sid) return;
  const prev = state.activeTurns.get(sid);
  const nextLabel = label || (prev && prev.label) || 'Working…';
  const nextAgent = agentId || (prev && prev.agent_id) || state.activeAgentId || '';
  const changed = !prev || prev.label !== nextLabel || prev.agent_id !== nextAgent;
  if (changed) {
    state.activeTurnsSeq = (state.activeTurnsSeq || 0) + 1;
    state.activeTurns.set(sid, {
      agent_id: nextAgent,
      session_id: sid,
      label: nextLabel,
      started_at: (prev && prev.started_at) || Math.floor(Date.now() / 1000),
    });
    updateAgentChipActivity();
    if (!state.isReplaying) renderSessions();
    if (typeof syncTabStatus === 'function') syncTabStatus();
  }
  scheduleActiveTurnsPoll();
}

function clearSessionActiveTurn(sid, token = null) {
  if (!sid) return;
  if (token != null && state.localPromptSessions.has(sid) && state.localPromptSessions.get(sid) !== token) {
    return;
  }
  state.activeTurnsSeq = (state.activeTurnsSeq || 0) + 1;
  const removed = state.activeTurns.delete(sid);
  if (token == null || state.localPromptSessions.get(sid) === token) {
    state.localPromptSessions.delete(sid);
  }
  if (removed) {
    updateAgentChipActivity();
    if (!state.isReplaying) renderSessions();
    if (typeof syncTabStatus === 'function') syncTabStatus();
  }
  scheduleActiveTurnsPoll();
}

async function syncActiveTurns() {
  const ws = state.ws;
  if (!ws || ws.readyState !== WebSocket.OPEN) {
    if (state.activeTurnsTimer) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    return;
  }
  const reqSeq = (state.activeTurnsSeq = (state.activeTurnsSeq || 0) + 1);
  try {
    const turns = await apiGet('/api/active-turns');
    if (reqSeq !== state.activeTurnsSeq || state.ws !== ws || ws.readyState !== WebSocket.OPEN) return;
    if (!Array.isArray(turns)) return;
    const nextMap = new Map();
    for (const t of turns) {
      if (t && t.session_id) nextMap.set(t.session_id, t);
    }
    for (const sid of state.localPromptSessions.keys()) {
      if (!nextMap.has(sid)) {
        const prev = state.activeTurns.get(sid);
        nextMap.set(sid, prev || {
          agent_id: state.activeAgentId || '',
          session_id: sid,
          label: 'Working…',
          started_at: Math.floor(Date.now() / 1000),
        });
      }
    }
    state.activeTurns = nextMap;
    const sig = Array.from(nextMap.values())
      .map((t) => `${t.agent_id || ''}:${t.session_id}:${t.label || ''}`)
      .sort()
      .join('|');
    updateAgentChipActivity();
    if (sig !== state.lastActiveTurnsSig) {
      state.lastActiveTurnsSig = sig;
      if (!state.isReplaying) renderSessions();
    }
    if (state.sessionId && !state.isReplaying) {
      const wasGen = state.isGenerating;
      const match = nextMap.get(state.sessionId);
      const hasPendingInput = Boolean(
        (state.pendingPermissions && (state.pendingPermissions.get(state.sessionId) || []).length)
        || (state.pendingElicitations && (state.pendingElicitations.get(state.sessionId) || []).length),
      );
      if (match) {
        setLiveActivity(match.label || 'Working…');
        if (!wasGen && !state.localPromptSessions.has(state.sessionId)
          && typeof refreshCurrentSessionSnapshotSilently === 'function') {
          refreshCurrentSessionSnapshotSilently();
        }
      } else if (!state.localPromptSessions.has(state.sessionId) && !hasPendingInput) {
        setLiveActivity(null);
        if (wasGen && typeof refreshCurrentSessionSnapshotSilently === 'function') {
          refreshCurrentSessionSnapshotSilently();
        }
        if (wasGen && typeof notifyTurnReady === 'function') notifyTurnReady(state.sessionId, 'end_turn');
        if (wasGen && typeof drainPromptQueue === 'function') drainPromptQueue(state.sessionId);
      }
    }
    if (typeof syncTabStatus === 'function') syncTabStatus();
    scheduleActiveTurnsPoll();
  } catch {
    if (state.ws === ws && ws.readyState === WebSocket.OPEN) scheduleActiveTurnsPoll();
  }
}

function saveCurrentDraft() {
  if (!state.sessionId) return;
  const inp = $('rs-prompt-input');
  const text = inp ? inp.value : '';
  const images = state.pendingImages.slice();
  const files = state.pendingFiles.slice();
  if (!text && !images.length && !files.length) {
    state.drafts.delete(state.sessionId);
  } else {
    state.drafts.set(state.sessionId, { text, images, files });
  }
}

function restoreDraft(sessionId) {
  const inp = $('rs-prompt-input');
  const draft = (sessionId && state.drafts.get(sessionId)) || null;
  if (inp) inp.value = draft ? draft.text : '';
  state.pendingImages = draft ? draft.images.slice() : [];
  state.pendingFiles = draft && Array.isArray(draft.files) ? draft.files.slice() : [];
  renderPendingAttachments();
  renderSlashPopup();
  if (typeof renderPromptQueue === 'function') renderPromptQueue();
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
}

function finishTurnForSession(sid, stopReason) {
  // When this tab owns an active local dispatchPrompt() for `sid`, its own RPC completion
  // handler manages cleanup (prevents a cancelled previous turn's `turn_finished` from
  // clearing UI state right after an interrupting prompt starts).
  if (sid && state.localPromptSessions && state.localPromptSessions.has(sid)) {
    return;
  }
  const wasActive = Boolean(sid && (state.activeTurns.has(sid) || (sid === state.sessionId && state.isGenerating)));
  if (sid && typeof cancelPendingInteractiveForSession === 'function') cancelPendingInteractiveForSession(sid);
  if (sid) clearSessionActiveTurn(sid);
  if (sid && sid === state.sessionId) {
    ttsFlush();
    if (state.planSteps && state.planSteps.length && typeof finalizePlanSteps === 'function') {
      state.planSteps = finalizePlanSteps(state.planSteps, stopReason || 'end_turn');
    }
    setLiveActivity(null);
    renderPlanBar();
    if (typeof refreshCurrentSessionSnapshotSilently === 'function') {
      refreshCurrentSessionSnapshotSilently();
    }
  }
  if (wasActive && typeof notifyTurnReady === 'function') {
    notifyTurnReady(sid, stopReason);
  }
  syncActiveTurns();
  refreshSessions();
  refreshInspector();
}

function saveSessionCache() {
  if (!state.sessionId || !state.items.length) return;
  const el = $('rs-timeline');
  if (state.sessionCache.has(state.sessionId)) state.sessionCache.delete(state.sessionId);
  state.sessionCache.set(state.sessionId, {
    items: state.items.map((it) => ({ ...it })),
    planSteps: (state.planSteps || []).map((s) => ({ ...s })),
    configOptions: (state.configOptions || []).slice(),
    usage: state.usage ? { ...state.usage } : null,
    scrollTop: el ? el.scrollTop : 0,
    isPinnedToBottom: state.isPinnedToBottom,
    expandedDetails: Array.from(state.expandedDetails),
    expandedTopLevelDetails: Array.from(state.expandedTopLevelDetails),
  });
  while (state.sessionCache.size > 15) {
    const oldest = state.sessionCache.keys().next().value;
    state.sessionCache.delete(oldest);
  }
}

if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) return;
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return;
    syncActiveTurns();
    if (typeof refreshSessions === 'function') refreshSessions();
    if (state.sessionId && !state.isReplaying && typeof refreshCurrentSessionSnapshotSilently === 'function') {
      refreshCurrentSessionSnapshotSilently();
    }
  });
}
