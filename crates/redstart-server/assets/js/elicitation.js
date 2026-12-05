function isSafeElicitationUrl(raw) {
  if (!raw || typeof raw !== 'string') return false;
  try {
    const parsed = new URL(raw.trim());
    return parsed.protocol === 'https:' || parsed.protocol === 'http:';
  } catch {
    return false;
  }
}

function parseElicitationSchemaFields(schema) {
  if (!schema || typeof schema !== 'object' || !schema.properties || typeof schema.properties !== 'object') {
    return [];
  }
  const reqSet = new Set(Array.isArray(schema.required) ? schema.required : []);
  return Object.entries(schema.properties).map(([name, prop]) => {
    const obj = (prop && typeof prop === 'object') ? prop : {};
    const title = (typeof obj.title === 'string' && obj.title.trim())
      ? obj.title.trim()
      : name.replace(/[_-]+/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase());
    const description = (typeof obj.description === 'string' && obj.description.trim()) ? obj.description.trim() : '';
    const extractOpts = (s) => {
      const variants = Array.isArray(s.oneOf) ? s.oneOf : (Array.isArray(s.anyOf) ? s.anyOf : null);
      if (variants) {
        const mapped = variants
          .filter((v) => v && typeof v === 'object' && v.const !== undefined)
          .map((v) => ({ value: String(v.const), label: String(v.title || v.const), description: v.description || '' }));
        if (mapped.length) return mapped;
      }
      if (Array.isArray(s.enum)) {
        const names = Array.isArray(s.enumNames) ? s.enumNames : [];
        return s.enum.map((v, i) => ({ value: String(v), label: String(names[i] || v), description: '' }));
      }
      return [];
    };
    let fieldType = obj.type || 'string';
    let options = [];
    if (fieldType === 'array' && obj.items && typeof obj.items === 'object') {
      options = extractOpts(obj.items);
      if (options.length) fieldType = 'multi_enum';
    } else {
      options = extractOpts(obj);
      if (options.length) fieldType = 'enum';
    }
    return {
      name,
      title,
      description,
      fieldType,
      required: reqSet.has(name),
      options,
      defaultValue: obj.default !== undefined ? obj.default : null,
    };
  });
}

function handleElicitationMessage(msg) {
  if (msg.method === 'elicitation/create' || msg.method === 'session/create_elicitation') {
    const p = msg.params || {};
    const sid = p.sessionId || state.sessionId;
    const mode = String(p.mode || (p.url ? 'url' : 'form')).toLowerCase() === 'url' ? 'url' : 'form';
    const message = (typeof p.message === 'string' && p.message.trim()) ? p.message.trim() : 'Input requested';
    const url = isSafeElicitationUrl(p.url) ? p.url.trim() : null;
    const fields = mode === 'form' ? parseElicitationSchemaFields(p.requestedSchema) : [];
    const item = {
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
    if (sid) setSessionActiveTurn(sid, 'Waiting for input…', state.activeAgentId);
    const title = typeof getSessionDisplayTitle === 'function' ? getSessionDisplayTitle(sid) : '';
    const heading = title ? `Input needed · ${title}` : 'Redstart · Input requested';
    notifyBrowserAttention(heading, message, sid, { kind: 'attention' });
    if (!sid || sid === state.sessionId) {
      const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
      targetItems.push(item);
      if (!state.isReplaying) setLiveActivity('Waiting for input…');
      scheduleRenderTimeline();
    } else {
      const bgCache = state.sessionCache.get(sid);
      if (bgCache) bgCache.items.push(item);
    }
    return true;
  }
  if (msg.method === 'elicitation/complete' && msg.params && msg.params.elicitationId) {
    const targetId = msg.params.elicitationId;
    const sid = msg.params.sessionId || state.sessionId;
    const markList = (list) => {
      if (!Array.isArray(list)) return false;
      let changed = false;
      for (const it of list) {
        if (it.type === 'elicitation' && it.elicitationId === targetId && !it.resolved) {
          it.resolved = 'Completed';
          changed = true;
        }
      }
      return changed;
    };
    const changed = markList(state.items) || (state.isReplaying && markList(state.replayBuffer));
    if (sid && sid !== state.sessionId) {
      const bg = state.sessionCache.get(sid);
      if (bg) markList(bg.items);
    }
    if (changed) scheduleRenderTimeline();
    return true;
  }
  return false;
}

function respondElicitation(item, action, content = null) {
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return;
  const result = { action };
  if (action === 'accept' && content && typeof content === 'object') {
    result.content = content;
  }
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = action === 'accept' ? 'Submitted' : (action === 'decline' ? 'Declined' : 'Cancelled');
  setLiveActivity('Working…');
  renderTimeline();
}

function buildElicitationCardNode(item, idx) {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  const badge = item.mode === 'url' ? 'External Auth / Link' : 'Input Requested';
  div.innerHTML = `<div style="display:flex;align-items:center;gap:0.45rem;"><strong>${badge}</strong></div><div>${escapeHtml(item.message)}</div>`;
  if (item.resolved) {
    div.innerHTML += `<div class="rs-muted">${escapeHtml(item.resolved)}</div>`;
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
    }
    const row = document.createElement('div');
    row.className = 'rs-chips';
    const ok = document.createElement('button');
    ok.type = 'button'; ok.className = 'rs-sm-btn'; ok.textContent = 'Continue';
    ok.onclick = () => respondElicitation(item, 'accept');
    const dec = document.createElement('button');
    dec.type = 'button'; dec.className = 'outline secondary rs-sm-btn'; dec.textContent = 'Decline';
    dec.onclick = () => respondElicitation(item, 'decline');
    const can = document.createElement('button');
    can.type = 'button'; can.className = 'outline secondary rs-sm-btn'; can.textContent = 'Cancel';
    can.onclick = () => respondElicitation(item, 'cancel');
    row.append(ok, dec, can);
    div.appendChild(row);
    return div;
  }

  const form = document.createElement('form');
  form.style.cssText = 'display:flex;flex-direction:column;gap:0.65rem;margin:0;';
  const getters = [];
  (item.fields || []).forEach((f, fIdx) => {
    const fs = document.createElement('div');
    fs.style.cssText = 'display:flex;flex-direction:column;gap:0.3rem;';
    const reqMark = f.required ? ' *' : '';
    fs.innerHTML = `<label style="margin:0;font-weight:600;font-size:0.86rem;">${escapeHtml(f.title)}${reqMark}</label>${f.description ? `<small class="rs-muted">${escapeHtml(f.description)}</small>` : ''}`;
    if (f.fieldType === 'boolean') {
      const lbl = document.createElement('label');
      lbl.style.cssText = 'display:flex;align-items:center;gap:0.5rem;margin:0;cursor:pointer;';
      const cb = document.createElement('input');
      cb.type = 'checkbox';
      cb.checked = f.defaultValue === true || f.defaultValue === 'true';
      cb.style.margin = '0';
      lbl.append(cb, document.createTextNode('Enabled'));
      fs.appendChild(lbl);
      getters.push(() => [f.name, cb.checked]);
    } else if (f.fieldType === 'enum') {
      const grp = `rs-el-${idx}-${fIdx}`;
      f.options.forEach((opt, oIdx) => {
        const lbl = document.createElement('label');
        lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.45rem;padding:0.35rem 0.5rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
        const r = document.createElement('input');
        r.type = 'radio'; r.name = grp; r.value = opt.value; r.style.marginTop = '0.2rem';
        if ((f.defaultValue != null && String(f.defaultValue) === opt.value) || (f.defaultValue == null && oIdx === 0)) r.checked = true;
        const txt = document.createElement('span');
        txt.innerHTML = `<span>${escapeHtml(opt.label)}</span>${opt.description ? `<div class="rs-muted" style="font-size:0.78rem">${escapeHtml(opt.description)}</div>` : ''}`;
        lbl.append(r, txt);
        fs.appendChild(lbl);
      });
      getters.push(() => {
        const sel = form.querySelector(`input[name="${grp}"]:checked`);
        return [f.name, sel ? sel.value : ''];
      });
    } else if (f.fieldType === 'multi_enum') {
      const grp = `rs-elm-${idx}-${fIdx}`;
      f.options.forEach((opt) => {
        const lbl = document.createElement('label');
        lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.45rem;padding:0.35rem 0.5rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
        const cb = document.createElement('input');
        cb.type = 'checkbox'; cb.name = grp; cb.value = opt.value; cb.style.marginTop = '0.2rem';
        lbl.append(cb, document.createTextNode(opt.label));
        fs.appendChild(lbl);
      });
      getters.push(() => [f.name, Array.from(form.querySelectorAll(`input[name="${grp}"]:checked`)).map((el) => el.value)]);
    } else {
      const inp = document.createElement('input');
      inp.type = (f.fieldType === 'number' || f.fieldType === 'integer') ? 'number' : 'text';
      if (f.fieldType === 'integer') inp.step = '1';
      if (f.required) inp.required = true;
      if (f.defaultValue != null) inp.value = String(f.defaultValue);
      inp.style.cssText = 'margin:0;padding:0.35rem 0.55rem;font-size:0.86rem;';
      fs.appendChild(inp);
      getters.push(() => {
        const raw = inp.value.trim();
        if (f.fieldType === 'integer') return [f.name, raw === '' ? null : parseInt(raw, 10)];
        if (f.fieldType === 'number') return [f.name, raw === '' ? null : Number(raw)];
        return [f.name, raw];
      });
    }
    form.appendChild(fs);
  });
  const row = document.createElement('div');
  row.className = 'rs-chips';
  const sub = document.createElement('button');
  sub.type = 'submit'; sub.className = 'rs-sm-btn'; sub.textContent = 'Submit';
  const dec = document.createElement('button');
  dec.type = 'button'; dec.className = 'outline secondary rs-sm-btn'; dec.textContent = 'Decline';
  dec.onclick = () => respondElicitation(item, 'decline');
  const can = document.createElement('button');
  can.type = 'button'; can.className = 'outline secondary rs-sm-btn'; can.textContent = 'Cancel';
  can.onclick = () => respondElicitation(item, 'cancel');
  row.append(sub, dec, can);
  form.appendChild(row);
  form.onsubmit = (ev) => {
    ev.preventDefault();
    const content = {};
    for (const getVal of getters) {
      const [k, v] = getVal();
      if (v !== null && v !== '') content[k] = v;
    }
    respondElicitation(item, 'accept', content);
  };
  div.appendChild(form);
  return div;
}

function applyPushQueueUpdate(sid, items) {
  if (!sid || !Array.isArray(items)) return;
  state.promptQueues.set(sid, items.map((r) => ({
    id: r.id,
    text: r.text || '',
    displayLabel: r.displayLabel || r.display_label || r.text || '',
    attachmentCount: Number(r.attachmentCount ?? r.attachment_count ?? 0),
    images: [],
    files: [],
  })));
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
  const label = (typeof freed === 'number' && freed > 0)
    ? `${summary} · freed ${typeof formatShortTokens === 'function' ? formatShortTokens(freed) : freed} tok`
    : summary;
  const divider = { type: 'divider', label };
  if (!sid || sid === state.sessionId) {
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    targetItems.push(divider);
    scheduleRenderTimeline();
  } else {
    const bgCache = state.sessionCache.get(sid);
    if (bgCache) bgCache.items.push(divider);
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
  setSessionActiveTurn(sid, 'Compacting context…', state.activeAgentId);
  setLiveActivity('Compacting context…');
  try {
    await rpcCall('session/compact', { sessionId: sid });
  } catch (err) {
    const msg = String((err && err.message) || 'Compaction failed');
    state.items.push({ type: 'agent', thought: '', body: `Error compacting context: ${msg}` });
    scheduleRenderTimeline();
  } finally {
    if (state.sessionId === sid) setLiveActivity(null);
    syncActiveTurns();
  }
}
