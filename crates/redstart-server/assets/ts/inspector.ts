/** Right-hand workspace inspector tabs, HTMX panel loader, and interactive file tree. */
import { apiGet } from '@rs/api';
import { $, escapeHtml, getBasePrefix, getShellEl, isRecord, lucideSvg } from '@rs/dom';
import { classifyGitStatus, renderGitFileIconHtml } from '@rs/git_visuals';
import {
  abortActiveHostXhr,
  bindHostPanelEvents,
  type HtmxPanelElement,
  requestHostPanel,
  selectHostWindow,
  syncHostLivePolling,
} from '@rs/host_stats';
import { renderSlashPopup } from '@rs/mentions';
import { appHooks, state } from '@rs/state';
import { downloadWorkspaceFile, previewCommit, previewDiff, previewFile } from '@rs/viewer';

export const RAIL_COLORS: readonly string[] =
  '#f05a28,#38bdf8,#4ade80,#c084fc,#fbbf24,#f472b6,#2dd4bf,#a3e635'.split(',');

export type InspectorTab = 'changes' | 'files' | 'history' | 'host';

const INSPECTOR_TABS: readonly InspectorTab[] = ['changes', 'files', 'history', 'host'];

type HtmxApi = {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: Element | string; swap: string },
  ) => Promise<unknown> | void;
};

type InspectorHtmxEvent = Event & {
  detail?: {
    target?: HTMLElement | null;
    xhr?: (XMLHttpRequest & { _rsPanelSeq?: number }) | null;
    shouldSwap?: boolean;
  };
};

type TreeFile = { name: string; path: string };
type MutableDir = { name: string; path: string; dirs: Map<string, MutableDir>; files: TreeFile[] };
type TreeNode = {
  name: string;
  path: string;
  dirs: TreeNode[];
  files: TreeFile[];
  fileCount: number;
};

const globalWithHtmx = globalThis as typeof globalThis & { htmx?: HtmxApi };
let inspectorDelegated = false;
const inspectorPanelSeq: Record<'changes' | 'history', number> = { changes: 0, history: 0 };
let wsFilesSeq = 0;
let wsFileSearchSeq = 0;
let lastInspectorCwd: string | null = null;

const isInspectorTab = (tab: string): tab is InspectorTab =>
  tab === 'changes' || tab === 'files' || tab === 'history' || tab === 'host';

const panelTabForTarget = (t: HTMLElement | null | undefined): 'changes' | 'history' | null =>
  t?.id === 'rs-inspector-panel-changes'
    ? 'changes'
    : t?.id === 'rs-inspector-panel-history'
    ? 'history'
    : null;

const panelSig = (tab: string): string =>
  `${tab}:${state.cwd}:${tab === 'history' ? (state.historyPath || '') : ''}`;

const extractFilesArray = (res: unknown): string[] | null =>
  isRecord(res) && Array.isArray(res.files)
    ? res.files.filter((f): f is string => typeof f === 'string')
    : null;

const byName = (a: { name: string }, b: { name: string }): number =>
  a.name.toLowerCase().localeCompare(b.name.toLowerCase());

function buildFileTree(paths: readonly string[]): TreeNode {
  const root: MutableDir = { name: '', path: '', dirs: new Map(), files: [] };
  for (const rawPath of paths) {
    const norm = String(rawPath || '').replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = norm.split('/').filter(Boolean);
    const leaf = parts[parts.length - 1];
    if (!norm || !leaf) continue;
    let node = root;
    for (const seg of parts.slice(0, -1)) {
      let child = node.dirs.get(seg);
      if (!child) {
        const path = node.path ? `${node.path}/${seg}` : seg;
        child = { name: seg, path, dirs: new Map(), files: [] };
        node.dirs.set(seg, child);
      }
      node = child;
    }
    node.files.push({ name: leaf, path: norm });
  }
  const finalize = (d: MutableDir, isRoot: boolean): TreeNode => {
    const dirs = [...d.dirs.values()].sort(byName).map((c) => finalize(c, false));
    const files = d.files.slice().sort(byName);
    const fileCount = files.length + dirs.reduce((acc, c) => acc + c.fileCount, 0);
    const only = dirs[0];
    if (!isRoot && !files.length && dirs.length === 1 && only) {
      return { ...only, name: `${d.name}/${only.name}` };
    }
    return { name: d.name, path: d.path, dirs, files, fileCount };
  };
  return finalize(root, true);
}

function collectDirPaths(node: TreeNode, out: string[] = []): string[] {
  for (const d of node.dirs) {
    out.push(d.path);
    collectDirPaths(d, out);
  }
  return out;
}

function buildGitFileMaps(): { gitMap: Map<string, string>; dirtyDirs: Set<string> } {
  const gitMap = new Map<string, string>();
  const dirtyDirs = new Set<string>();
  for (const gf of state.gitStatus?.files || []) {
    const norm = String(gf.path || '').replace(/\\/g, '/');
    if (!norm) continue;
    const status = (gf.status || 'M').trim();
    const prev = gitMap.get(norm);
    // Prefer an on-disk / non-deleted status when Git emits both `D` and `??` (e.g. `git rm --cached`).
    if (!prev || classifyGitStatus(prev) === 'del' || classifyGitStatus(status) !== 'del') {
      gitMap.set(norm, status);
    }
    let acc = '';
    for (const seg of norm.split('/').slice(0, -1)) {
      acc = acc ? `${acc}/${seg}` : seg;
      dirtyDirs.add(acc);
    }
  }
  return { gitMap, dirtyDirs };
}

export const abortActiveInspectorPanelXhr = abortActiveHostXhr;

export function ensureInspectorPanels(): Partial<Record<InspectorTab, HtmxPanelElement>> {
  const body = $('rs-inspector-body');
  if (!body) return {};
  const panels: Partial<Record<InspectorTab, HtmxPanelElement>> = {};
  for (const tab of INSPECTOR_TABS) {
    let p: HtmxPanelElement | null = $<HtmxPanelElement>(`rs-inspector-panel-${tab}`) ||
      body.querySelector<HtmxPanelElement>(`:scope > .rs-inspector-panel[data-panel="${tab}"]`);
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
    if (tab !== 'files') p.setAttribute('hx-sync', 'this:replace');
    p.hidden = tab !== state.inspectorTab;
    panels[tab] = p;
  }
  if (!inspectorDelegated) {
    inspectorDelegated = true;
    body.addEventListener('click', (ev: Event) => {
      const target = ev.target instanceof Element ? ev.target : null;
      if (!target) return;
      const winBtn = target.closest<HTMLElement>('button[data-host-window]');
      if (winBtn) return selectHostWindow(winBtn.dataset.hostWindow);
      if (target.closest('[data-clear-history-path]')) return void (state.historyPath = null);
      const diffRow = target.closest<HTMLElement>('.rs-file-row[data-preview-diff]');
      if (diffRow?.dataset.previewDiff) return void previewDiff(diffRow.dataset.previewDiff);
      const commitRow = target.closest<HTMLElement>('.rs-graph-row[data-commit-hash]');
      if (commitRow?.dataset.commitHash) void previewCommit(commitRow.dataset.commitHash);
    });
    body.addEventListener('htmx:beforeRequest', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      const tab = panelTabForTarget(d?.target);
      if (tab && d?.xhr) d.xhr._rsPanelSeq = inspectorPanelSeq[tab];
    });
    body.addEventListener('htmx:beforeSwap', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      const tab = panelTabForTarget(d?.target);
      if (tab && d?.xhr && d.xhr._rsPanelSeq !== inspectorPanelSeq[tab]) {
        d.shouldSwap = false;
        ev.preventDefault();
      }
    });
    body.addEventListener('htmx:afterSwap', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      if (
        d?.target?.id === 'rs-inspector-panel-changes' &&
        (!d.xhr || d.xhr._rsPanelSeq === inspectorPanelSeq.changes)
      ) syncGitStatusFromChangesDom(d.target);
    });
    bindHostPanelEvents(body);
  }
  return panels;
}

export function syncGitStatusFromChangesDom(changesPanel: HTMLElement): void {
  const files = Array.from(
    changesPanel.querySelectorAll<HTMLElement>('.rs-file-row[data-preview-diff]'),
    (row) => ({ path: row.dataset.previewDiff || '', status: row.dataset.gitStatus || 'M' }),
  );
  state.gitStatus = { is_repo: true, files };
  if (state.inspectorTab === 'files' && filesPanelSignature() !== state.inspectorPanelSigs.files) {
    renderFilesPanel(ensureInspectorPanels().files);
  }
}

export function filesPanelSignature(): string {
  const first = state.wsFiles[0] || '';
  const last = state.wsFiles[state.wsFiles.length - 1] || '';
  const git = state.gitStatus?.files?.map((f) => `${f.path}:${f.status}`).join('|') || '';
  return `files:${state.cwd}:${state.wsFiles.length}:${first}:${last}:${git}`;
}

export function loadHtmxPanel(tab: InspectorTab | string, force = false): void {
  if (!isInspectorTab(tab)) return;
  const panel = ensureInspectorPanels()[tab];
  const htmx = globalWithHtmx.htmx;
  if (!panel || !htmx) return;
  if (tab === 'host') return requestHostPanel(panel, force);
  if (tab !== 'changes' && tab !== 'history') return;
  const cwdParam = encodeURIComponent(state.cwd);
  const pathQ = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
  const url = tab === 'changes'
    ? `${getBasePrefix()}/partials/git-changes?cwd=${cwdParam}`
    : `${getBasePrefix()}/partials/git-history?cwd=${cwdParam}${pathQ}`;
  panel.setAttribute('hx-sync', 'this:replace');
  inspectorPanelSeq[tab] += 1;
  abortActiveInspectorPanelXhr(panel);
  state.inspectorPanelSigs[tab] = panelSig(tab);
  const req = htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') req.catch(() => {});
}

export function loadHistory(pathFilter?: string | null): void {
  state.historyPath = pathFilter || null;
  loadHtmxPanel('history');
}

export function openFileHistory(path: string): void {
  const shell = getShellEl();
  if (shell) {
    shell.classList.remove('hide-inspector');
    if (
      typeof globalThis.matchMedia === 'function' &&
      globalThis.matchMedia('(max-width: 980px)').matches
    ) {
      shell.classList.add('show-mobile-inspector');
    }
  }
  state.historyPath = path || null;
  const hist = ensureInspectorPanels().history;
  if (hist) {
    hist.innerHTML = '<div class="rs-muted">Loading git history…</div>';
  }
  state.inspectorPanelSigs.history = '';
  switchInspectorTab('history');
}

export function switchInspectorTab(nextTab: InspectorTab | string): void {
  const bodyEl = $('rs-inspector-body');
  if (bodyEl) state.inspectorScroll[state.inspectorTab] = bodyEl.scrollTop;
  state.inspectorTab = nextTab;
  $('rs-inspector-tabs')?.querySelectorAll<HTMLElement>('.rs-chip').forEach((c) => {
    c.classList.toggle('active', c.dataset.tab === nextTab);
  });
  const panels = ensureInspectorPanels();
  for (const [tab, panel] of Object.entries(panels)) {
    if (panel) panel.hidden = tab !== nextTab;
  }
  if (nextTab === 'files') {
    if (state.inspectorPanelSigs.files !== filesPanelSignature()) renderFilesPanel(panels.files);
  } else if (nextTab === 'host') {
    loadHtmxPanel('host', true);
  } else if (state.inspectorPanelSigs[nextTab] !== panelSig(nextTab)) {
    loadHtmxPanel(nextTab);
  }
  syncHostLivePolling(nextTab === 'host');
  if (bodyEl) bodyEl.scrollTop = state.inspectorScroll[nextTab] || 0;
}

export function formatDisplayCwd(path: string | null | undefined): string {
  const raw = (path || '').trim();
  if (!raw) return '';
  return raw
    .replace(/^\/(?:var\/)?home\/[^/]+(?=\/|$)/, '~')
    .replace(/^\/Users\/[^/]+(?=\/|$)/, '~');
}

export function updateTopbarCwd(): void {
  const btn = $('rs-topbar-cwd');
  const txt = $('rs-topbar-cwd-text');
  const sep = $('rs-topbar-cwd-sep');
  const wsCwd = $('rs-ws-cwd');
  const raw = (state.cwd || '').trim();
  if (wsCwd) Object.assign(wsCwd, { textContent: raw, title: raw });
  if (!btn || !txt) return;
  const display = formatDisplayCwd(raw);
  btn.hidden = !display;
  if (sep) sep.hidden = !display;
  txt.textContent = display;
  btn.title = raw ? `Workspace: ${raw} (click to toggle Workspace panel)` : '';
}

export async function refreshInspector(): Promise<void> {
  if (lastInspectorCwd !== null && lastInspectorCwd !== state.cwd) state.historyPath = null;
  lastInspectorCwd = state.cwd;
  updateTopbarCwd();
  ensureInspectorPanels();
  const reqCwd = state.cwd;
  const reqSeq = ++wsFilesSeq;
  // Always refresh git-changes via HTMX so #rs-branch-pill stays synced out-of-band.
  loadHtmxPanel('changes');
  if (state.inspectorTab === 'history' || state.inspectorTab === 'host') {
    loadHtmxPanel(state.inspectorTab, true);
  } else {
    state.inspectorPanelSigs.history = '';
    state.inspectorPanelSigs.host = '';
  }
  try {
    const res = await apiGet<unknown>(`/workspace/files?cwd=${encodeURIComponent(reqCwd)}`)
      .catch(() => ({ files: [] }));
    if (reqSeq !== wsFilesSeq || state.cwd !== reqCwd) return;
    if (state.wsFilesCwd !== reqCwd) {
      state.wsFilesCwd = reqCwd;
      state.wsExpandedDirs = new Set();
    }
    state.wsFiles = extractFilesArray(res) ?? [];
    renderSlashPopup();
    const activePanel = ensureInspectorPanels().files;
    const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
    const typingInFiles = state.inspectorTab === 'files' &&
      Boolean(activePanel?.contains(activeEl) && activeEl?.tagName === 'INPUT');
    if (
      state.inspectorTab === 'files' &&
      filesPanelSignature() !== state.inspectorPanelSigs.files && !typingInFiles
    ) renderFilesPanel(activePanel);
  } catch { /* ignore transient inspector refresh errors */ }
}

function makeTreeRow(cls: string, title: string, html: string): HTMLDivElement {
  const row = document.createElement('div');
  row.className = cls;
  row.title = title;
  row.innerHTML = html;
  return row;
}

export function renderFilesPanel(body: HTMLElement | null | undefined): void {
  if (!body) return;
  if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
  state.wsFileSearchTimer = null;
  state.inspectorPanelSigs.files = filesPanelSignature();
  body.innerHTML = '';

  const toolbar = Object.assign(document.createElement('div'), { className: 'rs-files-toolbar' });
  const searchInp = Object.assign(document.createElement('input'), {
    type: 'search',
    placeholder: 'Filter workspace files…',
    value: state.wsFileQuery || '',
  });
  const toggleAllBtn = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'rs-mini-icon-btn',
  });
  toolbar.append(searchInp, toggleAllBtn);

  const listWrap = Object.assign(document.createElement('div'), { className: 'rs-tree-wrap' });
  const { gitMap, dirtyDirs } = buildGitFileMaps();
  const dlIcon = lucideSvg('download', 13);
  const filterLocal = (raw: string): string[] => {
    const q = raw.trim().toLowerCase();
    return q ? state.wsFiles.filter((f) => f.toLowerCase().includes(q)) : state.wsFiles;
  };
  let currentFiles: string[] = [];

  const renderTree = (files: string[]): void => {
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
    const appendNode = (dirNode: TreeNode, depth: number): void => {
      const guides = depth > 0
        ? `<span class="rs-tree-guides" aria-hidden="true">${
          '<span class="rs-tree-guide"></span>'.repeat(depth)
        }</span>`
        : '';
      for (const d of dirNode.dirs) {
        const exp = isSearching || state.wsExpandedDirs.has(d.path);
        const dot = dirtyDirs.has(d.path)
          ? '<span class="rs-tree-git-dot" title="Contains modified files"></span>'
          : '';
        const chev = lucideSvg(exp ? 'chevronDown' : 'chevronRight', 13);
        const fld = lucideSvg(exp ? 'folderOpen' : 'folder', 14);
        const html = `${guides}<span class="rs-tree-chev">${chev}</span>` +
          `<span class="rs-tree-icon">${fld}</span>` +
          `<span class="rs-tree-label">${escapeHtml(d.name)}</span>${dot}` +
          `<span class="rs-tree-count">${d.fileCount}</span>`;
        const row = makeTreeRow('rs-tree-row rs-tree-dir', d.path, html);
        row.onclick = () => {
          if (state.wsExpandedDirs.has(d.path)) state.wsExpandedDirs.delete(d.path);
          else state.wsExpandedDirs.add(d.path);
          renderTree(currentFiles);
        };
        listWrap.appendChild(row);
        if (exp) appendNode(d, depth + 1);
      }
      for (const f of dirNode.files) {
        const st = gitMap.get(f.path);
        const kind = classifyGitStatus(st);
        const iconHtml = renderGitFileIconHtml(st, 14);
        const safe = escapeHtml(f.name);
        const rowCls = kind === 'del'
          ? 'rs-tree-row rs-tree-file is-deleted'
          : 'rs-tree-row rs-tree-file';
        const dlBtnHtml = kind === 'del'
          ? ''
          : `<button type="button" class="rs-mini-icon-btn rs-tree-dl-btn" ` +
            `title="Download ${safe}" aria-label="Download ${safe}">${dlIcon}</button>`;
        const html = `${guides}<span class="rs-tree-chev"></span>` +
          `<span class="rs-tree-icon">${iconHtml}</span><span class="rs-tree-label">${safe}</span>` +
          dlBtnHtml;
        const row = makeTreeRow(rowCls, f.path, html);
        const dlBtn = row.querySelector<HTMLButtonElement>('.rs-tree-dl-btn');
        if (dlBtn) {
          dlBtn.onclick = (
            ev: MouseEvent,
          ) => (ev.stopPropagation(), void downloadWorkspaceFile(f.path));
        }
        row.onclick = () => void (kind === 'del' ? previewDiff(f.path) : previewFile(f.path));
        listWrap.appendChild(row);
      }
    };
    appendNode(tree, 0);
  };

  searchInp.oninput = () => {
    state.wsFileQuery = searchInp.value;
    const reqQuery = state.wsFileQuery.trim();
    const reqCwd = state.cwd;
    renderTree(filterLocal(state.wsFileQuery));
    if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
    const reqSeq = ++wsFileSearchSeq;
    state.wsFileSearchTimer = setTimeout(async () => {
      const isCurrent = (): boolean =>
        listWrap.isConnected && reqSeq === wsFileSearchSeq &&
        state.cwd === reqCwd && state.wsFileQuery.trim() === reqQuery;
      if (!isCurrent()) return;
      try {
        const qPart = reqQuery ? `&q=${encodeURIComponent(reqQuery)}` : '';
        const files = extractFilesArray(
          await apiGet<unknown>(`/workspace/files?cwd=${encodeURIComponent(reqCwd)}${qPart}`),
        );
        if (isCurrent() && files) renderTree(files);
      } catch { /* ignore remote file search errors */ }
    }, 160);
  };
  body.append(toolbar, listWrap);
  renderTree(filterLocal(state.wsFileQuery || ''));
}

export function resetInspectorForTest(): void {
  inspectorDelegated = false;
  Object.assign(inspectorPanelSeq, { changes: 0, history: 0 });
  wsFilesSeq = 0;
  wsFileSearchSeq = 0;
  lastInspectorCwd = null;
  if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
  state.wsFileSearchTimer = null;
}

appHooks.loadHtmxPanel = loadHtmxPanel;
appHooks.openFileHistory = openFileHistory;
appHooks.switchInspectorTab = switchInspectorTab;
appHooks.updateTopbarCwd = updateTopbarCwd;
appHooks.refreshInspector = refreshInspector;
