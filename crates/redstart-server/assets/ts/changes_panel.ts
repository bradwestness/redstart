/** Interactive Changes panel enhancement: Tree/Flat view toggle, filter, and Staged/Unstaged grouping. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import {
  renderDiffCountsHtml,
  renderGitFileIconHtml,
  renderLeadingPathHtml,
} from '@rs/git_visuals';

export interface ChangeFileItem {
  path: string;
  status: string;
  staged: boolean;
  indexStatus: string | null;
  worktreeStatus: string | null;
  added: number;
  removed: number;
  binary: boolean;
  generated?: boolean;
  vendored?: boolean;
  oldPath: string | null;
  tooltip: string;
}

export interface ChangeSection {
  key: 'staged' | 'unstaged' | 'all' | 'generated';
  label: string;
  items: ChangeFileItem[];
}

interface ChangeTreeNode {
  name: string;
  path: string;
  dirs: ChangeTreeNode[];
  files: ChangeFileItem[];
}

interface MutableChangeDir {
  name: string;
  path: string;
  dirs: Map<string, MutableChangeDir>;
  files: ChangeFileItem[];
}

const VIEW_MODE_KEY = 'rs_changes_view_mode';

export interface ChangesInputFocusSnapshot {
  selectionStart: number | null;
  selectionEnd: number | null;
}

let changesViewMode: 'flat' | 'tree' = readSavedViewMode();
let changesFilterQuery = '';
const collapsedSections = new Set<string>(['generated']);
const collapsedTreeDirs = new Set<string>();
let lastChangesItems: ChangeFileItem[] = [];
let lastChangesCwd: string | null = null;

function resetCollapsedDefaults(): void {
  collapsedSections.clear();
  collapsedSections.add('generated');
  collapsedTreeDirs.clear();
}

export function resetChangesPanelState(): void {
  changesFilterQuery = '';
  resetCollapsedDefaults();
  lastChangesItems = [];
  lastChangesCwd = null;
}

function readSavedViewMode(): 'flat' | 'tree' {
  try {
    return globalThis.localStorage?.getItem(VIEW_MODE_KEY) === 'tree' ? 'tree' : 'flat';
  } catch {
    return 'flat';
  }
}

export function getChangesViewMode(): 'flat' | 'tree' {
  return changesViewMode;
}

export function setChangesViewMode(mode: 'flat' | 'tree'): void {
  changesViewMode = mode;
  try {
    globalThis.localStorage?.setItem(VIEW_MODE_KEY, mode);
  } catch {
    /* ignore storage failures */
  }
}

export function getChangesFileItems(): readonly ChangeFileItem[] {
  return lastChangesItems;
}

const isSecondaryChange = (f: ChangeFileItem): boolean => Boolean(f.generated || f.vendored);

/** Resolves explicit file paths for scoped section bulk stage/unstage, or null for `--all`. */
export function resolveScopedBulkPaths(
  items: readonly ChangeFileItem[],
  scope: string,
  op: string | undefined,
): string[] | null {
  if (scope !== 'generated' && scope !== 'primary') return null;
  const wantSecondary = scope === 'generated';
  const unstage = op === 'unstage-all';
  const paths = Array.from(
    new Set(
      items
        .filter((f) =>
          isSecondaryChange(f) === wantSecondary &&
          (unstage
            ? Boolean(f.indexStatus) || (f.staged && f.status !== '??')
            : Boolean(f.worktreeStatus) || !f.staged || f.status === '??')
        )
        .map((f) => f.path),
    ),
  );
  return paths.length > 0 ? paths : null;
}

export function parseChangesItemsFromDom(changesPanel: HTMLElement): ChangeFileItem[] {
  return Array.from(
    changesPanel.querySelectorAll<HTMLElement>('.rs-file-row[data-preview-diff]'),
    (row) => {
      const path = row.dataset.previewDiff || '';
      const status = row.dataset.gitStatus || 'M';
      const staged = row.dataset.gitStaged === '1';
      const indexStatus = row.dataset.gitIndexStatus || null;
      const worktreeStatus = row.dataset.gitWorktreeStatus || null;
      const added = Number.parseInt(row.dataset.gitAdded || '0', 10) || 0;
      const removed = Number.parseInt(row.dataset.gitRemoved || '0', 10) || 0;
      const binary = row.dataset.gitBinary === '1';
      const generated = row.dataset.gitGenerated === '1';
      const vendored = row.dataset.gitVendored === '1';
      const oldPath = row.dataset.gitOldPath || null;
      return {
        path,
        status,
        staged,
        indexStatus,
        worktreeStatus,
        added,
        removed,
        binary,
        generated,
        vendored,
        oldPath,
        tooltip: row.title || path,
      };
    },
  ).filter((item) => item.path.length > 0);
}

/**
 * Splits changed files into Staged and Unstaged sections when both kinds exist; otherwise
 * returns a single ungrouped section so simple working trees stay compact. Files marked
 * `linguist-generated` in `.gitattributes` are placed in a dedicated Generated section.
 */
export function groupChangeSections(items: readonly ChangeFileItem[]): ChangeSection[] {
  const primary: ChangeFileItem[] = [];
  const secondary: ChangeFileItem[] = [];
  for (const item of items) {
    if (isSecondaryChange(item)) secondary.push(item);
    else primary.push(item);
  }
  const sections: ChangeSection[] = [];
  if (primary.length > 0) {
    const staged: ChangeFileItem[] = [];
    const unstaged: ChangeFileItem[] = [];
    for (const item of primary) {
      const hasIndex = Boolean(item.indexStatus) || (item.staged && item.status !== '??');
      const hasWorktree = Boolean(item.worktreeStatus) || !hasIndex;
      if (hasIndex) staged.push(item);
      if (hasWorktree) unstaged.push(item);
    }
    if (staged.length > 0 && unstaged.length > 0) {
      sections.push(
        { key: 'staged', label: 'Staged', items: staged },
        { key: 'unstaged', label: 'Changes', items: unstaged },
      );
    } else {
      sections.push({ key: 'all', label: 'Changes', items: primary });
    }
  }
  if (secondary.length > 0) {
    const hasGen = secondary.some((f) => f.generated);
    const hasVendor = secondary.some((f) => f.vendored);
    const label = hasGen && hasVendor
      ? 'Generated & Vendored'
      : hasVendor
      ? 'Vendored'
      : 'Generated';
    sections.push({ key: 'generated', label, items: secondary });
  }
  return sections;
}

const byName = (a: { name: string }, b: { name: string }): number =>
  a.name.toLowerCase().localeCompare(b.name.toLowerCase());

export function buildChangesTree(items: readonly ChangeFileItem[]): ChangeTreeNode {
  const root: MutableChangeDir = { name: '', path: '', dirs: new Map(), files: [] };
  for (const item of items) {
    const norm = item.path.replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = norm.split('/').filter(Boolean);
    if (!parts.length) continue;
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
    node.files.push(item);
  }
  const finalize = (d: MutableChangeDir, isRoot: boolean): ChangeTreeNode => {
    const dirs = [...d.dirs.values()].sort(byName).map((c) => finalize(c, false));
    const files = d.files.slice().sort((a, b) =>
      a.path.toLowerCase().localeCompare(b.path.toLowerCase())
    );
    const only = dirs[0];
    if (!isRoot && !files.length && dirs.length === 1 && only) {
      return { ...only, name: `${d.name}/${only.name}` };
    }
    return { name: d.name, path: d.path, dirs, files };
  };
  return finalize(root, true);
}

function renderFileActionButtonsHtml(f: ChangeFileItem, sectionKey: string): string {
  const isStagedRow = sectionKey === 'staged' ||
    ((sectionKey === 'all' || sectionKey === 'generated') && f.staged && !f.worktreeStatus &&
      f.status !== '??');
  const ep = escapeHtml(f.path);
  if (isStagedRow) {
    return (
      `<span class="rs-file-row-actions">` +
      `<button type="button" class="rs-mini-icon-btn" data-git-file-action="unstage"` +
      ` data-git-path="${ep}" title="Unstage file" aria-label="Unstage ${ep}">${
        lucideSvg('minus', 12)
      }</button></span>`
    );
  }
  return (
    `<span class="rs-file-row-actions">` +
    `<button type="button" class="rs-mini-icon-btn" data-git-file-action="discard"` +
    ` data-git-path="${ep}" title="Discard changes" aria-label="Discard ${ep}">${
      lucideSvg('undo2', 12)
    }</button>` +
    `<button type="button" class="rs-mini-icon-btn" data-git-file-action="stage"` +
    ` data-git-path="${ep}" title="Stage file" aria-label="Stage ${ep}">${
      lucideSvg('plus', 12)
    }</button></span>`
  );
}

function renderSecondaryBadgesHtml(f: ChangeFileItem): string {
  const gen = f.generated
    ? '<span class="rs-diff-gen" title="Marked linguist-generated in .gitattributes">GEN</span>'
    : '';
  const vendor = f.vendored
    ? '<span class="rs-diff-gen" title="Marked linguist-vendored in .gitattributes">VENDOR</span>'
    : '';
  return gen + vendor;
}

function renderFlatRowHtml(f: ChangeFileItem, sectionKey: string): string {
  const statusForSection = sectionKey === 'staged'
    ? (f.indexStatus || f.status)
    : sectionKey === 'unstaged'
    ? (f.worktreeStatus || f.status)
    : f.status;
  const countsHtml = renderDiffCountsHtml(f.added, f.removed, f.binary);
  const badgesHtml = renderSecondaryBadgesHtml(f);
  const rowCls = isSecondaryChange(f) ? 'rs-file-row rs-file-generated' : 'rs-file-row';
  const oldAttr = f.oldPath ? ` data-git-old-path="${escapeHtml(f.oldPath)}"` : '';
  return `<div class="${rowCls}" title="${escapeHtml(f.tooltip)}" data-preview-diff="${
    escapeHtml(f.path)
  }" data-git-status="${escapeHtml(f.status)}" data-git-staged="${
    f.staged ? '1' : '0'
  }" data-git-generated="${f.generated ? '1' : '0'}" data-git-vendored="${
    f.vendored ? '1' : '0'
  }"${oldAttr}>${renderGitFileIconHtml(statusForSection, 14)}${
    renderLeadingPathHtml(f.path)
  }<span class="rs-file-stats">${badgesHtml}${countsHtml}</span>${
    renderFileActionButtonsHtml(f, sectionKey)
  }</div>`;
}

function renderTreeNodesHtml(
  node: ChangeTreeNode,
  depth: number,
  sectionKey: string,
  isFiltering: boolean,
): string {
  const guides = depth > 0
    ? `<span class="rs-tree-guides" aria-hidden="true">${
      '<span class="rs-tree-guide"></span>'.repeat(depth)
    }</span>`
    : '';
  let out = '';
  for (const d of node.dirs) {
    const dirKey = `${sectionKey}:${d.path}`;
    const expanded = isFiltering || !collapsedTreeDirs.has(dirKey);
    const chev = lucideSvg(expanded ? 'chevronDown' : 'chevronRight', 13);
    const fld = lucideSvg(expanded ? 'folderOpen' : 'folder', 14);
    out +=
      `<div class="rs-tree-row rs-tree-dir" data-changes-dir-key="${escapeHtml(dirKey)}" title="${
        escapeHtml(d.path)
      }">${guides}<span class="rs-tree-chev">${chev}</span>` +
      `<span class="rs-tree-icon">${fld}</span><span class="rs-tree-label">${
        escapeHtml(d.name)
      }</span></div>`;
    if (expanded) out += renderTreeNodesHtml(d, depth + 1, sectionKey, isFiltering);
  }
  for (const f of node.files) {
    const statusForSection = sectionKey === 'staged'
      ? (f.indexStatus || f.status)
      : sectionKey === 'unstaged'
      ? (f.worktreeStatus || f.status)
      : f.status;
    const leaf = f.path.split('/').pop() || f.path;
    const countsHtml = renderDiffCountsHtml(f.added, f.removed, f.binary);
    const badgesHtml = renderSecondaryBadgesHtml(f);
    const rowCls = isSecondaryChange(f)
      ? 'rs-tree-row rs-tree-file rs-file-row rs-file-generated'
      : 'rs-tree-row rs-tree-file rs-file-row';
    out += `<div class="${rowCls}" title="${escapeHtml(f.tooltip)}" data-preview-diff="${
      escapeHtml(f.path)
    }" data-git-status="${escapeHtml(f.status)}" data-git-generated="${
      f.generated ? '1' : '0'
    }" data-git-vendored="${
      f.vendored ? '1' : '0'
    }">${guides}<span class="rs-tree-chev"></span><span class="rs-tree-icon">${
      renderGitFileIconHtml(statusForSection, 14)
    }</span><span class="rs-tree-label">${
      escapeHtml(leaf)
    }</span><span class="rs-file-stats">${badgesHtml}${countsHtml}</span>${
      renderFileActionButtonsHtml(f, sectionKey)
    }</div>`;
  }
  return out;
}

function renderEnhancedListHtml(
  items: readonly ChangeFileItem[],
  query: string,
  mode: 'flat' | 'tree',
): string {
  const q = query.trim().toLowerCase();
  const filtered = q
    ? items.filter((f) =>
      f.path.toLowerCase().includes(q) || (f.oldPath?.toLowerCase().includes(q) ?? false)
    )
    : items;
  if (!filtered.length) {
    return '<div class="rs-muted" style="padding:0.35rem 0.45rem;">No matching changed files.</div>';
  }
  const sections = groupChangeSections(filtered);
  const hasGeneratedSection = sections.some((s) => s.key === 'generated');
  return sections
    .map((sec) => {
      const collapsed = !q && collapsedSections.has(sec.key);
      const bodyHtml = collapsed
        ? ''
        : mode === 'tree'
        ? `<div class="rs-tree-wrap">${
          renderTreeNodesHtml(buildChangesTree(sec.items), 0, sec.key, Boolean(q))
        }</div>`
        : sec.items.map((f) => renderFlatRowHtml(f, sec.key)).join('');
      const allStaged = sec.key === 'staged' ||
        ((sec.key === 'all' || sec.key === 'generated') &&
          sec.items.every((f) => f.staged && !f.worktreeStatus && f.status !== '??'));
      const bulkAction = allStaged ? 'unstage-all' : 'stage-all';
      const scopeAttr = hasGeneratedSection
        ? ` data-git-bulk-scope="${sec.key === 'generated' ? 'generated' : 'primary'}"`
        : '';
      const bulkTitle = sec.key === 'generated'
        ? (allStaged ? 'Unstage generated files' : 'Stage generated files')
        : (allStaged ? 'Unstage all changes' : 'Stage all changes');
      const bulkIcon = allStaged ? 'minus' : 'plus';
      const chev = lucideSvg(collapsed ? 'chevronRight' : 'chevronDown', 13);
      const secCls = sec.key === 'generated'
        ? 'rs-changes-section rs-changes-section-generated'
        : 'rs-changes-section';
      return `<div class="${secCls}"><div class="rs-changes-sec-row"><button type="button" class="rs-changes-sec-hdr" data-changes-sec="${sec.key}" aria-expanded="${
        collapsed ? 'false' : 'true'
      }"><span>${chev} ${
        escapeHtml(sec.label)
      }</span><span class="rs-tree-count">${sec.items.length}</span></button>` +
        `<button type="button" class="rs-mini-icon-btn" data-git-bulk="${bulkAction}"${scopeAttr} title="${bulkTitle}" aria-label="${bulkTitle}">${
          lucideSvg(bulkIcon, 12)
        }</button></div>${bodyHtml}</div>`;
    })
    .join('');
}

/** Progressively enhances the HTMX-rendered Changes panel with filter, Tree/Flat toggle, and Staged/Unstaged groups. */
export function enhanceChangesPanel(
  changesPanel: HTMLElement,
  cwd?: string,
  restoreFocus?: ChangesInputFocusSnapshot | null,
): ChangeFileItem[] {
  if (cwd !== undefined) {
    if (lastChangesCwd !== null && lastChangesCwd !== cwd) {
      changesFilterQuery = '';
      resetCollapsedDefaults();
    }
    lastChangesCwd = cwd;
  }
  const items = parseChangesItemsFromDom(changesPanel);
  lastChangesItems = items;
  const listEl = changesPanel.querySelector<HTMLElement>('.rs-file-list');
  if (!listEl || !items.length) return items;

  const toolbar = document.createElement('div');
  toolbar.className = 'rs-files-toolbar rs-changes-toolbar';
  const searchInp = document.createElement('input');
  searchInp.type = 'search';
  searchInp.placeholder = 'Filter changed files…';
  searchInp.value = changesFilterQuery;
  searchInp.dataset.changesCwd = cwd ?? '';
  searchInp.setAttribute('aria-label', 'Filter changed files');

  const modeBtn = document.createElement('button');
  modeBtn.type = 'button';
  modeBtn.className = 'rs-mini-icon-btn';
  const syncModeBtn = (): void => {
    const isTree = changesViewMode === 'tree';
    modeBtn.title = isTree ? 'Switch to flat list view' : 'Switch to folder tree view';
    modeBtn.setAttribute('aria-label', modeBtn.title);
    modeBtn.classList.toggle('active', isTree);
    modeBtn.innerHTML = lucideSvg(isTree ? 'list' : 'folderTree', 14);
  };
  syncModeBtn();
  toolbar.append(searchInp, modeBtn);
  listEl.parentElement?.insertBefore(toolbar, listEl);

  const redraw = (): void => {
    listEl.innerHTML = renderEnhancedListHtml(items, changesFilterQuery, changesViewMode);
  };

  searchInp.oninput = () => {
    changesFilterQuery = searchInp.value;
    redraw();
  };
  modeBtn.onclick = () => {
    setChangesViewMode(changesViewMode === 'tree' ? 'flat' : 'tree');
    syncModeBtn();
    redraw();
  };
  listEl.addEventListener('click', (ev: Event) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    const secBtn = target.closest<HTMLElement>('[data-changes-sec]');
    if (secBtn?.dataset.changesSec) {
      ev.stopPropagation();
      const k = secBtn.dataset.changesSec;
      if (collapsedSections.has(k)) collapsedSections.delete(k);
      else collapsedSections.add(k);
      redraw();
      return;
    }
    const dirRow = target.closest<HTMLElement>('[data-changes-dir-key]');
    if (dirRow?.dataset.changesDirKey) {
      ev.stopPropagation();
      const k = dirRow.dataset.changesDirKey;
      if (collapsedTreeDirs.has(k)) collapsedTreeDirs.delete(k);
      else collapsedTreeDirs.add(k);
      redraw();
    }
  });

  redraw();
  if (restoreFocus && searchInp.isConnected) {
    searchInp.focus();
    if (
      typeof searchInp.setSelectionRange === 'function' &&
      restoreFocus.selectionStart !== null
    ) {
      const len = searchInp.value.length;
      const start = Math.max(0, Math.min(len, restoreFocus.selectionStart));
      const end = Math.max(start, Math.min(len, restoreFocus.selectionEnd ?? start));
      searchInp.setSelectionRange(start, end);
    }
  }
  return items;
}
