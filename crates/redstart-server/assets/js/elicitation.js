const ELICIT_FORBIDDEN_URL_RE = /[\u0000-\u0020\u007F-\u009F\u202A-\u202E\u2066-\u2069\\]/;
const ELICIT_UNSAFE_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

function normalizeSafeElicitationUrl(raw) {
  if (!raw || typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 2048 || ELICIT_FORBIDDEN_URL_RE.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') return null;
    if (!parsed.hostname || parsed.username || parsed.password) return null;
    const afterScheme = trimmed.slice(trimmed.indexOf('://') + 3);
    const authority = afterScheme.split(/[/?#]/)[0] || '';
    if (!authority || authority.includes('@')) return null;
    return parsed.href;
  } catch {
    return null;
  }
}

function parseElicitationSchemaFields(schema) {
  if (!schema || typeof schema !== 'object' || !schema.properties || typeof schema.properties !== 'object') {
    return [];
  }
  const reqSet = new Set(Array.isArray(schema.required) ? schema.required : []);
  return Object.entries(schema.properties).slice(0, 32).map(([name, prop]) => {
    const obj = (prop && typeof prop === 'object') ? prop : {};
    const title = (typeof obj.title === 'string' && obj.title.trim())
      ? obj.title.trim().slice(0, 512)
      : name.replace(/[_-]+/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase()).slice(0, 512);
    const description = (typeof obj.description === 'string' && obj.description.trim())
      ? obj.description.trim().slice(0, 512) : '';
    const extractOpts = (s) => {
      const variants = Array.isArray(s.oneOf) ? s.oneOf : (Array.isArray(s.anyOf) ? s.anyOf : null);
      if (variants) {
        const mapped = variants
          .slice(0, 64)
          .filter((v) => v && typeof v === 'object' && v.const !== undefined)
          .map((v) => ({ value: String(v.const), rawValue: v.const, label: String(v.title || v.const).slice(0, 512), description: String(v.description || '').slice(0, 512) }));
        if (mapped.length) return mapped;
      }
      if (Array.isArray(s.enum)) {
        const names = Array.isArray(s.enumNames) ? s.enumNames : [];
        return s.enum.slice(0, 64).map((v, i) => ({ value: String(v), rawValue: v, label: String(names[i] || v).slice(0, 512), description: '' }));
      }
      return [];
    };
    let fieldType = Array.isArray(obj.type)
      ? (obj.type.find((t) => typeof t === 'string' && t !== 'null') || 'string')
      : (typeof obj.type === 'string' ? obj.type : 'string');
    let options = [];
    if (fieldType === 'array' && obj.items && typeof obj.items === 'object') {
      options = extractOpts(obj.items);
      if (options.length) fieldType = 'multi_enum';
    } else {
      options = extractOpts(obj);
      if (options.length) fieldType = 'enum';
    }
    return {
      name: String(name).slice(0, 512),
      title,
      description,
      fieldType,
      required: reqSet.has(name),
      options,
      defaultValue: obj.default !== undefined ? obj.default : null,
    };
  });
}

function trackPendingElicitation(sid, item) {
  if (!sid || !state.pendingElicitations) return item;
  const list = state.pendingElicitations.get(sid) || [];
  const existing = list.find((e) => !e.resolved && e.requestId === item.requestId);
  if (existing) return existing;
  list.push(item);
  state.pendingElicitations.set(sid, list);
  return item;
}

function removePendingElicitation(sid, predicate) {
  if (!sid || !state.pendingElicitations) return;
  const list = state.pendingElicitations.get(sid);
  if (!Array.isArray(list)) return;
  const next = list.filter((e) => !predicate(e));
  if (next.length) state.pendingElicitations.set(sid, next);
  else state.pendingElicitations.delete(sid);
}

function attachPendingElicitations(items, sessionId) {
  const pending = sessionId && state.pendingElicitations && state.pendingElicitations.get(sessionId);
  if (Array.isArray(pending) && pending.length) {
    for (const e of pending) {
      if (!e.resolved && !items.some((i) => i.type === 'elicitation' && !i.resolved && i.requestId === e.requestId)) {
        items.push(e);
      }
    }
  }
  return items;
}

function parseElicitationRequestFrame(msg, fallbackSid) {
  if (!msg || (msg.method !== 'elicitation/create' && msg.method !== 'session/create_elicitation')) return null;
  if (typeof msg.id !== 'string' && typeof msg.id !== 'number') return null;
  const p = msg.params || {};
  const sid = p.sessionId || fallbackSid || state.sessionId;
  const mode = String(p.mode || (p.url ? 'url' : 'form')).toLowerCase() === 'url' ? 'url' : 'form';
  const message = (typeof p.message === 'string' && p.message.trim())
    ? p.message.trim().slice(0, 2048) : 'Input requested';
  const url = normalizeSafeElicitationUrl(p.url);
  const fields = mode === 'form' ? parseElicitationSchemaFields(p.requestedSchema) : [];
  return {
    type: 'elicitation',
    sessionId: sid,
    requestId: msg.id,
    mode,
    message,
    elicitationId: p.elicitationId || null,
    url,
    fields,
    resolved: null,
  };
}

function handleElicitationMessage(msg) {
  if (msg.method === 'elicitation/create' || msg.method === 'session/create_elicitation') {
    const item = parseElicitationRequestFrame(msg, state.sessionId);
    if (!item) return true;
    const sid = item.sessionId;
    if (sid && typeof unmarkInteractiveResolved === 'function') {
      unmarkInteractiveResolved(sid, 'e', item.requestId);
      if (item.elicitationId) unmarkInteractiveResolved(sid, 'eid', item.elicitationId);
    }
    const tracked = sid ? trackPendingElicitation(sid, item) : item;
    if (sid) setSessionActiveTurn(sid, 'Waiting for input…', state.activeAgentId);
    const title = typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(sid) : '';
    const heading = title ? `Input needed · ${title}` : 'Redstart · Input requested';
    notifyBrowserAttention(heading, tracked.message, sid, { kind: 'attention' });
    if (!sid || sid === state.sessionId) {
      state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
      const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
      if (!targetItems.some((i) => i.type === 'elicitation' && !i.resolved && i.requestId === tracked.requestId)) targetItems.push(tracked);
      if (!state.isReplaying) setLiveActivity('Waiting for input…');
      if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
      scheduleRenderTimeline();
    } else {
      const bgCache = state.sessionCache.get(sid);
      if (bgCache && !bgCache.items.some((i) => i.type === 'elicitation' && !i.resolved && i.requestId === tracked.requestId)) bgCache.items.push(tracked);
    }
    return true;
  }
  if (msg.method === 'elicitation/complete' && msg.params && msg.params.elicitationId) {
    const targetId = msg.params.elicitationId;
    const sid = msg.params.sessionId || state.sessionId;
    if (sid) {
      if (typeof markInteractiveResolved === 'function') {
        markInteractiveResolved(sid, 'eid', targetId);
        for (const e of (state.pendingElicitations?.get(sid) || [])) {
          if (e && e.elicitationId === targetId) markInteractiveResolved(sid, 'e', e.requestId);
        }
      }
      removePendingElicitation(sid, (e) => e.elicitationId === targetId);
      if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(sid);
    }
    if (!sid || sid === state.sessionId) state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
    const changed = typeof markInteractiveItemsResolvedForSession === 'function'
      ? markInteractiveItemsResolvedForSession(
        sid,
        (it) => it.type === 'elicitation' && it.elicitationId === targetId,
        'Completed',
        (it) => { if (sid && typeof markInteractiveResolved === 'function') markInteractiveResolved(sid, 'e', it.requestId); },
      )
      : false;
    if (typeof resumeWaitingActivityIfIdle === 'function') resumeWaitingActivityIfIdle(sid);
    if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
    if (typeof syncTabStatus === 'function') syncTabStatus();
    if (changed) scheduleRenderTimeline();
    return true;
  }
  return false;
}

function respondElicitation(item, action, content = null) {
  if (!item || item.resolved) return false;
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
    if (typeof showTransientNotice === 'function') showTransientNotice('Disconnected — reconnect before responding.', 4000);
    return false;
  }
  const result = { action };
  if (action === 'accept' && content && typeof content === 'object') {
    result.content = content;
  }
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = action === 'accept' ? 'Submitted' : (action === 'decline' ? 'Declined' : 'Cancelled');
  const sid = item.sessionId || state.sessionId;
  if (sid) {
    if (typeof markInteractiveResolved === 'function') {
      markInteractiveResolved(sid, 'e', item.requestId);
      if (item.elicitationId) markInteractiveResolved(sid, 'eid', item.elicitationId);
    }
    removePendingElicitation(sid, (e) => e.requestId === item.requestId);
    if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(sid);
  }
  if (typeof markInteractiveItemsResolvedForSession === 'function') {
    markInteractiveItemsResolvedForSession(sid, (it) => it.type === 'elicitation' && it.requestId === item.requestId, item.resolved);
  }
  if (!sid || sid === state.sessionId) state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
  setLiveActivity(action === 'accept' ? 'Working…' : (state.isGenerating ? 'Working…' : null));
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (typeof syncTabStatus === 'function') syncTabStatus();
  renderTimeline();
  return true;
}

function buildElicitationCardNode(item, idx) {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  const badge = item.mode === 'url' ? 'External Auth / Link' : 'Input Requested';
  const icon = item.mode === 'url' ? 'externalLink' : 'helpCircle';
  div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${lucideSvg(icon, 14)}${badge}</span></div><div class="rs-q-prompt">${escapeHtml(item.message)}</div>`;
  if (item.resolved) {
    div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>${escapeHtml(item.resolved)}</span></div>`;
    return div;
  }
  if (item.mode === 'url') {
    if (item.url) {
      let hostLabel = item.url;
      try { hostLabel = new URL(item.url).host; } catch {}
      const linkRow = document.createElement('div');
      linkRow.style.cssText = 'display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap;';
      const a = document.createElement('a');
      a.href = item.url;
      a.target = '_blank';
      a.rel = 'noopener noreferrer';
      a.className = 'rs-sm-btn';
      a.style.cssText = 'display:inline-flex;align-items:center;gap:0.35rem;text-decoration:none;';
      a.innerHTML = `${lucideSvg('externalLink', 13)}<span>Open ${escapeHtml(hostLabel)}</span>`;
      linkRow.appendChild(a);
      div.appendChild(linkRow);
    } else {
      const warn = document.createElement('div');
      warn.className = 'rs-muted';
      warn.style.fontSize = '0.8rem';
      warn.textContent = 'Link unavailable or blocked for safety.';
      div.appendChild(warn);
    }
    const row = document.createElement('div');
    row.className = 'rs-q-actions';
    const can = document.createElement('button');
    can.type = 'button'; can.className = 'outline secondary rs-q-cancel'; can.textContent = 'Cancel';
    can.onclick = () => respondElicitation(item, 'cancel');
    const dec = document.createElement('button');
    dec.type = 'button'; dec.className = 'outline secondary rs-q-cancel'; dec.textContent = 'Decline';
    dec.onclick = () => respondElicitation(item, 'decline');
    const ok = document.createElement('button');
    ok.type = 'button'; ok.className = 'rs-q-submit'; ok.innerHTML = `${lucideSvg('check', 14)}<span>Continue</span>`;
    ok.onclick = () => respondElicitation(item, 'accept');
    row.append(can, dec, ok);
    div.appendChild(row);
    return div;
  }

  const form = document.createElement('form');
  form.noValidate = true;
  form.className = 'rs-q-form';
  const errEl = document.createElement('div');
  errEl.style.cssText = 'color:#f87171;font-size:0.8rem;';
  errEl.hidden = true;
  const getters = [];
  (item.fields || []).forEach((f, fIdx) => {
    const fs = document.createElement('div');
    fs.className = 'rs-q-section';
    const reqMark = f.required ? ' *' : '';
    fs.innerHTML = `<label class="rs-q-prompt" style="margin:0;font-size:0.9rem;">${escapeHtml(f.title)}${reqMark}</label>${f.description ? `<small class="rs-muted">${escapeHtml(f.description)}</small>` : ''}`;
    if (f.fieldType === 'boolean') {
      const lbl = document.createElement('label');
      lbl.className = 'rs-q-option rs-q-other';
      const cb = document.createElement('input');
      cb.type = 'checkbox';
      cb.checked = f.defaultValue === true || String(f.defaultValue || '').toLowerCase() === 'true';
      lbl.append(cb, document.createTextNode('Enabled'));
      fs.appendChild(lbl);
      getters.push(() => ({ name: f.name, hasValue: true, value: cb.checked }));
    } else if (f.fieldType === 'enum') {
      const grp = `rs-el-${idx}-${fIdx}`;
      const optMap = new Map();
      const wrap = document.createElement('div');
      wrap.className = 'rs-q-options';
      f.options.forEach((opt, oIdx) => {
        const key = String(oIdx);
        optMap.set(key, opt.rawValue !== undefined ? opt.rawValue : opt.value);
        const lbl = document.createElement('label');
        lbl.className = 'rs-q-option';
        const r = document.createElement('input');
        r.type = 'radio'; r.name = grp; r.value = key;
        if (f.required) r.required = true;
        if ((f.defaultValue != null && String(f.defaultValue) === opt.value) || (f.required && f.defaultValue == null && oIdx === 0)) r.checked = true;
        const txt = document.createElement('span');
        txt.className = 'rs-q-option-body';
        txt.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''}`;
        const keyBadge = document.createElement('span');
        keyBadge.className = 'rs-q-key';
        keyBadge.textContent = String(oIdx + 1);
        lbl.append(r, txt, keyBadge);
        wrap.appendChild(lbl);
      });
      fs.appendChild(wrap);
      getters.push(() => {
        const sel = form.querySelector(`input[name="${grp}"]:checked`);
        if (!sel) return f.required ? { error: `Please select ${f.title}.` } : { name: f.name, hasValue: false };
        return { name: f.name, hasValue: true, value: optMap.get(sel.value) };
      });
    } else if (f.fieldType === 'multi_enum') {
      const grp = `rs-elm-${idx}-${fIdx}`;
      const optMap = new Map();
      const defArr = Array.isArray(f.defaultValue) ? new Set(f.defaultValue.map(String)) : new Set();
      const wrap = document.createElement('div');
      wrap.className = 'rs-q-options';
      f.options.forEach((opt, oIdx) => {
        const key = String(oIdx);
        optMap.set(key, opt.rawValue !== undefined ? opt.rawValue : opt.value);
        const lbl = document.createElement('label');
        lbl.className = 'rs-q-option';
        const cb = document.createElement('input');
        cb.type = 'checkbox'; cb.name = grp; cb.value = key;
        if (defArr.has(opt.value)) cb.checked = true;
        const txt = document.createElement('span');
        txt.className = 'rs-q-option-body';
        txt.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''}`;
        lbl.append(cb, txt);
        wrap.appendChild(lbl);
      });
      fs.appendChild(wrap);
      getters.push(() => {
        const vals = Array.from(form.querySelectorAll(`input[name="${grp}"]:checked`)).map((el) => optMap.get(el.value));
        if (f.required && !vals.length) return { error: `Please select at least one option for ${f.title}.` };
        return { name: f.name, hasValue: vals.length > 0, value: vals };
      });
    } else {
      const inp = document.createElement('input');
      inp.type = (f.fieldType === 'number' || f.fieldType === 'integer') ? 'number' : 'text';
      inp.className = 'rs-q-text-input';
      if (f.fieldType === 'integer') inp.step = '1';
      else if (f.fieldType === 'number') inp.step = 'any';
      if (f.required) inp.required = true;
      if (f.defaultValue != null) inp.value = String(f.defaultValue);
      fs.appendChild(inp);
      getters.push(() => {
        const raw = inp.value.trim();
        if (raw === '') return f.required ? { error: `${f.title} is required.` } : { name: f.name, hasValue: false };
        if (f.fieldType === 'integer') {
          if (!/^-?\d+$/.test(raw)) return { error: `${f.title} must be a whole number.` };
          const n = Number(raw);
          if (!Number.isSafeInteger(n)) return { error: `${f.title} is out of range.` };
          return { name: f.name, hasValue: true, value: n };
        }
        if (f.fieldType === 'number') {
          const n = Number(raw);
          if (!Number.isFinite(n)) return { error: `${f.title} must be a valid number.` };
          return { name: f.name, hasValue: true, value: n };
        }
        return { name: f.name, hasValue: true, value: raw };
      });
    }
    form.appendChild(fs);
  });
  form.appendChild(errEl);
  const row = document.createElement('div');
  row.className = 'rs-q-actions';
  const can = document.createElement('button');
  can.type = 'button'; can.className = 'outline secondary rs-q-cancel'; can.textContent = 'Cancel';
  can.onclick = () => respondElicitation(item, 'cancel');
  const dec = document.createElement('button');
  dec.type = 'button'; dec.className = 'outline secondary rs-q-cancel'; dec.textContent = 'Decline';
  dec.onclick = () => respondElicitation(item, 'decline');
  const sub = document.createElement('button');
  sub.type = 'submit'; sub.className = 'rs-q-submit'; sub.innerHTML = `${lucideSvg('check', 14)}<span>Submit</span>`;
  row.append(can, dec, sub);
  form.appendChild(row);
  form.onsubmit = (ev) => {
    ev.preventDefault();
    errEl.hidden = true;
    const content = Object.create(null);
    for (const getVal of getters) {
      const res = getVal();
      if (res.error) {
        errEl.textContent = res.error;
        errEl.hidden = false;
        return;
      }
      if (res.hasValue && res.name && !ELICIT_UNSAFE_KEYS.has(res.name)) {
        content[res.name] = res.value;
      }
    }
    respondElicitation(item, 'accept', content);
  };
  div.appendChild(form);
  return div;
}

function applyPushQueueUpdate(sid, items) {
  if (!sid || !Array.isArray(items)) return;
  if (state.queueFetchSeq) {
    state.queueFetchSeq.set(sid, (state.queueFetchSeq.get(sid) || 0) + 1);
  }
  const serverItems = items.map((r) => ({
    id: r.id,
    text: r.text || '',
    displayLabel: r.displayLabel || r.display_label || r.text || '',
    attachmentCount: Number(r.attachmentCount ?? r.attachment_count ?? 0),
    images: [],
    files: [],
  }));
  const merged = typeof mergeServerQueueWithLocalPending === 'function'
    ? mergeServerQueueWithLocalPending(sid, serverItems)
    : serverItems;
  state.promptQueues.set(sid, merged);
  if (state.sessionId === sid && typeof renderPromptQueue === 'function') {
    renderPromptQueue();
  }
}

function applyInlineAvailableCommands(rawCommands) {
  if (!Array.isArray(rawCommands) || !rawCommands.length) return;
  const mapped = rawCommands.map((c) => ({
    name: String((c && c.name) || '').startsWith('/') ? String(c.name) : `/${(c && c.name) || ''}`,
    description: (c && c.description) || '',
  })).filter((c) => c.name.length > 1);
  if (mapped.length) {
    state.slashCommands = mapped;
    if (typeof renderSlashPopup === 'function') renderSlashPopup();
  }
}

function handleCompactionUpdate(sid, u) {
  const summary = (u && (u.summary || u.message)) || 'Context compacted';
  const freed = u && (u.freedTokens ?? u.tokensFreed ?? u.freed_tokens);
  const hasFreed = typeof freed === 'number' && Number.isFinite(freed) && freed > 0;
  const label = hasFreed
    ? `${summary} · freed ${typeof formatShortTokens === 'function' ? formatShortTokens(freed) : freed} tok`
    : summary;
  const pushOrMerge = (list) => {
    const last = list[list.length - 1];
    if (last && last.type === 'divider') {
      if (hasFreed || !String(last.label || '').includes('freed')) last.label = label;
    } else {
      list.push({ type: 'divider', label });
    }
  };
  if (!sid || sid === state.sessionId) {
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    pushOrMerge(targetItems);
    if (hasFreed && state.usage && state.usage.hasUsed) {
      state.usage.used = Math.max(0, state.usage.used - freed);
      if (typeof renderUsagePill === 'function') renderUsagePill();
    }
    scheduleRenderTimeline();
  } else {
    const bgCache = state.sessionCache.get(sid);
    if (bgCache) pushOrMerge(bgCache.items);
  }
}

function buildDividerNode(item) {
  const div = document.createElement('div');
  div.className = 'rs-mono rs-muted';
  div.style.cssText = 'display:flex;align-items:center;gap:0.6rem;margin:0.45rem 0;font-size:0.74rem;';
  div.innerHTML = `<span style="flex:1;height:1px;background:var(--rs-border);"></span><span style="display:inline-flex;align-items:center;gap:0.35rem;">${lucideSvg('minimize2', 12)}${escapeHtml(item.label || 'Context compacted')}</span><span style="flex:1;height:1px;background:var(--rs-border);"></span>`;
  return div;
}

async function compactCurrentSession() {
  if (!state.sessionId || !state.ws || state.ws.readyState !== WebSocket.OPEN) return;
  const sid = state.sessionId;
  if (state.isGenerating || state.activeTurns.has(sid)) {
    showTransientNotice('Wait for the current turn to finish before compacting.');
    return;
  }
  setSessionActiveTurn(sid, 'Compacting context…', state.activeAgentId);
  setLiveActivity('Compacting context…');
  try {
    await rpcCall('session/compact', { sessionId: sid });
  } catch (err) {
    const msg = String((err && err.message) || 'Compaction failed');
    if (msg !== 'Connection switched' && msg !== 'Disconnected' && msg !== 'Reconnecting' && state.sessionId === sid) {
      state.items.push({ type: 'agent', thought: '', body: `Error compacting context: ${msg}` });
      scheduleRenderTimeline();
    }
  } finally {
    if (typeof clearSessionActiveTurn === 'function') clearSessionActiveTurn(sid);
    if (state.sessionId === sid) setLiveActivity(null);
    if (typeof saveSessionCache === 'function') saveSessionCache();
    syncActiveTurns();
  }
}
