let authCardSeq = 1;

function sanitizeAuthMethods(rawMethods) {
  if (!Array.isArray(rawMethods)) return [];
  return rawMethods
    .filter((m) => m && typeof m === 'object' && typeof m.id === 'string' && m.id.trim())
    .slice(0, 16)
    .map((m) => ({
      id: m.id.trim(),
      name: (typeof m.name === 'string' && m.name.trim()) ? m.name.trim() : m.id.trim(),
      description: typeof m.description === 'string' ? m.description.trim() : '',
    }));
}

function applyAuthCapabilitiesFromInit(initResult) {
  const rsAuth = initResult && initResult._meta && initResult._meta.redstart && initResult._meta.redstart.auth;
  const rawMethods = (rsAuth && Array.isArray(rsAuth.methods))
    ? rsAuth.methods
    : (Array.isArray(initResult && initResult.authMethods) ? initResult.authMethods : []);
  const methods = sanitizeAuthMethods(rawMethods);
  const supportsLogout = Boolean(
    (rsAuth && rsAuth.supportsLogout)
    || (initResult && initResult.agentCapabilities && initResult.agentCapabilities.auth && initResult.agentCapabilities.auth.logout)
  );
  state.authCaps = { supportsLogout, methods };
  renderPrefsAuthSection();
}

function renderPrefsAuthSection() {
  const sec = $('rs-pref-auth-section');
  if (!sec) return;
  const caps = state.authCaps || { supportsLogout: false, methods: [] };
  if (!caps.supportsLogout && !(caps.methods && caps.methods.length)) {
    sec.hidden = true;
    sec.innerHTML = '';
    return;
  }
  sec.hidden = false;
  const methodsHtml = (caps.methods || []).map((m) => {
    const id = m.id || '';
    const name = m.name || id;
    const desc = m.description ? `<span class="rs-muted" style="font-size:0.76rem;">${escapeHtml(m.description)}</span>` : '';
    return `<button type="button" class="outline secondary rs-sm-btn rs-auth-method-btn" data-method-id="${escapeHtml(id)}" style="display:flex;flex-direction:column;align-items:flex-start;text-align:left;gap:0.15rem;padding:0.4rem 0.6rem;"><strong>${escapeHtml(name)}</strong>${desc}</button>`;
  }).join('');
  sec.innerHTML = `
    <div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;">
      <strong style="display:inline-flex;align-items:center;gap:0.4rem;">${lucideSvg('keyRound', 14)}<span>Agent Authentication</span></strong>
      ${caps.supportsLogout ? `<button type="button" class="outline secondary rs-sm-btn" id="rs-auth-logout-btn" style="display:inline-flex;align-items:center;gap:0.3rem;">${lucideSvg('logOut', 13)}<span>Sign Out</span></button>` : ''}
    </div>
    ${methodsHtml ? `<div style="display:flex;flex-wrap:wrap;gap:0.4rem;margin-top:0.45rem;">${methodsHtml}</div>` : ''}
    <div id="rs-auth-status-note" class="rs-muted" style="font-size:0.78rem;margin-top:0.35rem;" hidden></div>
  `;
  const noteEl = $('rs-auth-status-note');
  const setNote = (msg) => {
    if (!noteEl) return;
    noteEl.textContent = msg;
    noteEl.hidden = !msg;
  };
  const logoutBtn = $('rs-auth-logout-btn');
  if (logoutBtn) {
    logoutBtn.onclick = async () => {
      logoutBtn.disabled = true;
      setNote('Signing out…');
      try {
        await rpcCall('auth/logout', {});
        setNote('Signed out of agent session.');
      } catch (err) {
        setNote(`Sign out failed: ${(err && err.message) || err}`);
      } finally {
        logoutBtn.disabled = false;
      }
    };
  }
  sec.querySelectorAll('.rs-auth-method-btn').forEach((btn) => {
    btn.onclick = async () => {
      const mid = btn.dataset.methodId;
      if (!mid) return;
      sec.querySelectorAll('button').forEach((b) => { b.disabled = true; });
      setNote(`Starting ${mid}…`);
      try {
        await rpcCall('authenticate', { methodId: mid });
        setNote(`Authenticated via ${mid}.`);
      } catch (err) {
        setNote(`Authentication failed: ${(err && err.message) || err}`);
      } finally {
        sec.querySelectorAll('button').forEach((b) => { b.disabled = false; });
      }
    };
  });
}

function handleSubagentUpdate(sid, u) {
  const subagentId = u.subagentId || u.childSessionId || u.id;
  if (!subagentId) return;
  const rawRole = u.role || u.title || u.name;
  const rawType = u.agentType || u.typeName;
  const rawSummary = u.summary || u.prompt;
  const rawTools = u.toolCount ?? u.stepCount;
  const parsedCount = (rawTools !== undefined && rawTools !== null && Number.isFinite(Number(rawTools)))
    ? Math.max(0, Math.floor(Number(rawTools))) : null;
  const upsert = (list) => {
    const existing = list.find((it) => it.type === 'subagent' && it.subagentId === subagentId);
    if (existing) {
      if (rawRole) existing.role = String(rawRole);
      if (rawType) existing.agentType = String(rawType);
      if (u.model) existing.model = String(u.model);
      if (u.status) existing.status = String(u.status);
      if (rawSummary) existing.summary = String(rawSummary);
      if (parsedCount !== null) existing.toolCount = Math.max(existing.toolCount || 0, parsedCount);
      return;
    }
    const item = {
      type: 'subagent',
      subagentId,
      role: rawRole ? String(rawRole) : 'Subagent',
      agentType: rawType ? String(rawType) : '',
      model: u.model ? String(u.model) : '',
      status: u.status ? String(u.status) : 'running',
      summary: rawSummary ? String(rawSummary) : '',
      toolCount: parsedCount ?? 0,
    };
    const toolIdx = list.findIndex((it) => it.type === 'tool' && it.toolCallId === subagentId);
    if (toolIdx >= 0) list.splice(toolIdx, 1, item);
    else list.push(item);
  };
  if (!sid || sid === state.sessionId) {
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    upsert(targetItems);
    scheduleRenderTimeline();
  } else {
    const bgCache = state.sessionCache.get(sid);
    if (bgCache) upsert(bgCache.items);
  }
}

function buildSubagentCardNode(item, idx = 0) {
  const d = document.createElement('details');
  d.className = 'rs-tool-card';
  const st = String(item.status || 'running').toLowerCase();
  const isDone = st === 'completed' || st === 'done';
  const isErr = st === 'failed' || st === 'error' || st === 'cancelled' || st === 'canceled';
  const statusColor = isErr ? '#f87171' : (isDone ? '#4ade80' : 'var(--rs-accent)');
  const statusText = isErr ? (st.startsWith('cancel') ? 'Cancelled' : 'Failed') : (isDone ? 'Done' : 'Running…');
  const stepsPill = item.toolCount > 0 ? `<span class="rs-branch-pill rs-mono">${item.toolCount} ${item.toolCount === 1 ? 'step' : 'steps'}</span>` : '';
  const typePill = item.agentType ? `<span class="rs-branch-pill rs-mono">${escapeHtml(item.agentType)}</span>` : '';
  const modelPill = item.model ? `<span class="rs-branch-pill rs-mono">${escapeHtml(item.model)}</span>` : '';
  const summaryEl = document.createElement('summary');
  summaryEl.style.cssText = 'display:flex;align-items:center;gap:0.45rem;';
  summaryEl.innerHTML = `<span style="color:var(--rs-accent);display:inline-flex;">${lucideSvg('bot', 14)}</span><strong style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(item.role || 'Subagent')}</strong>${stepsPill}<span class="rs-mono" style="font-size:0.74rem;color:${statusColor};">${statusText}</span>`;
  d.appendChild(summaryEl);
  const body = document.createElement('div');
  body.style.cssText = 'padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.35rem;font-size:0.82rem;';
  const pillsHtml = [typePill, modelPill].filter(Boolean).join(' ');
  const fallbackText = isDone ? 'Subagent finished.' : (isErr ? `Subagent stopped (${item.status || 'error'}).` : 'Working in child session…');
  body.innerHTML = `${pillsHtml ? `<div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pillsHtml}</div>` : ''}${item.summary ? `<div class="rs-muted" style="white-space:pre-wrap;">${escapeHtml(item.summary)}</div>` : `<div class="rs-muted">${escapeHtml(fallbackText)}</div>`}`;
  d.appendChild(body);
  if (typeof bindDetailsToggle === 'function') {
    bindDetailsToggle(d, `subagent:${item.subagentId || idx}`, true);
  }
  return d;
}

function handleAuthRequiredUpdate(u) {
  const message = (u && u.message) || 'Authentication required for this agent.';
  const capMethods = (state.authCaps && Array.isArray(state.authCaps.methods)) ? state.authCaps.methods : [];
  const capIds = new Set(capMethods.map((m) => m.id));
  const rawMethods = sanitizeAuthMethods(u && u.methods);
  const methods = rawMethods.length
    ? (capIds.size ? rawMethods.filter((m) => capIds.has(m.id)) : rawMethods)
    : capMethods;
  const finalMethods = methods.length ? methods : capMethods;
  notifyBrowserAttention('Redstart · Authentication required', message, state.sessionId, { kind: 'attention' });
  const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
  const existing = targetItems.find((it) => it.type === 'auth_required' && !it.resolved);
  if (existing) {
    existing.message = message;
    existing.methods = finalMethods;
  } else {
    targetItems.push({
      type: 'auth_required',
      id: `auth-${Date.now()}-${authCardSeq++}`,
      message,
      methods: finalMethods,
      errorNote: '',
      resolved: null,
    });
  }
  scheduleRenderTimeline();
}

function buildAuthRequiredCardNode(item) {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  div.innerHTML = `<div style="display:flex;align-items:center;gap:0.45rem;color:var(--rs-accent);">${lucideSvg('keyRound', 15)}<strong>Authentication Required</strong></div><div>${escapeHtml(item.message)}</div>`;
  if (item.resolved) {
    div.innerHTML += `<div class="rs-muted">${escapeHtml(item.resolved)}</div>`;
    return div;
  }
  if (item.errorNote) {
    const errDiv = document.createElement('div');
    errDiv.style.cssText = 'color:#f87171;font-size:0.8rem;';
    errDiv.textContent = item.errorNote;
    div.appendChild(errDiv);
  }
  const row = document.createElement('div');
  row.className = 'rs-chips';
  const setRowDisabled = (disabled) => {
    row.querySelectorAll('button').forEach((btn) => { btn.disabled = disabled; });
  };
  for (const m of (item.methods || [])) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'rs-sm-btn';
    b.textContent = m.name || m.id;
    b.title = m.description || '';
    b.onclick = async () => {
      setRowDisabled(true);
      try {
        await rpcCall('authenticate', { methodId: m.id });
        item.errorNote = '';
        item.resolved = `Authenticated (${m.name || m.id})`;
        if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(state.sessionId);
        if (typeof syncTabStatus === 'function') syncTabStatus();
        renderTimeline();
      } catch (err) {
        item.errorNote = `Auth failed: ${(err && err.message) || err}`;
        setRowDisabled(false);
        renderTimeline();
      }
    };
    row.appendChild(b);
  }
  const dismiss = document.createElement('button');
  dismiss.type = 'button';
  dismiss.className = 'outline secondary rs-sm-btn';
  dismiss.textContent = 'Dismiss';
  dismiss.onclick = () => {
    item.resolved = 'Dismissed';
    if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(state.sessionId);
    if (typeof syncTabStatus === 'function') syncTabStatus();
    renderTimeline();
  };
  row.appendChild(dismiss);
  div.appendChild(row);
  return div;
}
