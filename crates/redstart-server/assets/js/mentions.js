let slashSelectedIdx = 0;
let slashMatches = [];
let activeMentionRange = null;
let mentionSearchTimer = null;
let mentionRemoteCache = { cwd: '', query: '', files: [] };

function isMentionBoundaryChar(ch) {
  return !ch || /\s/.test(ch) || ch === '(' || ch === '[' || ch === '"' || ch === "'";
}

function findActiveFileMention(val, caret) {
  const pos = Number.isInteger(caret) ? Math.max(0, Math.min(caret, val.length)) : val.length;
  let i = pos - 1;
  while (i >= 0 && !/\s/.test(val[i])) {
    if (val[i] === '@') {
      const prev = i > 0 ? val[i - 1] : '';
      if (!isMentionBoundaryChar(prev)) return null;
      const query = val.slice(i + 1, pos);
      if (query.includes('@')) return null;
      return { start: i, end: pos, query };
    }
    i -= 1;
  }
  return null;
}

function isFuzzySubsequence(needle, haystack) {
  let ni = 0;
  for (let hi = 0; hi < haystack.length && ni < needle.length; hi += 1) {
    if (haystack[hi] === needle[ni]) ni += 1;
  }
  return ni === needle.length;
}

function buildDirtyFileMap() {
  const map = new Map();
  if (state.gitStatus && Array.isArray(state.gitStatus.files)) {
    for (const f of state.gitStatus.files) {
      const norm = String(f.path || '').replace(/\\/g, '/');
      if (norm) map.set(norm, (f.status || 'M').trim());
    }
  }
  return map;
}

function rankWorkspaceFiles(rawQuery, extraFiles = []) {
  const q = String(rawQuery || '').trim().toLowerCase();
  const dirtyMap = buildDirtyFileMap();
  const seen = new Set();
  const pool = [];
  for (const raw of (state.wsFiles || []).concat(extraFiles || [])) {
    const norm = String(raw || '').replace(/\\/g, '/').replace(/^\/+/, '');
    if (norm && !seen.has(norm)) {
      seen.add(norm);
      pool.push(norm);
    }
  }
  for (const dirtyPath of dirtyMap.keys()) {
    if (!seen.has(dirtyPath)) {
      seen.add(dirtyPath);
      pool.push(dirtyPath);
    }
  }

  const scored = [];
  for (const path of pool) {
    const low = path.toLowerCase();
    const slash = low.lastIndexOf('/');
    const base = slash >= 0 ? low.slice(slash + 1) : low;
    const isDirty = dirtyMap.has(path);
    let tier = -1;
    if (!q) {
      tier = isDirty ? 0 : 1;
    } else if (base.startsWith(q)) {
      tier = 0;
    } else if (base.includes(q)) {
      tier = 1;
    } else if (low.startsWith(q)) {
      tier = 2;
    } else if (low.includes(q)) {
      tier = 3;
    } else if (q.length >= 2 && isFuzzySubsequence(q, low)) {
      tier = 4;
    }
    if (tier >= 0) {
      scored.push({
        kind: 'file',
        path,
        name: slash >= 0 ? path.slice(slash + 1) : path,
        dir: slash >= 0 ? path.slice(0, slash + 1) : '',
        status: dirtyMap.get(path) || '',
        tier,
        dirtyRank: isDirty ? 0 : 1,
      });
    }
  }
  scored.sort((a, b) => (
    a.tier - b.tier
    || a.dirtyRank - b.dirtyRank
    || a.path.length - b.path.length
    || a.path.localeCompare(b.path)
  ));
  return scored.slice(0, 10);
}

function scheduleRemoteMentionSearch(query) {
  const q = String(query || '').trim();
  if (q.length < 2) return;
  if (mentionRemoteCache.cwd === state.cwd && mentionRemoteCache.query === q) return;
  clearTimeout(mentionSearchTimer);
  const reqCwd = state.cwd;
  mentionSearchTimer = setTimeout(async () => {
    try {
      const res = await apiGet(`/workspace/files?cwd=${encodeURIComponent(reqCwd)}&q=${encodeURIComponent(q)}&limit=30`);
      if (state.cwd !== reqCwd) return;
      mentionRemoteCache = { cwd: reqCwd, query: q, files: (res && res.files) || [] };
      const inp = $('rs-prompt-input');
      const cur = inp ? findActiveFileMention(inp.value || '', inp.selectionStart) : null;
      if (cur && cur.query.trim() === q) renderSlashPopup();
    } catch {}
  }, 140);
}

function acceptSlashMatch(idx) {
  const item = slashMatches[idx];
  const inp = $('rs-prompt-input');
  if (!item || !inp) return false;
  if (item.kind === 'file' && activeMentionRange) {
    const val = inp.value || '';
    const before = val.slice(0, activeMentionRange.start);
    const after = val.slice(activeMentionRange.end);
    const spacer = after.startsWith(' ') ? '' : ' ';
    const inserted = `@${item.path}${spacer}`;
    inp.value = `${before}${inserted}${after}`;
    const nextPos = before.length + inserted.length;
    inp.focus();
    try { inp.setSelectionRange(nextPos, nextPos); } catch {}
    renderSlashPopup();
    return true;
  }
  inp.value = `${item.name} `;
  inp.focus();
  renderSlashPopup();
  return true;
}

function hideAutocompletePopup(popup) {
  slashMatches = [];
  slashSelectedIdx = 0;
  activeMentionRange = null;
  if (popup) {
    popup.hidden = true;
    popup.innerHTML = '';
  }
}

function renderAutocompleteItems(popup, matches) {
  slashMatches = matches;
  if (!matches.length) {
    hideAutocompletePopup(popup);
    return;
  }
  if (slashSelectedIdx >= matches.length) slashSelectedIdx = 0;
  popup.hidden = false;
  popup.innerHTML = '';
  matches.forEach((item, idx) => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'rs-slash-item' + (idx === slashSelectedIdx ? ' active' : '');
    if (item.kind === 'file') {
      const badge = item.status
        ? `<span class="rs-mention-badge">${escapeHtml(item.status)}</span>`
        : '';
      const dirSpan = item.dir
        ? `<span class="rs-muted rs-mono rs-mention-dir">${escapeHtml(item.dir)}</span>`
        : '';
      btn.title = item.path;
      btn.innerHTML = `<span class="rs-mention-icon">${lucideSvg('file', 13)}</span><span class="rs-mono" style="color:var(--rs-accent);font-weight:600;flex-shrink:0;">${escapeHtml(item.name)}</span>${dirSpan}${badge}`;
    } else {
      btn.innerHTML = `<span class="rs-mono" style="color:var(--rs-accent);font-weight:600;">${escapeHtml(item.name)}</span><span class="rs-muted" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(item.description)}</span>`;
    }
    btn.onmousedown = (ev) => {
      ev.preventDefault();
      acceptSlashMatch(idx);
    };
    popup.appendChild(btn);
  });
  const activeEl = popup.querySelector('.rs-slash-item.active');
  if (activeEl && activeEl.scrollIntoView) activeEl.scrollIntoView({ block: 'nearest' });
}

function renderSlashPopup() {
  const popup = $('rs-slash-popup');
  const inp = $('rs-prompt-input');
  if (!popup || !inp) return;
  const val = inp.value || '';

  // 1. Leading /command autocomplete (Redstart local TUI commands + agent-advertised commands)
  const allCommands = typeof getMergedSlashCommands === 'function' ? getMergedSlashCommands() : (state.slashCommands || []);
  if (val.startsWith('/') && !val.includes(' ') && !val.includes('\n') && allCommands.length) {
    activeMentionRange = null;
    const q = val.trim().toLowerCase();
    const qBare = q.slice(1);
    const prefix = allCommands.filter((c) => c.name.toLowerCase().startsWith(q));
    const substr = qBare
      ? allCommands.filter((c) => {
          const low = c.name.toLowerCase();
          return !low.startsWith(q) && low.includes(qBare);
        })
      : [];
    const matches = prefix.concat(substr).slice(0, 10).map((c) => ({
      kind: 'command',
      name: c.name,
      description: c.description || '',
    }));
    renderAutocompleteItems(popup, matches);
    return;
  }

  // 2. Cursor-aware @file mention autocomplete
  const mention = findActiveFileMention(val, inp.selectionStart);
  if (!mention) {
    hideAutocompletePopup(popup);
    return;
  }
  activeMentionRange = mention;
  const extra = (mentionRemoteCache.cwd === state.cwd && mentionRemoteCache.query === mention.query.trim())
    ? mentionRemoteCache.files
    : [];
  const matches = rankWorkspaceFiles(mention.query, extra);
  if (mention.query.trim().length >= 2 && matches.length < 8) {
    scheduleRemoteMentionSearch(mention.query);
  }
  renderAutocompleteItems(popup, matches);
}
