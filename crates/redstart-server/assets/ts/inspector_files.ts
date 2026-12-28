/** Interactive Workspace Files tree panel and debounced remote search. */
import { apiGet } from '@rs/api';
import { escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import {
  buildFileTree,
  classifyGitStatus,
  collectDirPaths,
  renderGitFileIconHtml,
  type TreeFile,
  type TreeNode,
} from '@rs/git_visuals';
import { state } from '@rs/state';
import { downloadWorkspaceFile, previewDiff, previewFile } from '@rs/viewer';

let wsFileSearchSeq = 0;

export const extractFilesArray = (res: unknown): string[] | null =>
  isRecord(res) && Array.isArray(res.files)
    ? res.files.filter((f): f is string => typeof f === 'string')
    : null;

export function extractNestedChildrenMap(res: unknown): Record<string, string[]> {
  if (!isRecord(res) || !isRecord(res.nested_children)) return {};
  const out: Record<string, string[]> = {};
  for (const [parent, raw] of Object.entries(res.nested_children)) {
    if (!parent || !Array.isArray(raw)) continue;
    const children = raw.filter((c): c is string => typeof c === 'string' && c.length > 0);
    if (children.length > 0) out[parent] = children;
  }
  return out;
}

export interface WorkspaceFilesMeta {
  compactFolders: boolean;
  nestedExpandDefault: boolean;
  excludedCount: number;
}

export function extractWorkspaceFilesMeta(res: unknown): WorkspaceFilesMeta {
  if (!isRecord(res)) {
    return { compactFolders: true, nestedExpandDefault: false, excludedCount: 0 };
  }
  return {
    compactFolders: typeof res.compact_folders === 'boolean' ? res.compact_folders : true,
    nestedExpandDefault: res.nested_expand_default === true,
    excludedCount: typeof res.excluded_count === 'number' && Number.isFinite(res.excluded_count)
      ? Math.max(0, Math.floor(res.excluded_count))
      : 0,
  };
}

export function filesPanelSignature(): string {
  const first = state.wsFiles[0] || '';
  const last = state.wsFiles[state.wsFiles.length - 1] || '';
  const nestedCount = Object.keys(state.wsNestedChildren || {}).length;
  const git = state.gitStatus?.files?.map((f) => `${f.path}:${f.status}`).join('|') || '';
  return `files:${state.cwd}:${state.wsFiles.length}:${nestedCount}:${
    state.wsCompactFolders ? 1 : 0
  }:${state.wsNestedExpandDefault ? 1 : 0}:${state.wsExcludedCount}:${
    state.wsIncludeExcluded ? 1 : 0
  }:${first}:${last}:${git}`;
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
  const toggleExcludedBtn = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'rs-mini-icon-btn',
  });
  const toggleAllBtn = Object.assign(document.createElement('button'), {
    type: 'button',
    className: 'rs-mini-icon-btn',
  });
  toolbar.append(searchInp, toggleExcludedBtn, toggleAllBtn);

  const listWrap = Object.assign(document.createElement('div'), { className: 'rs-tree-wrap' });
  const { gitMap, dirtyDirs } = buildGitFileMaps();
  const dlIcon = lucideSvg('download', 13);
  const filterLocal = (raw: string): string[] => {
    const q = raw.trim().toLowerCase();
    return q ? state.wsFiles.filter((f) => f.toLowerCase().includes(q)) : state.wsFiles;
  };
  let currentFiles: string[] = [];
  let currentNested: Record<string, string[]> = state.wsNestedChildren || {};
  let currentMeta: WorkspaceFilesMeta = {
    compactFolders: state.wsCompactFolders,
    nestedExpandDefault: state.wsNestedExpandDefault,
    excludedCount: state.wsExcludedCount,
  };

  const buildFilesUrl = (reqCwd: string, reqQuery: string): string => {
    const qPart = reqQuery ? `&q=${encodeURIComponent(reqQuery)}` : '';
    const exPart = state.wsIncludeExcluded ? '&include_excluded=1' : '';
    return `/workspace/files?cwd=${encodeURIComponent(reqCwd)}${qPart}${exPart}`;
  };

  const renderTree = (
    files: string[],
    nestedMap: Record<string, string[]> = state.wsNestedChildren || {},
    meta: WorkspaceFilesMeta = currentMeta,
  ): void => {
    currentFiles = files;
    currentNested = nestedMap;
    currentMeta = meta;
    const showExcludedToggle = meta.excludedCount > 0 || state.wsIncludeExcluded;
    toggleExcludedBtn.hidden = !showExcludedToggle;
    toggleExcludedBtn.classList.toggle('active', state.wsIncludeExcluded);
    const exclNoun = meta.excludedCount === 1 ? 'excluded file' : 'excluded files';
    toggleExcludedBtn.title = state.wsIncludeExcluded
      ? `Hide ${meta.excludedCount} ${exclNoun} (files.exclude)`
      : `Show ${meta.excludedCount} ${exclNoun} (files.exclude)`;
    toggleExcludedBtn.setAttribute('aria-label', toggleExcludedBtn.title);
    toggleExcludedBtn.innerHTML = lucideSvg(state.wsIncludeExcluded ? 'eye' : 'eyeOff', 14);
    toggleExcludedBtn.onclick = async () => {
      const reqCwd = state.cwd;
      const reqQuery = (state.wsFileQuery || '').trim();
      state.wsIncludeExcluded = !state.wsIncludeExcluded;
      const reqSeq = ++wsFileSearchSeq;
      try {
        const res = await apiGet<unknown>(buildFilesUrl(reqCwd, reqQuery));
        if (!listWrap.isConnected || reqSeq !== wsFileSearchSeq || state.cwd !== reqCwd) return;
        const nextFiles = extractFilesArray(res);
        const nextNested = extractNestedChildrenMap(res);
        const nextMeta = extractWorkspaceFilesMeta(res);
        if (nextFiles) {
          if (!reqQuery) {
            state.wsFiles = nextFiles;
            state.wsNestedChildren = nextNested;
          }
          state.wsCompactFolders = nextMeta.compactFolders;
          state.wsNestedExpandDefault = nextMeta.nestedExpandDefault;
          state.wsExcludedCount = nextMeta.excludedCount;
          renderTree(nextFiles, nextNested, nextMeta);
        }
      } catch { /* ignore remote file toggle errors */ }
    };
    listWrap.innerHTML = '';
    if (!files.length) {
      toggleAllBtn.hidden = true;
      listWrap.innerHTML = '<div class="rs-muted">No matching files.</div>';
      return;
    }
    const tree = buildFileTree(files, nestedMap, meta.compactFolders);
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
      renderTree(currentFiles, currentNested, currentMeta);
    };
    const guidesFor = (depth: number): string =>
      depth > 0
        ? `<span class="rs-tree-guides" aria-hidden="true">${
          '<span class="rs-tree-guide"></span>'.repeat(depth)
        }</span>`
        : '';
    const isParentExpanded = (path: string): boolean =>
      isSearching ||
      (meta.nestedExpandDefault
        ? !state.wsCollapsedNestedFiles.has(path)
        : state.wsExpandedNestedFiles.has(path));
    const appendFileRow = (f: TreeFile, depth: number, isNestedChild: boolean): void => {
      const st = gitMap.get(f.path);
      const kind = classifyGitStatus(st);
      const iconHtml = renderGitFileIconHtml(st, 14);
      const safe = escapeHtml(f.name);
      const hasNested = Boolean(f.nested?.length);
      const nestedExp = hasNested && isParentExpanded(f.path);
      const rowCls = [
        'rs-tree-row',
        'rs-tree-file',
        kind === 'del' ? 'is-deleted' : '',
        isNestedChild ? 'rs-tree-nested-child' : '',
        hasNested ? 'rs-tree-nested-parent' : '',
      ].filter(Boolean).join(' ');
      const chevHtml = hasNested
        ? `<button type="button" class="rs-tree-chev rs-tree-nest-btn" data-nest-toggle="${
          escapeHtml(f.path)
        }" aria-expanded="${nestedExp ? 'true' : 'false'}" title="${
          nestedExp ? 'Collapse nested files' : 'Expand nested files'
        }" aria-label="${nestedExp ? 'Collapse' : 'Expand'} nested files for ${safe}">${
          lucideSvg(nestedExp ? 'chevronDown' : 'chevronRight', 13)
        }</button>`
        : '<span class="rs-tree-chev"></span>';
      const nestCountHtml = hasNested
        ? `<span class="rs-tree-count">${f.nested!.length}</span>`
        : '';
      const dlBtnHtml = kind === 'del'
        ? ''
        : `<button type="button" class="rs-mini-icon-btn rs-tree-dl-btn" ` +
          `title="Download ${safe}" aria-label="Download ${safe}">${dlIcon}</button>`;
      const html = `${guidesFor(depth)}${chevHtml}` +
        `<span class="rs-tree-icon">${iconHtml}</span><span class="rs-tree-label">${safe}</span>` +
        `${nestCountHtml}${dlBtnHtml}`;
      const row = makeTreeRow(rowCls, f.path, html);
      const nestBtn = row.querySelector<HTMLButtonElement>('.rs-tree-nest-btn');
      if (nestBtn) {
        nestBtn.onclick = (ev: MouseEvent) => {
          ev.stopPropagation();
          if (meta.nestedExpandDefault) {
            if (state.wsCollapsedNestedFiles.has(f.path)) {
              state.wsCollapsedNestedFiles.delete(f.path);
            } else state.wsCollapsedNestedFiles.add(f.path);
          } else if (state.wsExpandedNestedFiles.has(f.path)) {
            state.wsExpandedNestedFiles.delete(f.path);
          } else state.wsExpandedNestedFiles.add(f.path);
          renderTree(currentFiles, currentNested, currentMeta);
        };
      }
      const dlBtn = row.querySelector<HTMLButtonElement>('.rs-tree-dl-btn');
      if (dlBtn) {
        dlBtn.onclick = (
          ev: MouseEvent,
        ) => (ev.stopPropagation(), void downloadWorkspaceFile(f.path));
      }
      row.onclick = () => void (kind === 'del' ? previewDiff(f.path) : previewFile(f.path));
      listWrap.appendChild(row);
      if (nestedExp && f.nested) {
        for (const child of f.nested) appendFileRow(child, depth + 1, true);
      }
    };
    const appendNode = (dirNode: TreeNode, depth: number): void => {
      const guides = guidesFor(depth);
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
          renderTree(currentFiles, currentNested, currentMeta);
        };
        listWrap.appendChild(row);
        if (exp) appendNode(d, depth + 1);
      }
      for (const f of dirNode.files) appendFileRow(f, depth, false);
    };
    appendNode(tree, 0);
  };

  searchInp.oninput = () => {
    state.wsFileQuery = searchInp.value;
    const reqQuery = state.wsFileQuery.trim();
    const reqCwd = state.cwd;
    renderTree(filterLocal(state.wsFileQuery), state.wsNestedChildren || {}, currentMeta);
    if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
    const reqSeq = ++wsFileSearchSeq;
    state.wsFileSearchTimer = setTimeout(async () => {
      const isCurrent = (): boolean =>
        listWrap.isConnected && reqSeq === wsFileSearchSeq &&
        state.cwd === reqCwd && state.wsFileQuery.trim() === reqQuery;
      if (!isCurrent()) return;
      try {
        const res = await apiGet<unknown>(buildFilesUrl(reqCwd, reqQuery));
        const files = extractFilesArray(res);
        if (isCurrent() && files) {
          renderTree(files, extractNestedChildrenMap(res), extractWorkspaceFilesMeta(res));
        }
      } catch { /* ignore remote file search errors */ }
    }, 160);
  };
  body.append(toolbar, listWrap);
  renderTree(filterLocal(state.wsFileQuery || ''), state.wsNestedChildren || {}, currentMeta);
}

export function resetInspectorFilesForTest(): void {
  wsFileSearchSeq = 0;
  if (state.wsFileSearchTimer != null) clearTimeout(state.wsFileSearchTimer);
  state.wsFileSearchTimer = null;
}
