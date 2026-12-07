const LOCAL_SLASH_COMMANDS = [
  { name: '/clear', description: 'Archive current session and start a fresh one' },
  { name: '/new', description: 'Start a fresh session in this directory (or /new <path>)' },
  { name: '/usage', description: 'Inspect context window, token breakdown, and account quota' },
  { name: '/diff', description: 'Open workspace Git changes and diffs' },
  { name: '/status', description: 'Open host telemetry (CPU, RAM, disk, GPUs)' },
  { name: '/rename', description: 'Rename the current session (/rename <title>)' },
  { name: '/export', description: 'Download current session as Markdown' },
  { name: '/model', description: 'Focus model picker or switch (/model <name>)' },
  { name: '/pin', description: 'Pin or unpin the current session' },
  { name: '/fork', description: 'Fork the current session into a new branch' },
  { name: '/tasks', description: 'Open scheduled tasks' },
];

const LOCAL_SLASH_ALIASES = {
  '/clear': 'clear',
  '/new': 'new',
  '/usage': 'usage',
  '/cost': 'usage',
  '/context': 'usage',
  '/diff': 'diff',
  '/status': 'status',
  '/rename': 'rename',
  '/export': 'export',
  '/model': 'model',
  '/pin': 'pin',
  '/fork': 'fork',
  '/tasks': 'tasks',
  '/schedules': 'tasks',
};

function getMergedSlashCommands() {
  const seen = new Set();
  const merged = [];
  for (const cmd of LOCAL_SLASH_COMMANDS) {
    const key = cmd.name.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      merged.push(cmd);
    }
  }
  for (const cmd of (state.slashCommands || [])) {
    if (!cmd || !cmd.name) continue;
    const key = cmd.name.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      merged.push(cmd);
    }
  }
  return merged;
}

function parseLocalSlashCommand(rawText) {
  const trimmed = String(rawText || '').trim();
  if (!trimmed.startsWith('/')) return null;
  const spaceIdx = trimmed.search(/\s/);
  const head = (spaceIdx >= 0 ? trimmed.slice(0, spaceIdx) : trimmed).toLowerCase();
  const action = LOCAL_SLASH_ALIASES[head];
  if (!action) return null;
  const arg = spaceIdx >= 0 ? trimmed.slice(spaceIdx + 1).trim() : '';
  return { action, arg, head };
}

function showLocalCommandNote(msg) {
  const banner = $('rs-continue-banner');
  const msgEl = $('rs-continue-msg');
  const btn = $('rs-continue-btn');
  if (!banner || !msgEl) return;
  msgEl.textContent = msg;
  if (btn) btn.hidden = true;
  banner.hidden = false;
  clearTimeout(banner._rsHideTimer);
  banner._rsHideTimer = setTimeout(() => {
    if (btn) btn.hidden = false;
    if (state.ws && state.ws.readyState === WebSocket.OPEN) banner.hidden = true;
  }, 3200);
}

function openInspectorTabFromCommand(tab) {
  shell.classList.remove('hide-inspector');
  if (window.matchMedia && window.matchMedia('(max-width: 980px)').matches) {
    shell.classList.add('show-mobile-inspector');
  }
  if (typeof setInspectorTab === 'function') setInspectorTab(tab);
  else {
    const tabBtn = document.querySelector(`#rs-inspector-tabs button[data-tab="${tab}"]`);
    if (tabBtn) tabBtn.click();
  }
}

async function handleModelCommand(arg) {
  const opts = state.configOptions || [];
  const modelOpt = opts.find((o) => String(o.category || '').toLowerCase() === 'model'
    || String(o.id || '').toLowerCase() === 'model'
    || String(o.name || '').toLowerCase().includes('model'));
  if (!modelOpt || !Array.isArray(modelOpt.options) || !modelOpt.options.length) {
    showLocalCommandNote('This agent does not expose selectable models.');
    return;
  }
  if (!arg) {
    if (typeof openConfigPopover === 'function') openConfigPopover(String(modelOpt.id));
    return;
  }
  const q = arg.toLowerCase();
  const match = modelOpt.options.find((c) => String(c.value || '').toLowerCase() === q
      || String(c.name || '').toLowerCase() === q)
    || modelOpt.options.find((c) => String(c.value || '').toLowerCase().includes(q)
      || String(c.name || '').toLowerCase().includes(q));
  if (!match) {
    showLocalCommandNote(`No model matching "${arg}".`);
    return;
  }
  if (!state.sessionId) return;
  try {
    const r = await rpcCall('session/set_config_option', {
      sessionId: state.sessionId,
      configId: modelOpt.id,
      value: match.value,
    });
    if (r && Array.isArray(r.configOptions)) {
      state.configOptions = r.configOptions.map(normalizeConfigOption).filter(Boolean);
      renderConfigOptions();
    }
    showLocalCommandNote(`Switched model to ${match.name || match.value}`);
  } catch (err) {
    showLocalCommandNote(`Couldn't switch model: ${err.message || err}`);
  }
}

async function executeLocalSlashCommand(rawText) {
  const parsed = parseLocalSlashCommand(rawText);
  if (!parsed) return false;
  const { action, arg } = parsed;

  if (action === 'clear') {
    const oldSid = state.sessionId;
    const hasHistory = Boolean(oldSid && state.items && state.items.length > 0);
    const hasPending = Boolean(oldSid && (
      (state.pendingPermissions && (state.pendingPermissions.get(oldSid) || []).length)
      || (state.pendingElicitations && (state.pendingElicitations.get(oldSid) || []).length)
    ));
    if (oldSid && (state.isGenerating || state.activeTurns.has(oldSid) || hasPending)) {
      if (state.ws && state.ws.readyState === WebSocket.OPEN) {
        state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: oldSid } }));
      }
      if (typeof cancelPendingInteractiveForSession === 'function') cancelPendingInteractiveForSession(oldSid);
      if (typeof clearSessionActiveTurn === 'function') clearSessionActiveTurn(oldSid);
      if (typeof setLiveActivity === 'function') setLiveActivity(null);
    } else if (oldSid && typeof cancelPendingInteractiveForSession === 'function') {
      cancelPendingInteractiveForSession(oldSid);
    }
    if (hasHistory && typeof updateMeta === 'function') {
      try { await updateMeta(oldSid, { archived: true }); } catch {}
    }
    if (typeof startNewSession === 'function') await startNewSession(state.cwd);
    return true;
  }

  if (action === 'new') {
    if (typeof startNewSession === 'function') await startNewSession(arg || state.cwd);
    return true;
  }

  if (action === 'usage') {
    if (typeof openUsagePopover === 'function') {
      openUsagePopover(false);
    } else {
      if (typeof closeConfigPopover === 'function') closeConfigPopover();
      state.usagePopoverOpen = true;
      if (typeof renderUsagePill === 'function') renderUsagePill();
      if (typeof renderUsagePopover === 'function') renderUsagePopover();
      if (typeof loadAgentQuotaPartial === 'function') loadAgentQuotaPartial(false);
    }
    return true;
  }

  if (action === 'diff') {
    openInspectorTabFromCommand('changes');
    return true;
  }

  if (action === 'status') {
    openInspectorTabFromCommand('host');
    return true;
  }

  if (action === 'rename') {
    if (!state.sessionId) return true;
    if (!arg) {
      showLocalCommandNote('Usage: /rename <new session title>');
      return true;
    }
    try {
      if (typeof updateMeta === 'function') await updateMeta(state.sessionId, { title: arg });
      upsertLocalSession(state.sessionId, { title: arg }, false);
      const titleEl = $('rs-session-title');
      if (titleEl) titleEl.textContent = arg;
      if (typeof syncTabStatus === 'function') syncTabStatus();
    } catch (err) {
      showLocalCommandNote(`Couldn't rename session: ${err.message || err}`);
    }
    return true;
  }

  if (action === 'export') {
    if (typeof exportCurrentTranscript === 'function') exportCurrentTranscript();
    return true;
  }

  if (action === 'model') {
    await handleModelCommand(arg);
    return true;
  }

  if (action === 'pin') {
    if (!state.sessionId || typeof updateMeta !== 'function') return true;
    const cur = state.meta[state.sessionId] || {};
    const nextPinned = !cur.pinned;
    try {
      await updateMeta(state.sessionId, { pinned: nextPinned });
      showLocalCommandNote(nextPinned ? 'Pinned current session.' : 'Unpinned current session.');
    } catch {}
    return true;
  }

  if (action === 'fork') {
    if (!state.sessionId) return true;
    try {
      const res = await rpcCall('session/fork', { sessionId: state.sessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
      const newId = res && (res.sessionId || res.id);
      if (newId) {
        upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
        await refreshSessions();
        const forked = state.sessions.find((s) => s.sessionId === newId) || { sessionId: newId, cwd: state.cwd };
        if (typeof selectSession === 'function') await selectSession(forked);
      }
    } catch (err) {
      showLocalCommandNote(`Fork unavailable for this agent: ${err.message || err}`);
    }
    return true;
  }

  if (action === 'tasks') {
    const tasksBtn = $('rs-side-schedules-btn');
    if (tasksBtn) tasksBtn.click();
    return true;
  }

  return false;
}
