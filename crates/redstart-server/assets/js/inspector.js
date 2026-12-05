const RAIL_COLORS = ['#f05a28', '#38bdf8', '#4ade80', '#c084fc', '#fbbf24', '#f472b6', '#2dd4bf', '#a3e635'];

let inspectorDelegated = false;
const inspectorPanelSeq = { changes: 0, history: 0 };
let wsFilesSeq = 0;
let wsFileSearchSeq = 0;
let lastInspectorCwd = null;

function abortActiveInspectorPanelXhr(panel) {
  if (!panel) return;
  if (window.htmx) window.htmx.trigger(panel, 'htmx:abort');
  const internal = panel['htmx-internal-data'];
  if (internal && internal.xhr && internal.xhr.readyState !== 4) {
    try { internal.xhr.abort(); } catch {}
  }
}

function ensureInspectorPanels() {
  const body = $('rs-inspector-body');
  if (!body) return {};
  const panels = {};
  for (const tab of ['changes', 'files', 'history', 'host']) {
    let p = $(`rs-inspector-panel-${tab}`) || body.querySelector(`:scope > .rs-inspector-panel[data-panel="${tab}"]`);
    if (!p) {
      if (tab === 'changes' && !body.querySelector(':scope > .rs-inspector-panel')) {
        body.innerHTML = '';
      }
      p = document.createElement('div');
      p.id = `rs-inspector-panel-${tab}`;
      p.className = 'rs-inspector-panel';
      p.dataset.panel = tab;
      body.appendChild(p);
    }
    if (tab === 'changes' || tab === 'history' || tab === 'host') p.setAttribute('hx-sync', 'this:replace');
    p.hidden = tab !== state.inspectorTab;
    panels[tab] = p;
  }
  if (!inspectorDelegated) {
    inspectorDelegated = true;
    body.addEventListener('click', (ev) => {
      const winBtn = ev.target.closest('button[data-host-window]');
      if (winBtn) {
        selectHostWindow(winBtn.dataset.hostWindow);
        return;
      }
      const clearBtn = ev.target.closest('[data-clear-history-path]');
      if (clearBtn) {
        state.historyPath = null;
        return;
      }
      const diffRow = ev.target.closest('.rs-file-row[data-preview-diff]');
      if (diffRow) {
        previewDiff(diffRow.dataset.previewDiff);
        return;
      }
      const commitRow = ev.target.closest('.rs-graph-row[data-commit-hash]');
      if (commitRow) {
        previewCommit(commitRow.dataset.commitHash);
      }
    });
    const panelTabForTarget = (target) => {
      if (!target) return null;
      if (target.id === 'rs-inspector-panel-changes') return 'changes';
      if (target.id === 'rs-inspector-panel-history') return 'history';
      return null;
    };
    body.addEventListener('htmx:beforeRequest', (ev) => {
      const tab = panelTabForTarget(ev.detail && ev.detail.target);
      if (tab && ev.detail.xhr) ev.detail.xhr._rsPanelSeq = inspectorPanelSeq[tab];
    });
    body.addEventListener('htmx:beforeSwap', (ev) => {
      const tab = panelTabForTarget(ev.detail && ev.detail.target);
      if (tab && ev.detail.xhr && ev.detail.xhr._rsPanelSeq !== inspectorPanelSeq[tab]) {
        ev.detail.shouldSwap = false;
        ev.preventDefault();
      }
    });
    body.addEventListener('htmx:afterSwap', (ev) => {
      if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-changes') {
        if (!ev.detail.xhr || ev.detail.xhr._rsPanelSeq === inspectorPanelSeq.changes) {
          syncGitStatusFromChangesDom(ev.detail.target);
        }
      }
    });
    bindHostPanelEvents(body);
  }
  return panels;
}

function syncGitStatusFromChangesDom(changesPanel) {
  const files = [];
  changesPanel.querySelectorAll('.rs-file-row[data-preview-diff]').forEach((row) => {
    files.push({
      path: row.dataset.previewDiff || '',
      status: row.dataset.gitStatus || 'M',
    });
  });
  state.gitStatus = { is_repo: true, files };
  if (state.inspectorTab === 'files') {
    const panels = ensureInspectorPanels();
    const sig = filesPanelSignature();
    if (sig !== state.inspectorPanelSigs.files) {
      renderFilesPanel(panels.files);
    }
  }
}

function filesPanelSignature() {
  const g = state.gitStatus;
  return `files:${state.cwd}:${state.wsFiles.length}:${state.wsFiles[0] || ''}:${state.wsFiles[state.wsFiles.length - 1] || ''}:${g && g.files ? g.files.map((f) => `${f.path}:${f.status}`).join('|') : ''}`;
}

function loadHtmxPanel(tab, force = false) {
  const panels = ensureInspectorPanels();
  const panel = panels[tab];
  if (!panel || !window.htmx) return;
  if (tab === 'host') {
    requestHostPanel(panel, force);
    return;
  }
  const cwdParam = encodeURIComponent(state.cwd);
  let url = null;
  if (tab === 'changes') {
    url = `${basePrefix}/partials/git-changes?cwd=${cwdParam}`;
  } else if (tab === 'history') {
    const pathParam = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
    url = `${basePrefix}/partials/git-history?cwd=${cwdParam}${pathParam}`;
  }
  if (!url) return;
  panel.setAttribute('hx-sync', 'this:replace');
  if (tab === 'changes' || tab === 'history') {
    inspectorPanelSeq[tab] += 1;
    abortActiveInspectorPanelXhr(panel);
  }
  state.inspectorPanelSigs[tab] = `${tab}:${state.cwd}:${tab === 'history' ? (state.historyPath || '') : ''}`;
  const req = window.htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') req.catch(() => {});
}

function loadHistory(pathFilter) {
  state.historyPath = pathFilter || null;
  loadHtmxPanel('history');
}

function openFileHistory(path) {
  switchInspectorTab('history');
  const panels = ensureInspectorPanels();
  if (panels && panels.history) {
    panels.history.innerHTML = '<div class="rs-muted">Loading git history…</div>';
    state.inspectorPanelSigs.history = '';
  }
  loadHistory(path);
}

function switchInspectorTab(nextTab) {
  const bodyEl = $('rs-inspector-body');
  if (bodyEl) state.inspectorScroll[state.inspectorTab] = bodyEl.scrollTop;
  state.inspectorTab = nextTab;
  $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => {
    c.classList.toggle('active', c.dataset.tab === nextTab);
  });
  const panels = ensureInspectorPanels();
  for (const [tab, panel] of Object.entries(panels)) {
    panel.hidden = tab !== nextTab;
  }
  if (nextTab === 'files') {
    if (state.inspectorPanelSigs.files !== filesPanelSignature()) {
      renderFilesPanel(panels.files);
    }
  } else if (nextTab === 'host') {
    loadHtmxPanel('host', true);
  } else {
    const expectedSig = `${nextTab}:${state.cwd}:${nextTab === 'history' ? (state.historyPath || '') : ''}`;
    if (state.inspectorPanelSigs[nextTab] !== expectedSig) {
      loadHtmxPanel(nextTab);
    }
  }
  syncHostLivePolling(nextTab === 'host');
  if (bodyEl) bodyEl.scrollTop = state.inspectorScroll[nextTab] || 0;
}

function formatDisplayCwd(path) {
  const raw = (path || '').trim();
  if (!raw) return '';
  return raw.replace(/^\/(?:var\/)?home\/[^/]+(?=\/|$)/, '~').replace(/^\/Users\/[^/]+(?=\/|$)/, '~');
}

function updateTopbarCwd() {
  const btn = $('rs-topbar-cwd');
  const txt = $('rs-topbar-cwd-text');
  const sep = $('rs-topbar-cwd-sep');
  const wsCwd = $('rs-ws-cwd');
  const raw = (state.cwd || '').trim();
  if (wsCwd) { wsCwd.textContent = raw; wsCwd.title = raw; }
  if (!btn || !txt) return;
  const display = formatDisplayCwd(raw);
  btn.hidden = !display;
  if (sep) sep.hidden = !display;
  txt.textContent = display;
  btn.title = raw ? `Workspace: ${raw} (click to toggle Workspace panel)` : '';
}

async function refreshInspector() {
  if (lastInspectorCwd !== null && lastInspectorCwd !== state.cwd) {
    state.historyPath = null;
  }
  lastInspectorCwd = state.cwd;
  updateTopbarCwd();
  ensureInspectorPanels();
  const reqCwd = state.cwd;
  const reqSeq = ++wsFilesSeq;
  const cwdParam = encodeURIComponent(reqCwd);
  // Always refresh git-changes via HTMX so #rs-branch-pill stays synced out-of-band.
  loadHtmxPanel('changes');
  if (state.inspectorTab === 'history' || state.inspectorTab === 'host') {
    loadHtmxPanel(state.inspectorTab, true);
  } else {
    // Mark inactive HTMX tabs stale so switching to them fetches fresh server markup.
    state.inspectorPanelSigs.history = '';
    state.inspectorPanelSigs.host = '';
  }
  try {
    const files = await apiGet(`/workspace/files?cwd=${cwdParam}`).catch(() => ({ files: [] }));
    if (reqSeq !== wsFilesSeq || state.cwd !== reqCwd) return;
    if (state.wsFilesCwd !== reqCwd) {
      state.wsFilesCwd = reqCwd;
      state.wsExpandedDirs = new Set();
    }
    state.wsFiles = (files && files.files) || [];
    if (typeof renderSlashPopup === 'function') renderSlashPopup();
    const panels = ensureInspectorPanels();
    const activePanel = panels.files;
    const typingInFiles = state.inspectorTab === 'files'
      && activePanel
      && document.activeElement
      && activePanel.contains(document.activeElement)
      && document.activeElement.tagName === 'INPUT';
    if (state.inspectorTab === 'files' && filesPanelSignature() !== state.inspectorPanelSigs.files && !typingInFiles) {
      renderFilesPanel(activePanel);
    }
  } catch (_) {}
}

function renderFilesPanel(body) {
  if (!body) return;
  clearTimeout(state.wsFileSearchTimer);
  state.wsFileSearchTimer = null;
  state.inspectorPanelSigs.files = filesPanelSignature();
  body.innerHTML = '';

  const toolbar = document.createElement('div');
  toolbar.className = 'rs-files-toolbar';
  const searchInp = document.createElement('input');
  searchInp.type = 'search';
  searchInp.placeholder = 'Filter workspace files…';
  searchInp.value = state.wsFileQuery || '';
  const toggleAllBtn = document.createElement('button');
  toggleAllBtn.type = 'button';
  toggleAllBtn.className = 'rs-mini-icon-btn';
  toolbar.append(searchInp, toggleAllBtn);

  const listWrap = document.createElement('div');
  listWrap.className = 'rs-tree-wrap';

  const buildFileTree = (paths) => {
    const root = { name: '', path: '', dirs: new Map(), files: [] };
    for (const rawPath of paths) {
      const norm = String(rawPath || '').replace(/\\/g, '/').replace(/^\/+/, '');
      if (!norm) continue;
      const parts = norm.split('/').filter(Boolean);
      if (!parts.length) continue;
      let node = root;
      for (let i = 0; i < parts.length - 1; i++) {
        const seg = parts[i];
        const dirPath = node.path ? `${node.path}/${seg}` : seg;
        let child = node.dirs.get(seg);
        if (!child) {
          child = { name: seg, path: dirPath, dirs: new Map(), files: [] };
          node.dirs.set(seg, child);
        }
        node = child;
      }
      node.files.push({ name: parts[parts.length - 1], path: norm });
    }
    const finalize = (dirNode, isRoot) => {
      const sortedDirs = [...dirNode.dirs.values()]
        .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
        .map((d) => finalize(d, false));
      const sortedFiles = dirNode.files
        .slice()
        .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
      let out = {
        name: dirNode.name,
        path: dirNode.path,
        dirs: sortedDirs,
        files: sortedFiles,
        fileCount: sortedFiles.length + sortedDirs.reduce((acc, d) => acc + d.fileCount, 0),
      };
      if (!isRoot && out.files.length === 0 && out.dirs.length === 1) {
        const only = out.dirs[0];
        out = {
          name: `${out.name}/${only.name}`,
          path: only.path,
          dirs: only.dirs,
          files: only.files,
          fileCount: only.fileCount,
        };
      }
      return out;
    };
    return finalize(root, true);
  };

  const collectDirPaths = (node, out = []) => {
    for (const d of node.dirs) {
      out.push(d.path);
      collectDirPaths(d, out);
    }
    return out;
  };

  const gitMap = new Map();
  const dirtyDirs = new Set();
  if (state.gitStatus && Array.isArray(state.gitStatus.files)) {
    for (const gf of state.gitStatus.files) {
      const norm = String(gf.path || '').replace(/\\/g, '/');
      if (!norm) continue;
      gitMap.set(norm, (gf.status || 'M').trim());
      const parts = norm.split('/');
      let acc = '';
      for (let i = 0; i < parts.length - 1; i++) {
        acc = acc ? `${acc}/${parts[i]}` : parts[i];
        dirtyDirs.add(acc);
      }
    }
  }

  const gitBadgeClass = (st) => {
    if (!st) return 'mod';
    if (st.includes('D')) return 'del';
    if (st.includes('A') || st.includes('?')) return 'add';
    return 'mod';
  };

  let currentFiles = [];
  const renderTree = (files) => {
    currentFiles = files;
    listWrap.innerHTML = '';
    if (!files.length) {
      toggleAllBtn.hidden = true;
      listWrap.innerHTML = '<div class="rs-muted">No matching files.</div>';
      return;
    }
    const tree = buildFileTree(files);
    const allDirs = collectDirPaths(tree);
    const isSearching = Boolean((state.wsFileQuery || '').trim());
    const anyExpanded = allDirs.some((p) => state.wsExpandedDirs.has(p));
    toggleAllBtn.hidden = allDirs.length === 0 || isSearching;
    toggleAllBtn.title = anyExpanded ? 'Collapse all folders' : 'Expand all folders';
    toggleAllBtn.setAttribute('aria-label', toggleAllBtn.title);
    toggleAllBtn.innerHTML = lucideSvg(anyExpanded ? 'chevronsDownUp' : 'chevronsUpDown', 14);
    toggleAllBtn.onclick = () => {
      if (anyExpanded) state.wsExpandedDirs.clear();
      else for (const p of allDirs) state.wsExpandedDirs.add(p);
      renderTree(currentFiles);
    };

    const makeGuides = (depth) => {
      if (depth <= 0) return '';
      let html = '<span class="rs-tree-guides" aria-hidden="true">';
      for (let i = 0; i < depth; i++) html += '<span class="rs-tree-guide"></span>';
      html += '</span>';
      return html;
    };

    const appendNode = (dirNode, depth) => {
      for (const d of dirNode.dirs) {
        const expanded = isSearching || state.wsExpandedDirs.has(d.path);
        const row = document.createElement('div');
        row.className = 'rs-tree-row rs-tree-dir';
        row.title = d.path;
        const dirtyDot = dirtyDirs.has(d.path) ? '<span class="rs-tree-git-dot" title="Contains modified files"></span>' : '';
        row.innerHTML = `${makeGuides(depth)}<span class="rs-tree-chev">${lucideSvg(expanded ? 'chevronDown' : 'chevronRight', 13)}</span><span class="rs-tree-icon">${lucideSvg(expanded ? 'folderOpen' : 'folder', 14)}</span><span class="rs-tree-label">${escapeHtml(d.name)}</span>${dirtyDot}<span class="rs-tree-count">${d.fileCount}</span>`;
        row.onclick = () => {
          if (state.wsExpandedDirs.has(d.path)) state.wsExpandedDirs.delete(d.path);
          else state.wsExpandedDirs.add(d.path);
          renderTree(currentFiles);
        };
        listWrap.appendChild(row);
        if (expanded) appendNode(d, depth + 1);
      }
      for (const f of dirNode.files) {
        const row = document.createElement('div');
        row.className = 'rs-tree-row rs-tree-file';
        row.title = f.path;
        const st = gitMap.get(f.path);
        const badge = st ? `<span class="rs-tree-git-badge ${gitBadgeClass(st)}">${escapeHtml(st)}</span>` : '';
        row.innerHTML = `${makeGuides(depth)}<span class="rs-tree-chev"></span><span class="rs-tree-icon">${lucideSvg('file', 13)}</span><span class="rs-tree-label">${escapeHtml(f.name)}</span>${badge}<button type="button" class="rs-mini-icon-btn rs-tree-dl-btn" title="Download ${escapeHtml(f.name)}" aria-label="Download ${escapeHtml(f.name)}">${lucideSvg('download', 13)}</button>`;
        const dlBtn = row.querySelector('.rs-tree-dl-btn');
        if (dlBtn) {
          dlBtn.onclick = (ev) => {
            ev.stopPropagation();
            if (typeof downloadWorkspaceFile === 'function') downloadWorkspaceFile(f.path);
          };
        }
        row.onclick = () => previewFile(f.path);
        listWrap.appendChild(row);
      }
    };

    appendNode(tree, 0);
  };

  searchInp.oninput = (ev) => {
    state.wsFileQuery = ev.target.value;
    const reqQuery = state.wsFileQuery.trim();
    const reqCwd = state.cwd;
    const q = reqQuery.toLowerCase();
    renderTree(q ? state.wsFiles.filter((f) => f.toLowerCase().includes(q)) : state.wsFiles);
    clearTimeout(state.wsFileSearchTimer);
    const reqSeq = ++wsFileSearchSeq;
    state.wsFileSearchTimer = setTimeout(async () => {
      if (!listWrap.isConnected || reqSeq !== wsFileSearchSeq || state.cwd !== reqCwd || state.wsFileQuery.trim() !== reqQuery) return;
      try {
        const res = await apiGet(`/workspace/files?cwd=${encodeURIComponent(reqCwd)}${q ? `&q=${encodeURIComponent(reqQuery)}` : ''}`);
        if (listWrap.isConnected && reqSeq === wsFileSearchSeq && state.cwd === reqCwd && state.wsFileQuery.trim() === reqQuery && res && Array.isArray(res.files)) {
          renderTree(res.files);
        }
      } catch {}
    }, 160);
  };
  body.append(toolbar, listWrap);
  const q0 = (state.wsFileQuery || '').trim().toLowerCase();
  renderTree(q0 ? state.wsFiles.filter((f) => f.toLowerCase().includes(q0)) : state.wsFiles);
}
