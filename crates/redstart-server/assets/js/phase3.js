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

function getActivePendingElicitation() {
  if (!state.sessionId) return null;
  const isOpenQ = (it) => Boolean(it && !it.resolved && (it.type === 'elicitation' || (it.type === 'permission' && Array.isArray(it.questions) && it.questions.length)));
  const lastMatch = (arr) => (Array.isArray(arr) ? arr.slice().reverse().find(isOpenQ) || null : null);
  return lastMatch(state.items)
    || lastMatch(state.pendingElicitations && state.pendingElicitations.get(state.sessionId))
    || lastMatch(state.pendingPermissions && state.pendingPermissions.get(state.sessionId));
}

function hydratePendingInteractiveFromSnapshot(sid, snapshot, preFetchIds) {
  const pruned = { perms: new Set(), elicits: new Set() };
  if (!sid || !snapshot) return pruned;
  const pruneMap = (map, liveIds, preIds, outPruned) => {
    const prev = map && map.get(sid);
    if (!Array.isArray(prev)) return;
    const kept = prev.filter((x) => liveIds.has(x.requestId) || (preIds && !preIds.has(x.requestId)) || (outPruned.add(x.requestId), false));
    if (kept.length) map.set(sid, kept); else map.delete(sid);
  };
  const isResolved = typeof isInteractiveResolved === 'function' ? isInteractiveResolved : () => false;
  const liveElicitIds = new Set();
  if (Array.isArray(snapshot.pending_elicitations) && typeof parseElicitationRequestFrame === 'function') {
    for (const raw of snapshot.pending_elicitations) {
      const item = parseElicitationRequestFrame(raw, sid);
      if (!item || isResolved(sid, 'e', item.requestId) || (item.elicitationId && isResolved(sid, 'eid', item.elicitationId))) continue;
      liveElicitIds.add(item.requestId);
      if (typeof trackPendingElicitation === 'function') trackPendingElicitation(sid, item);
    }
  }
  pruneMap(state.pendingElicitations, liveElicitIds, preFetchIds && preFetchIds.elicits, pruned.elicits);
  const snapPerms = Array.isArray(snapshot.pending_permissions) ? snapshot.pending_permissions : [];
  const livePermIds = new Set(snapPerms.filter((m) => m && (typeof m.id === 'string' || typeof m.id === 'number') && !isResolved(sid, 'p', m.id)).map((m) => m.id));
  pruneMap(state.pendingPermissions, livePermIds, preFetchIds && preFetchIds.perms, pruned.perms);
  if (snapPerms.length && state.pendingPermissions) {
    const list = state.pendingPermissions.get(sid) || [];
    for (const msg of snapPerms) {
      if (!msg || !livePermIds.has(msg.id) || list.some((p) => p.requestId === msg.id)) continue;
      const tc = msg.params && msg.params.toolCall;
      const questions = (tc && tc._meta && Array.isArray(tc._meta.qwenQuestions) && tc._meta.qwenQuestions) || (tc && tc.rawInput && Array.isArray(tc.rawInput.questions) && tc.rawInput.questions) || [];
      list.push({ type: 'permission', sessionId: sid, requestId: msg.id, title: (tc && tc.title) || 'Approve tool?', options: (msg.params && msg.params.options) || [], questions });
    }
    if (list.length) state.pendingPermissions.set(sid, list);
  }
  if ((pruned.perms.size || pruned.elicits.size) && !(state.pendingPermissions?.get(sid)?.length || state.pendingElicitations?.get(sid)?.length)) {
    if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(sid); else if (typeof syncTabStatus === 'function') syncTabStatus();
  }
  return pruned;
}

function handleInteractiveResolvedUpdate(sid, u) {
  if (!u) return;
  const reqId = u.requestId;
  const eid = u.elicitationId || null;
  const kind = u.kind === 'permission' ? 'permission' : 'elicitation';
  const matches = (it) => it.type === kind
    && (reqId != null ? it.requestId === reqId : (kind === 'elicitation' && Boolean(eid) && it.elicitationId === eid));
  if (sid) {
    if (typeof markInteractiveResolved === 'function') {
      markInteractiveResolved(sid, kind === 'permission' ? 'p' : 'e', reqId);
      if (kind === 'elicitation' && eid) markInteractiveResolved(sid, 'eid', eid);
    }
    if (kind === 'elicitation' && typeof removePendingElicitation === 'function') {
      removePendingElicitation(sid, (e) => e.requestId === reqId || (eid && e.elicitationId === eid));
    } else if (kind === 'permission' && state.pendingPermissions) {
      const next = (state.pendingPermissions.get(sid) || []).filter((p) => p.requestId !== reqId);
      if (next.length) state.pendingPermissions.set(sid, next); else state.pendingPermissions.delete(sid);
    }
    if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(sid);
  }
  if (!sid || sid === state.sessionId) state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
  const changed = typeof markInteractiveItemsResolvedForSession === 'function'
    ? markInteractiveItemsResolvedForSession(sid, matches, 'Answered')
    : false;
  if (typeof resumeWaitingActivityIfIdle === 'function') resumeWaitingActivityIfIdle(sid);
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (typeof syncTabStatus === 'function') syncTabStatus();
  if (changed) scheduleRenderTimeline();
}

function matchElicitationOptionValue(field, rawAnswer) {
  const ans = String(rawAnswer || '').trim();
  const opts = (field && Array.isArray(field.options)) ? field.options : [];
  if (!ans || !opts.length) return null;
  const low = ans.toLowerCase();
  const exactVal = opts.find((o) => String(o.value || '').toLowerCase() === low);
  if (exactVal) return exactVal.rawValue !== undefined ? exactVal.rawValue : exactVal.value;
  if (/^\d+$/.test(ans)) {
    const idx = Number.parseInt(ans, 10) - 1;
    if (idx >= 0 && idx < opts.length) return opts[idx].rawValue !== undefined ? opts[idx].rawValue : opts[idx].value;
  }
  if (low === 'recommended' || low === 'all recommended') {
    const rec = opts.find((o) => String(o.label || '').toLowerCase().includes('(recommended)'));
    if (rec) return rec.rawValue !== undefined ? rec.rawValue : rec.value;
  }
  const exactLbl = opts.find((o) => String(o.label || '').trim().toLowerCase() === low);
  if (exactLbl) return exactLbl.rawValue !== undefined ? exactLbl.rawValue : exactLbl.value;
  const prefixMatches = opts.filter((o) => String(o.label || '').trim().toLowerCase().startsWith(low));
  if (prefixMatches.length === 1) {
    return prefixMatches[0].rawValue !== undefined ? prefixMatches[0].rawValue : prefixMatches[0].value;
  }
  return null;
}

function assignComposerFieldAnswer(content, field, otherField, rawAnswer) {
  const ans = String(rawAnswer || '').trim();
  if (!ans || !field) return false;
  if (field.fieldType === 'enum') {
    const matched = matchElicitationOptionValue(field, ans);
    if (matched !== null) { content[field.name] = matched; return true; }
    if (otherField) { content[otherField.name] = ans; return true; }
    return false;
  }
  if (field.fieldType === 'multi_enum') {
    const parts = ans.split(/[,;]+/).map((s) => s.trim()).filter(Boolean);
    const matched = parts.map((p) => matchElicitationOptionValue(field, p)).filter((v) => v !== null);
    if (matched.length && matched.length === parts.length) { content[field.name] = matched; return true; }
    if (otherField) { content[otherField.name] = ans; return true; }
    return false;
  }
  if (field.fieldType === 'boolean') {
    const low = ans.toLowerCase();
    if (['true', 'yes', 'y', '1', 'on'].includes(low)) { content[field.name] = true; return true; }
    if (['false', 'no', 'n', '0', 'off'].includes(low)) { content[field.name] = false; return true; }
    return false;
  }
  if (field.fieldType === 'integer') {
    if (!/^[+-]?\d+$/.test(ans)) return false;
    const n = Number.parseInt(ans, 10);
    if (!Number.isSafeInteger(n)) return false;
    content[field.name] = n;
    return true;
  }
  if (field.fieldType === 'number') {
    const n = Number(ans);
    if (!Number.isFinite(n)) return false;
    content[field.name] = n;
    return true;
  }
  content[field.name] = ans;
  return true;
}

function buildComposerElicitationContent(item, rawText) {
  const ans = String(rawText || '').trim();
  if (!item || item.mode !== 'form' || !ans) return null;
  const fields = Array.isArray(item.fields) ? item.fields : [];
  if (!fields.length) return null;
  const byName = new Map(fields.map((f) => [f.name, f]));
  const otherMap = new Map();
  const companionNames = new Set();
  for (const f of fields) {
    if (f.name.endsWith('_other')) {
      const base = f.name.slice(0, -6);
      if (byName.has(base)) {
        otherMap.set(base, f);
        companionNames.add(f.name);
      }
    }
  }
  const primaryFields = fields.filter((f) => !companionNames.has(f.name));
  const content = Object.create(null);

  if (primaryFields.length === 1) {
    assignComposerFieldAnswer(content, primaryFields[0], otherMap.get(primaryFields[0].name), ans);
  } else if (primaryFields.length > 1) {
    const lines = ans.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
    const hasNumbered = lines.length >= 2 && lines.every((l) => /^\d+[\.\)\:]\s*/.test(l));
    if (hasNumbered || lines.length === primaryFields.length) {
      lines.forEach((line, idx) => {
        const m = line.match(/^(\d+)[\.\)\:]\s*(.*)$/);
        const targetIdx = m ? (Number.parseInt(m[1], 10) - 1) : idx;
        const clean = m ? m[2].trim() : line;
        if (targetIdx >= 0 && targetIdx < primaryFields.length) {
          const pf = primaryFields[targetIdx];
          assignComposerFieldAnswer(content, pf, otherMap.get(pf.name), clean);
        }
      });
    } else if (/\b(all\s+)?recommended\b/i.test(ans)) {
      for (const pf of primaryFields) {
        const rec = matchElicitationOptionValue(pf, 'recommended');
        if (rec !== null) content[pf.name] = rec;
      }
    } else if (primaryFields.every((f) => !f.required) && otherMap.has(primaryFields[0].name)) {
      content[otherMap.get(primaryFields[0].name).name] = ans;
    }
  }

  if (!Object.keys(content).length) return null;
  for (const f of fields) {
    if (f.required && !(f.name in content)) return null;
  }
  return content;
}

function buildComposerPermissionAnswers(item, rawText) {
  const ans = String(rawText || '').trim();
  const qs = Array.isArray(item && item.questions) ? item.questions : [];
  if (!ans || !qs.length) return null;
  const matchQ = (q, text) => {
    const opts = (q.options || []).map((o) => ({ value: o.label, label: o.label }));
    return matchElicitationOptionValue({ options: opts }, text) || text;
  };
  const answers = {};
  if (qs.length === 1) {
    answers['0'] = matchQ(qs[0], ans);
  } else {
    const lines = ans.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
    const hasNum = lines.length >= 2 && lines.every((l) => /^\d+[\.\)\:]\s*/.test(l));
    if (hasNum || lines.length === qs.length) {
      lines.forEach((line, idx) => {
        const m = line.match(/^(\d+)[\.\)\:]\s*(.*)$/);
        const ti = m ? (Number.parseInt(m[1], 10) - 1) : idx;
        const clean = m ? m[2].trim() : line;
        if (ti >= 0 && ti < qs.length && clean) answers[String(ti)] = matchQ(qs[ti], clean);
      });
    } else if (/\b(all\s+)?recommended\b/i.test(ans)) {
      qs.forEach((q, qi) => { answers[String(qi)] = matchQ(q, 'recommended'); });
    } else {
      answers['0'] = ans;
    }
  }
  return Object.keys(answers).length ? answers : null;
}

function trySubmitPendingElicitationFromComposer(text, images, files) {
  const item = getActivePendingElicitation();
  if (!item) return null;
  if (!images.length && !files.length && text) {
    if (item.type === 'permission' && typeof respondPermission === 'function') {
      const answers = buildComposerPermissionAnswers(item, text);
      if (answers) {
        const submitOpt = (item.options || []).find((o) => String(o.kind || '').includes('allow')) || (item.options || [])[0] || null;
        return respondPermission(item, submitOpt, answers) ? 'submitted' : 'blocked';
      }
    } else {
      const content = buildComposerElicitationContent(item, text);
      if (content && typeof respondElicitation === 'function') {
        return respondElicitation(item, 'accept', content) ? 'submitted' : 'blocked';
      }
    }
  }
  const tl = $('rs-timeline');
  if (tl) tl.scrollTop = tl.scrollHeight;
  if (typeof showTransientNotice === 'function') {
    showTransientNotice('Agent is waiting for the input card above — submit or decline it first.');
  }
  return 'blocked';
}
