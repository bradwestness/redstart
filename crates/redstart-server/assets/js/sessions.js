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
  if (!item || item.resolved) return false;
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
    if (typeof showTransientNotice === 'function') showTransientNotice('Disconnected — reconnect before responding.', 4000);
    return false;
  }
  const outcome = opt ? { outcome: 'selected', optionId: opt.optionId } : { outcome: 'cancelled' };
  const result = answers && Object.keys(answers).length ? { outcome, answers } : { outcome };
  state.ws.send(JSON.stringify({ jsonrpc: '2.0', id: item.requestId, result }));
  item.resolved = answers && Object.keys(answers).length
    ? Object.values(answers).join(' · ')
    : (opt ? opt.name : 'Denied');
  const permSid = item.sessionId || state.sessionId;
  if (typeof markInteractiveResolved === 'function') markInteractiveResolved(permSid, 'p', item.requestId);
  if (typeof markInteractiveItemsResolvedForSession === 'function') {
    markInteractiveItemsResolvedForSession(permSid, (it) => it.type === 'permission' && it.requestId === item.requestId, item.resolved);
  }
  if (!permSid || permSid === state.sessionId) state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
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
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  renderTimeline();
  return true;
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

const AMBIGUOUS_CONFIG_VALUES = new Set([
  'auto', 'off', 'on', 'default', 'low', 'medium', 'high', 'none', 'ask', 'allow', 'deny', 'enabled', 'disabled',
]);

function formatConfigChipLabel(optionName, currentValue, opt = null) {
  const val = String(currentValue || '').trim();
  const metaPrefix = opt && opt._meta && opt._meta.redstart && opt._meta.redstart.chipPrefix;
  const isFastModel = (opt && (opt.category === '_redstart_fast_model' || opt.id === 'fast_model')) || /^fast\s+model$/i.test(String(optionName || '').trim());
  const explicitPrefix = metaPrefix || (isFastModel ? 'Fast' : '');
  if (explicitPrefix && val && !val.toLowerCase().startsWith(`${explicitPrefix.toLowerCase()}:`)) {
    return `${explicitPrefix}: ${val}`;
  }
  if (!AMBIGUOUS_CONFIG_VALUES.has(val.toLowerCase())) return val || String(optionName || '');
  const shortName = String(optionName || '')
    .replace(/reasoning\s+/i, '')
    .replace(/thinking\s+/i, '')
    .replace(/approval\s+/i, '')
    .trim() || String(optionName || '').trim();
  return shortName && shortName.toLowerCase() !== val.toLowerCase() ? `${shortName}: ${val}` : val;
}

function closeConfigPopover() {
  if (state.openConfigId == null) return;
  state.openConfigId = null;
  renderConfigPopover();
  renderConfigOptions();
}

function openConfigPopover(configId) {
  if (state.usagePopoverOpen) {
    state.usagePopoverOpen = false;
    if (typeof renderUsagePopover === 'function') renderUsagePopover();
    if (typeof renderUsagePill === 'function') renderUsagePill();
  }
  state.openConfigId = state.openConfigId === configId ? null : configId;
  renderConfigOptions();
  renderConfigPopover();
}

function renderConfigPopover() {
  const pop = $('rs-config-popover');
  if (!pop) return;
  const opt = state.openConfigId != null
    ? (state.configOptions || []).find((o) => o && String(o.id) === String(state.openConfigId))
    : null;
  if (!opt || !Array.isArray(opt.options) || opt.options.length <= 1) {
    pop.hidden = true;
    pop.innerHTML = '';
    state.openConfigId = null;
    return;
  }
  const curVal = opt.currentValue !== undefined ? String(opt.currentValue) : '';
  const rowsHtml = opt.options.map((ch) => {
    const val = String(ch.value);
    const active = val === curVal;
    const desc = ch.description ? `<span class="rs-config-opt-desc">${escapeHtml(ch.description)}</span>` : '';
    const check = active ? `<span class="rs-config-opt-check">${lucideSvg('check', 14)}</span>` : '';
    return `<button type="button" class="rs-config-opt-row${active ? ' active' : ''}" role="option" aria-selected="${active}" data-config-val="${escapeHtml(val)}">`
      + `<span class="rs-config-opt-copy"><span class="rs-config-opt-name">${escapeHtml(ch.name || val)}</span>${desc}</span>${check}</button>`;
  }).join('');
  pop.innerHTML = `<div class="rs-config-pop-hdr"><strong>${escapeHtml(opt.name || String(opt.id))}</strong>`
    + `<button type="button" class="rs-mini-icon-btn" id="rs-config-pop-close" aria-label="Close options">${lucideSvg('x', 14)}</button></div>`
    + `<div class="rs-config-pop-list">${rowsHtml}</div>`;
  pop.hidden = false;
  const closeBtn = pop.querySelector('#rs-config-pop-close');
  if (closeBtn) closeBtn.onclick = () => closeConfigPopover();
  const id = String(opt.id);
  pop.querySelectorAll('.rs-config-opt-row').forEach((btn) => {
    btn.onclick = async () => {
      const nextVal = btn.dataset.configVal || '';
      closeConfigPopover();
      const sid = state.sessionId;
      if (!sid || nextVal === curVal) return;
      try {
        const r = await rpcCall('session/set_config_option', { sessionId: sid, configId: id, value: nextVal });
        if (state.sessionId === sid) {
          if (r && r.configOptions) state.configOptions = r.configOptions.map(normalizeConfigOption).filter(Boolean);
          renderConfigOptions();
        }
      } catch (err) { if (err && err.message) showTransientNotice(err.message); }
    };
  });
}

function renderConfigOptions() {
  const wrap = $('rs-config-chips');
  if (!wrap) return;
  const valid = (state.configOptions || []).filter((o) => isConfigOptionAvailable(o) && o.options && o.options.length);
  const desiredIds = new Set(valid.map((o) => String(o.id)));
  if (state.openConfigId != null && !desiredIds.has(String(state.openConfigId))) {
    state.openConfigId = null;
  }
  wrap.innerHTML = '';
  for (const opt of valid) {
    const id = String(opt.id);
    const curChoice = opt.options.find((ch) => String(ch.value) === String(opt.currentValue));
    const currentLabel = (curChoice && curChoice.name) || String(opt.currentValue || '');
    const chipLabel = formatConfigChipLabel(opt.name, currentLabel, opt);
    const multi = opt.options.length > 1;
    const isOpen = state.openConfigId === id;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = `rs-config-chip rs-mono${isOpen ? ' active' : ''}${multi ? '' : ' is-static'}`;
    btn.dataset.configId = id;
    btn.title = `${opt.name}: ${currentLabel}`;
    btn.setAttribute('aria-haspopup', 'listbox');
    btn.setAttribute('aria-expanded', String(isOpen));
    btn.disabled = !multi;
    btn.innerHTML = `<span class="rs-config-chip-lbl">${escapeHtml(chipLabel)}</span>${multi ? `<span class="rs-config-chip-chev">${lucideSvg('chevronDown', 12)}</span>` : ''}`;
    if (multi) {
      btn.onclick = (ev) => {
        ev.stopPropagation();
        openConfigPopover(id);
      };
    }
    wrap.appendChild(btn);
  }
  if (state.openConfigId != null) renderConfigPopover();
}

(function bindConfigPopoverDismiss() {
  document.addEventListener('click', (ev) => {
    if (state.openConfigId == null) return;
    const pop = $('rs-config-popover');
    const chips = $('rs-config-chips');
    if (pop && !pop.contains(ev.target) && (!chips || !chips.contains(ev.target))) {
      closeConfigPopover();
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && state.openConfigId != null) closeConfigPopover();
  });
})();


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
  const activeSeqBefore = state.activeTurnsSeq || 0;
  const qAgent = agentId ? `?agent=${encodeURIComponent(agentId)}` : '';
  const catalog = await apiGet(`/api/sessions${qAgent}`).catch(() => null);
  if (reqSeq !== state.refreshSessionsSeq || state.ws !== ws || state.activeAgentId !== agentId) return;
  applySessionCatalog(catalog, agentId, activeSeqBefore);
}
