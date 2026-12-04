const RECENT_SESSION_LIMIT = 5;

function normalizeSession(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const sessionId = raw.sessionId || raw.id;
  if (!sessionId) return null;
  return { ...raw, sessionId };
}

function upsertLocalSession(sessionId, patch = {}, bumpRecency = false) {
  if (!sessionId) return;
  if (bumpRecency) {
    state.recentOrder.set(sessionId, Date.now());
  }
  const idx = state.sessions.findIndex((s) => s.sessionId === sessionId);
  if (idx >= 0) {
    const existing = state.sessions[idx];
    state.sessions[idx] = {
      ...existing,
      ...patch,
      sessionId,
      title: patch.title !== undefined ? patch.title : existing.title,
      cwd: patch.cwd !== undefined ? patch.cwd : existing.cwd,
    };
  } else {
    state.sessions.unshift({
      sessionId,
      title: patch.title || null,
      cwd: patch.cwd || state.cwd || null,
    });
  }
  renderSessions();
}

function sessionRecencyScore(s) {
  const localTs = state.recentOrder.get(s.sessionId) || 0;
  if (localTs) return localTs;
  const m = state.meta[s.sessionId] || {};
  const rawTs = s.updatedAt || s.updated_at || s.createdAt || s.created_at || (m.updated_at ? m.updated_at * 1000 : 0);
  if (typeof rawTs === 'number' && Number.isFinite(rawTs)) return rawTs > 1e12 ? rawTs : rawTs * 1000;
  if (typeof rawTs === 'string' && rawTs) {
    const parsed = Date.parse(rawTs);
    if (!Number.isNaN(parsed)) return parsed;
  }
  return 0;
}

function respondPermission(item, opt, answers) {
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return;
  const outcome = opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
  const result = answers && Object.keys(answers).length ? { outcome, answers } : { outcome };
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = answers && Object.keys(answers).length
    ? Object.values(answers).join(' · ')
    : (opt ? opt.name : 'Denied');
  const permSid = item.sessionId || state.sessionId;
  if (permSid && state.pendingPermissions.has(permSid)) {
    const rem = state.pendingPermissions.get(permSid).filter((p) => p.requestId !== item.requestId);
    if (rem.length) state.pendingPermissions.set(permSid, rem);
    else {
      state.pendingPermissions.delete(permSid);
      if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(permSid);
    }
  } else if (permSid && typeof clearSessionNeedsInput === 'function') {
    clearSessionNeedsInput(permSid);
  }
  if (opt || (answers && Object.keys(answers).length)) setLiveActivity('Working…');
  else if (typeof syncTabStatus === 'function') syncTabStatus();
  renderTimeline();
}

function setSessionFilter(filterName) {
  state.filter = filterName;
  $('rs-filter-chips').querySelectorAll('.rs-chip').forEach((c) => {
    c.classList.toggle('active', c.dataset.filter === filterName);
  });
  renderSessions();
}

let sessionListDelegated = false;
function ensureSessionListDelegation(list) {
  if (sessionListDelegated || !list) return;
  sessionListDelegated = true;
  list.addEventListener('click', async (ev) => {
    const moreBtn = ev.target.closest('.rs-session-more-btn');
    if (moreBtn) {
      setSessionFilter('all');
      return;
    }
    const row = ev.target.closest('.rs-session-row[data-session-id]');
    if (!row) return;
    const sid = row.dataset.sessionId;
    if (!sid) return;
    const pinBtn = ev.target.closest('button[data-action="pin"]');
    if (pinBtn) {
      ev.stopPropagation();
      const m = state.meta[sid] || {};
      await updateMeta(sid, { pinned: !m.pinned });
      return;
    }
    const archBtn = ev.target.closest('button[data-action="archive"]');
    if (archBtn) {
      ev.stopPropagation();
      const m = state.meta[sid] || {};
      await updateMeta(sid, { archived: !m.archived });
      return;
    }
    const target = state.sessions.find((x) => x.sessionId === sid) || { sessionId: sid };
    shell.classList.remove('show-mobile-sidebar');
    selectSession(target);
  });
}

function renderSessions() {
  const list = $('rs-session-list');
  ensureSessionListDelegation(list);
  const q = state.searchQuery.trim().toLowerCase();
  const matched = state.sessions.filter((s) => {
    const m = state.meta[s.sessionId] || {};
    if (q) {
      return (s.title || '').toLowerCase().includes(q)
        || (s.cwd || '').toLowerCase().includes(q)
        || (s.sessionId || '').toLowerCase().includes(q)
        || Boolean(state.searchSnippets[s.sessionId]);
    }
    if (state.filter === 'recent') return !m.archived;
    if (state.filter === 'pinned') return Boolean(m.pinned) && !m.archived;
    if (state.filter === 'archived') return Boolean(m.archived);
    return true;
  }).map((s, idx) => ({ s, idx })).sort((a, b) => {
    const pinDiff = Number(Boolean((state.meta[b.s.sessionId] || {}).pinned)) - Number(Boolean((state.meta[a.s.sessionId] || {}).pinned));
    if (pinDiff !== 0) return pinDiff;
    const recDiff = sessionRecencyScore(b.s) - sessionRecencyScore(a.s);
    if (recDiff !== 0) return recDiff;
    return a.idx - b.idx;
  }).map((x) => x.s);

  const isCappedRecent = !q && state.filter === 'recent' && matched.length > RECENT_SESSION_LIMIT;
  const visible = isCappedRecent ? matched.slice(0, RECENT_SESSION_LIMIT) : matched;
  if (isCappedRecent && state.sessionId && !visible.some((s) => s.sessionId === state.sessionId)) {
    const current = matched.find((s) => s.sessionId === state.sessionId);
    if (current) visible.push(current);
  }

  if (!visible.length) {
    const emptyMsg = q
      ? 'No sessions match.'
      : (state.filter === 'archived'
        ? 'No archived sessions.'
        : (state.filter === 'pinned' ? 'No pinned sessions.' : 'No recent sessions yet.'));
    const html = `<div class="rs-muted" style="padding:0.5rem">${emptyMsg}</div>`;
    if (list.innerHTML !== html) list.innerHTML = html;
    return;
  }

  // Index existing session rows by sessionId so live badge updates patch in-place
  // without tearing down DOM nodes mid-click.
  const existingRows = new Map();
  list.querySelectorAll(':scope > .rs-session-row[data-session-id]').forEach((el) => {
    existingRows.set(el.dataset.sessionId, el);
  });
  let moreBtn = list.querySelector(':scope > .rs-session-more-btn');
  // Remove any non-row placeholder (e.g. "Connecting…")
  Array.from(list.children).forEach((ch) => {
    if (!ch.classList.contains('rs-session-row') && !ch.classList.contains('rs-session-more-btn')) {
      ch.remove();
    }
  });

  const desiredIds = new Set(visible.map((s) => s.sessionId));
  existingRows.forEach((el, sid) => {
    if (!desiredIds.has(sid)) {
      el.remove();
      existingRows.delete(sid);
    }
  });

  let cursor = list.firstElementChild;
  for (const s of visible) {
    const m = state.meta[s.sessionId] || {};
    let row = existingRows.get(s.sessionId);
    if (!row) {
      row = document.createElement('div');
      row.className = 'rs-session-row';
      row.dataset.sessionId = s.sessionId;
      row.innerHTML = `<div class="rs-session-meta"><div class="rs-session-title"></div><div class="rs-session-live" hidden></div><div class="rs-session-snippet" hidden></div></div><div class="rs-row-actions"><button type="button" class="rs-mini-icon-btn" data-action="pin"></button><button type="button" class="rs-mini-icon-btn" data-action="archive"></button></div>`;
    }
    row.classList.toggle('active', s.sessionId === state.sessionId);

    const title = s.title || (m.title && m.title.trim()) || (s.sessionId === state.sessionId ? 'New session' : s.sessionId.slice(0, 12));
    const pinPrefix = m.pinned ? `<span style="color:var(--rs-accent);margin-right:0.25rem">${lucideSvg('pin', 12)}</span>` : '';
    const titleHtml = `${pinPrefix}${escapeHtml(title)}`;
    const titleEl = row.querySelector('.rs-session-title');
    if (titleEl && titleEl.innerHTML !== titleHtml) titleEl.innerHTML = titleHtml;

    const activeTurn = state.activeTurns.get(s.sessionId);
    const liveEl = row.querySelector('.rs-session-live');
    if (liveEl) {
      if (activeTurn) {
        const liveHtml = `<span class="rs-live-dot" aria-hidden="true"></span><span>${escapeHtml(activeTurn.label || 'Working…')}</span>`;
        if (liveEl.innerHTML !== liveHtml) liveEl.innerHTML = liveHtml;
        liveEl.hidden = false;
      } else {
        if (!liveEl.hidden) liveEl.hidden = true;
      }
    }

    const snippet = state.searchSnippets[s.sessionId] || '';
    const snipEl = row.querySelector('.rs-session-snippet');
    if (snipEl) {
      if (snippet) {
        if (snipEl.textContent !== snippet) snipEl.textContent = snippet;
        snipEl.hidden = false;
      } else {
        if (!snipEl.hidden) snipEl.hidden = true;
      }
    }

    const pinBtn = row.querySelector('button[data-action="pin"]');
    if (pinBtn) {
      pinBtn.classList.toggle('active', Boolean(m.pinned));
      const pinTitle = m.pinned ? 'Unpin session' : 'Pin session';
      if (pinBtn.title !== pinTitle) {
        pinBtn.title = pinTitle;
        pinBtn.innerHTML = lucideSvg('pin', 14);
      } else if (!pinBtn.innerHTML) {
        pinBtn.innerHTML = lucideSvg('pin', 14);
      }
    }
    const archBtn = row.querySelector('button[data-action="archive"]');
    if (archBtn) {
      const archTitle = m.archived ? 'Restore session' : 'Archive session';
      if (archBtn.title !== archTitle || !archBtn.innerHTML) {
        archBtn.title = archTitle;
        archBtn.innerHTML = lucideSvg(m.archived ? 'archiveRestore' : 'archive', 14);
      }
    }

    if (row !== cursor) {
      list.insertBefore(row, cursor);
    } else {
      cursor = cursor.nextElementSibling;
    }
  }

  if (isCappedRecent) {
    if (!moreBtn) {
      moreBtn = document.createElement('button');
      moreBtn.type = 'button';
      moreBtn.className = 'rs-session-more-btn';
    }
    const label = `Show all (${matched.length})…`;
    if (moreBtn.textContent !== label) moreBtn.textContent = label;
    if (moreBtn !== list.lastElementChild) list.appendChild(moreBtn);
  } else if (moreBtn) {
    moreBtn.remove();
  }
  if (typeof syncTabStatus === 'function') syncTabStatus();
}

async function updateMeta(sessionId, patch) {
  const res = await apiPost('/api/meta', { session_id: sessionId, ...patch });
  state.meta[sessionId] = res;
  renderSessions();
}

function renderConfigOptions() {
  const wrap = $('rs-config-chips');
  const valid = (state.configOptions || []).filter((o) => o && o.options && o.options.length);
  const existing = new Map();
  wrap.querySelectorAll(':scope > select[data-config-id]').forEach((el) => {
    existing.set(el.dataset.configId, el);
  });
  const desiredIds = new Set(valid.map((o) => String(o.id)));
  existing.forEach((el, id) => {
    if (!desiredIds.has(id)) {
      el.remove();
      existing.delete(id);
    }
  });
  let cursor = wrap.firstElementChild;
  for (const opt of valid) {
    const id = String(opt.id);
    let sel = existing.get(id);
    if (!sel) {
      sel = document.createElement('select');
      sel.dataset.configId = id;
      sel.onchange = async () => {
        const sid = state.sessionId;
        if (!sid) return;
        try {
          const r = await rpcCall('session/set_config_option', { sessionId: sid, configId: id, value: sel.value });
          if (state.sessionId === sid && r && r.configOptions) { state.configOptions = r.configOptions; renderConfigOptions(); }
        } catch {}
      };
    }
    sel.title = opt.name;
    const optSig = opt.options.map((ch) => `${ch.value}:${opt.name}:${ch.name}`).join('|');
    if (sel.dataset.optSig !== optSig && document.activeElement !== sel) {
      sel.dataset.optSig = optSig;
      sel.innerHTML = '';
      for (const ch of opt.options) {
        const o = document.createElement('option');
        o.value = ch.value;
        o.textContent = `${opt.name}: ${ch.name}`;
        sel.appendChild(o);
      }
    }
    if (document.activeElement !== sel && opt.currentValue !== undefined && sel.value !== String(opt.currentValue)) {
      sel.value = String(opt.currentValue);
    }
    if (sel !== cursor) {
      wrap.insertBefore(sel, cursor);
    } else {
      cursor = cursor.nextElementSibling;
    }
  }
}


let dirBrowserDelegated = false;

function ensureDirBrowserDelegation() {
  if (dirBrowserDelegated) return;
  const listEl = $('rs-dir-list');
  if (!listEl) return;
  dirBrowserDelegated = true;
  listEl.addEventListener('click', (ev) => {
    const row = ev.target.closest('button.rs-dir-row[data-dir-path]');
    if (row) {
      $('rs-new-cwd-input').value = row.dataset.dirPath || '';
    }
  });
  listEl.addEventListener('dblclick', (ev) => {
    const row = ev.target.closest('button.rs-dir-row[data-dir-path]');
    if (row) {
      $('rs-new-cwd-input').value = row.dataset.dirPath || '';
      $('rs-new-session-form').requestSubmit();
    }
  });
  document.body.addEventListener('htmx:afterSwap', (ev) => {
    if (!ev.detail || !ev.detail.target || ev.detail.target.id !== 'rs-dir-list') return;
    const curEl = $('rs-dir-current');
    const parentDir = (curEl && curEl.dataset.parentDir) || '';
    const entries = Array.from(listEl.querySelectorAll('button.rs-dir-row[data-dir-path]'))
      .map((btn) => ({ path: btn.dataset.dirPath || '' }));
    state.dirListing = {
      current_dir: (curEl && curEl.textContent) || '/',
      parent_dir: parentDir || null,
      entries,
    };
    const upBtn = $('rs-dir-up-btn');
    if (upBtn) {
      upBtn.disabled = !parentDir;
      upBtn.onclick = () => {
        if (!parentDir) return;
        $('rs-new-cwd-input').value = parentDir;
        loadDirSuggestions(parentDir);
      };
    }
  });
}

function loadDirSuggestions(rawPath) {
  ensureDirBrowserDelegation();
  if (!window.htmx) return;
  const url = `${basePrefix}/partials/dirs?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(rawPath || '')}`;
  window.htmx.ajax('GET', url, { target: '#rs-dir-list', swap: 'innerHTML' });
}

function openNewSessionDialog() {
  const dlg = $('rs-new-session-dialog');
  const inp = $('rs-new-cwd-input');
  inp.value = state.cwd || '';
  const seen = new Set();
  const candidates = [state.cwd, shell.dataset.defaultCwd, ...(state.sessions || []).map((s) => s.cwd)]
    .map((c) => (c || '').trim())
    .filter((c) => c && !seen.has(c) && (seen.add(c), true));
  const chips = $('rs-recent-cwds');
  chips.innerHTML = '';
  for (const dir of candidates.slice(0, 10)) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'rs-chip rs-mono' + (dir === state.cwd ? ' active' : '');
    b.textContent = dir.split('/').filter(Boolean).slice(-2).join('/') || dir;
    b.title = dir;
    b.onclick = () => {
      inp.value = dir;
      loadDirSuggestions(dir);
    };
    chips.appendChild(b);
  }
  $('rs-recent-cwds-wrap').hidden = candidates.length === 0;
  dlg.showModal();
  loadDirSuggestions(inp.value);
}

async function refreshSessions() {
  const ws = state.ws;
  const agentId = state.activeAgentId;
  const reqSeq = ++state.refreshSessionsSeq;
  const [listRes, metaRes] = await Promise.all([
    rpcCall('session/list', {}).catch(() => ({ sessions: [] })),
    apiGet('/api/meta').catch(() => []),
  ]);
  if (reqSeq !== state.refreshSessionsSeq || state.ws !== ws || state.activeAgentId !== agentId) return;
  const prevById = new Map(state.sessions.map((s) => [s.sessionId, s]));
  const nextList = ((listRes && listRes.sessions) || []).map(normalizeSession).filter(Boolean);
  state.meta = {};
  for (const m of metaRes || []) state.meta[m.session_id] = m;
  // Preserve newly created active session if the ACP agent hasn't persisted it to session/list yet.
  if (state.sessionId && !nextList.some((s) => s.sessionId === state.sessionId)) {
    const prev = prevById.get(state.sessionId);
    const m = state.meta[state.sessionId] || {};
    nextList.unshift({
      sessionId: state.sessionId,
      title: (prev && prev.title) || m.title || null,
      cwd: (prev && prev.cwd) || m.cwd || state.cwd || null,
    });
  }
  state.sessions = nextList;
  renderSessions();
}
