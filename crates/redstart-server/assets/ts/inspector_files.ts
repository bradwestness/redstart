/** Interactive Workspace Files tree panel and debounced remote search. */
import { apiGet } from '@rs/api';
import { escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import {
  buildFileTree,
  classifyGitStatus,
  collectDirPaths,
  renderGitFileIconHtml,
  type TreeNode,
} from '@rs/git_visuals';
import { state } from '@rs/state';
import { downloadWorkspaceFile, previewDiff, previewFile } from '@rs/viewer';

let wsFileSearchSeq = 0;

export const extractFilesArray = (res: unknown): string[] | null =>
  isRecord(res) && Array.isArray(res.files)
    ? res.files.filter((f): f is string => typeof f === 'string')
    : null;

export function filesPanelSignature(): string {
  const first = state.wsFiles[0] || '';
  const last = state.wsFiles[state.wsFiles.length - 1] || '';
  const git = state.gitStatus?.files?.map((f) => `${f.path}:${f.status}`).join('|') || '';
  return `files:${state.cwd}:${state.wsFiles.length}:${first}:${last}:${git}`;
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

const makeTreeRow = (className: string, title: string, innerHTML: string): HTMLDivElement =>
  Object.assign(document.createElement('div'), { className, title, innerHTML });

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

export function resetInspectorFilesForTest(): void {
  wsFileSearchSeq = 0;
  if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
  state.wsFileSearchTimer = null;
}
