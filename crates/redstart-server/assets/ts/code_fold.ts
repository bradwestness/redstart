/** Host-driven semantic code folding model, diff-row projection, and delegated table toggling. */
import { escapeHtml, lucideSvg } from '@rs/dom';

export const FOLD_KIND = Object.freeze({
  REGION: 0,
  COMMENT: 1,
  IMPORTS: 2,
  HUNK: 3,
});

export interface FoldRange {
  start: number;
  end: number;
  kind: number;
}

export interface FoldMappedRow {
  origLineIdx: number | null;
}

export interface SplitFoldMappedRow {
  origIndices: readonly number[];
  isHunk: boolean;
}

const MAX_CLIENT_FOLDS = 2_048;

const boundFoldContainers = new WeakSet<HTMLElement>();
const tableCollapsedState = new WeakMap<HTMLTableElement, Set<number>>();

function parseRawFoldTuple(
  entry: unknown,
): { start: number; end: number; kind: number } | null {
  if (!Array.isArray(entry) || entry.length < 2) return null;
  const rawStart: unknown = entry[0];
  const rawEnd: unknown = entry[1];
  if (
    typeof rawStart !== 'number' || typeof rawEnd !== 'number' ||
    !Number.isFinite(rawStart) || !Number.isFinite(rawEnd)
  ) {
    return null;
  }
  const start = Math.floor(rawStart);
  const end = Math.floor(rawEnd);
  if (start < 0 || end <= start) return null;
  let kind: number = FOLD_KIND.REGION;
  if (entry.length >= 3) {
    const rawKind: unknown = entry[2];
    if (typeof rawKind !== 'number' || !Number.isFinite(rawKind)) return null;
    kind = Math.floor(rawKind);
  }
  return { start, end, kind };
}

function foldPriority(kind: number): number {
  if (kind === FOLD_KIND.HUNK) return 4;
  if (kind === FOLD_KIND.REGION) return 3;
  if (kind === FOLD_KIND.IMPORTS) return 2;
  if (kind === FOLD_KIND.COMMENT) return 1;
  return 0;
}

/** Validates, deduplicates, sorts, and enforces strict well-nestedness on fold ranges. */
export function normalizeClientFolds(
  rawFolds: readonly (readonly number[])[] | null | undefined,
  rowCount: number,
): FoldRange[] {
  if (!Array.isArray(rawFolds) || rawFolds.length === 0 || rowCount < 2) return [];
  const valid: FoldRange[] = [];
  const count = Math.min(rawFolds.length, MAX_CLIENT_FOLDS);
  for (let i = 0; i < count; i++) {
    const parsed = parseRawFoldTuple(rawFolds[i]);
    if (!parsed || parsed.end >= rowCount) continue;
    valid.push(parsed);
  }
  if (!valid.length) return [];
  valid.sort((a, b) =>
    (a.start - b.start) || (foldPriority(b.kind) - foldPriority(a.kind)) || (b.end - a.end)
  );
  const out: FoldRange[] = [];
  const activeEnds: number[] = [];
  let lastStart = -1;
  for (const cand of valid) {
    if (cand.start === lastStart) continue;
    while (activeEnds.length > 0 && cand.start > activeEnds[activeEnds.length - 1]!) {
      activeEnds.pop();
    }
    if (activeEnds.length > 0 && cand.end > activeEnds[activeEnds.length - 1]!) {
      continue;
    }
    out.push(cand);
    activeEnds.push(cand.end);
    lastStart = cand.start;
    if (out.length >= MAX_CLIENT_FOLDS) break;
  }
  return out;
}

/** Projects host raw-diff folds onto unified diff table row indices. */
export function mapDiffFoldsToUnifiedRows(
  rows: readonly FoldMappedRow[],
  rawFolds: readonly (readonly number[])[] | null | undefined,
): FoldRange[] {
  if (!Array.isArray(rawFolds) || !rawFolds.length || rows.length < 2) return [];
  const origToRow = new Map<number, number>();
  for (let i = 0; i < rows.length; i++) {
    const orig = rows[i]?.origLineIdx;
    if (orig != null && orig >= 0 && !origToRow.has(orig)) origToRow.set(orig, i);
  }
  const mapped: number[][] = [];
  const count = Math.min(rawFolds.length, MAX_CLIENT_FOLDS);
  for (let i = 0; i < count; i++) {
    const parsed = parseRawFoldTuple(rawFolds[i]);
    if (!parsed) continue;
    const startRow = origToRow.get(parsed.start);
    const endRow = origToRow.get(parsed.end);
    if (startRow !== undefined && endRow !== undefined && endRow > startRow) {
      mapped.push([startRow, endRow, parsed.kind]);
    }
  }
  return normalizeClientFolds(mapped, rows.length);
}

interface SplitFoldIndex {
  n: number;
  origToRow: Map<number, number>;
  segMin: Float64Array;
  segMax: Float64Array;
  hunkEnd: Int32Array;
  suffixMin: Float64Array;
}

function buildSplitFoldIndex(rows: readonly SplitFoldMappedRow[]): SplitFoldIndex {
  const n = rows.length;
  const origToRow = new Map<number, number>();
  const segMin = new Float64Array(2 * n);
  const segMax = new Float64Array(2 * n);
  for (let i = 0; i < n; i++) {
    let lo = Infinity;
    let hi = -Infinity;
    for (const orig of rows[i]!.origIndices) {
      if (orig >= 0 && !origToRow.has(orig)) origToRow.set(orig, i);
      if (orig < lo) lo = orig;
      if (orig > hi) hi = orig;
    }
    segMin[n + i] = lo;
    segMax[n + i] = hi;
  }
  for (let i = n - 1; i > 0; i--) {
    segMin[i] = Math.min(segMin[i << 1]!, segMin[(i << 1) | 1]!);
    segMax[i] = Math.max(segMax[i << 1]!, segMax[(i << 1) | 1]!);
  }
  const hunkEnd = new Int32Array(n);
  const suffixMin = new Float64Array(n);
  let curHunkEnd = n - 1;
  let curSuffixMin = Infinity;
  for (let i = n - 1; i >= 0; i--) {
    curSuffixMin = Math.min(curSuffixMin, segMin[n + i]!);
    hunkEnd[i] = curHunkEnd;
    suffixMin[i] = curSuffixMin;
    if (rows[i]!.isHunk) {
      curHunkEnd = i - 1;
      curSuffixMin = Infinity;
    }
  }
  return { n, origToRow, segMin, segMax, hunkEnd, suffixMin };
}

function querySplitRangeMinMax(
  index: SplitFoldIndex,
  left: number,
  right: number,
): [number, number] {
  let lo = Infinity;
  let hi = -Infinity;
  let l = left + index.n;
  let r = right + index.n;
  while (l <= r) {
    if ((l & 1) === 1) {
      if (index.segMin[l]! < lo) lo = index.segMin[l]!;
      if (index.segMax[l]! > hi) hi = index.segMax[l]!;
      l++;
    }
    if ((r & 1) === 0) {
      if (index.segMin[r]! < lo) lo = index.segMin[r]!;
      if (index.segMax[r]! > hi) hi = index.segMax[r]!;
      r--;
    }
    l >>= 1;
    r >>= 1;
  }
  return [lo, hi];
}

function findLastSplitRowAtMost(
  suffixMin: Float64Array,
  startRow: number,
  limitRow: number,
  origEnd: number,
): number {
  let lo = startRow;
  let hi = limitRow;
  let best = startRow;
  while (lo <= hi) {
    const mid = (lo + hi) >>> 1;
    if (suffixMin[mid]! <= origEnd) {
      best = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return best;
}

/** Projects host raw-diff folds onto side-by-side split table row indices without bisecting pairs. */
export function mapDiffFoldsToSplitRows(
  rows: readonly SplitFoldMappedRow[],
  rawFolds: readonly (readonly number[])[] | null | undefined,
): FoldRange[] {
  if (!Array.isArray(rawFolds) || !rawFolds.length || rows.length < 2) return [];
  const index = buildSplitFoldIndex(rows);
  const mapped: number[][] = [];
  const count = Math.min(rawFolds.length, MAX_CLIENT_FOLDS);
  for (let i = 0; i < count; i++) {
    const parsed = parseRawFoldTuple(rawFolds[i]);
    if (!parsed) continue;
    const { start: origStart, end: origEnd, kind } = parsed;
    const startRow = index.origToRow.get(origStart);
    if (startRow === undefined) continue;
    const limitRow = index.hunkEnd[startRow]!;
    const endRow = findLastSplitRowAtMost(index.suffixMin, startRow, limitRow, origEnd);
    if (endRow <= startRow) continue;
    if (kind !== FOLD_KIND.HUNK) {
      const [minOrig, maxOrig] = querySplitRangeMinMax(index, startRow, endRow);
      if (minOrig < origStart || maxOrig > origEnd) continue;
    }
    mapped.push([startRow, endRow, kind]);
  }
  return normalizeClientFolds(mapped, rows.length);
}

/** Computes hidden row flags in a single O(N) pass over sorted, well-nested folds. */
export function computeHiddenRows(
  rowCount: number,
  folds: readonly FoldRange[],
  collapsedStarts: ReadonlySet<number>,
): boolean[] {
  const hidden = new Array<boolean>(rowCount).fill(false);
  if (collapsedStarts.size === 0 || folds.length === 0) return hidden;
  const foldByStart = new Map<number, FoldRange>();
  for (const f of folds) foldByStart.set(f.start, f);
  let hiddenUntil = -1;
  for (let i = 0; i < rowCount; i++) {
    if (i <= hiddenUntil) {
      hidden[i] = true;
      continue;
    }
    const f = foldByStart.get(i);
    if (f && collapsedStarts.has(i)) {
      hiddenUntil = Math.max(hiddenUntil, f.end);
    }
  }
  return hidden;
}

export function foldLabelForKind(hiddenCount: number, kind: number): string {
  const noun = hiddenCount === 1 ? 'line' : 'lines';
  if (kind === FOLD_KIND.COMMENT) return `… ${hiddenCount} comment ${noun}`;
  if (kind === FOLD_KIND.IMPORTS) return `… ${hiddenCount} import ${noun}`;
  if (kind === FOLD_KIND.HUNK) return `… ${hiddenCount} ${noun} hidden`;
  return `… ${hiddenCount} ${noun}`;
}

export function renderFoldButtonHtml(rowIdx: number, kind: number, collapsed = false): string {
  const title = collapsed
    ? 'Expand folded block'
    : (kind === FOLD_KIND.HUNK ? 'Collapse hunk' : 'Fold block');
  return `<button type="button" class="rs-fold-btn" data-fold-toggle="${rowIdx}" aria-expanded="${
    collapsed ? 'false' : 'true'
  }" aria-label="${title}" title="${title}">${
    lucideSvg(collapsed ? 'chevronRight' : 'chevronDown', 12)
  }</button>`;
}

export function renderFoldPillHtml(
  rowIdx: number,
  hiddenCount: number,
  kind: number,
  collapsed = false,
): string {
  const label = escapeHtml(foldLabelForKind(hiddenCount, kind));
  return `<button type="button" class="rs-fold-pill" data-fold-toggle="${rowIdx}" title="Click to unfold"${
    collapsed ? '' : ' hidden'
  }>${label}</button>`;
}

export function foldRowAttrs(rowIdx: number, fold: FoldRange | undefined): string {
  return fold
    ? ` data-fold-idx="${rowIdx}" data-fold-end="${fold.end}" data-fold-kind="${fold.kind}"`
    : ` data-fold-idx="${rowIdx}"`;
}

export function foldRowWidgets(
  rowIdx: number,
  fold: FoldRange | undefined,
): { btn: string; pill: string } {
  if (!fold) return { btn: '', pill: '' };
  return {
    btn: renderFoldButtonHtml(rowIdx, fold.kind, false),
    pill: renderFoldPillHtml(rowIdx, fold.end - fold.start, fold.kind, false),
  };
}

export function renderFoldToolbarHtml(hasCollapsibleCommentsOrImports: boolean): string {
  const commentBtn = hasCollapsibleCommentsOrImports
    ? `<button type="button" class="rs-mini-icon-btn rs-fold-action-btn" data-fold-action="fold-comments" aria-label="Fold comments and imports" title="Fold comments and imports">${
      lucideSvg('list', 13)
    }</button>`
    : '';
  return `<span class="rs-fold-toolbar">${commentBtn}` +
    `<button type="button" class="rs-mini-icon-btn rs-fold-action-btn" data-fold-action="fold-all" aria-label="Fold all" title="Fold all">${
      lucideSvg('chevronsDownUp', 13)
    }</button>` +
    `<button type="button" class="rs-mini-icon-btn rs-fold-action-btn" data-fold-action="unfold-all" aria-label="Unfold all" title="Unfold all">${
      lucideSvg('chevronsUpDown', 13)
    }</button></span>`;
}

function getOrCreateCollapsedSet(table: HTMLTableElement): Set<number> {
  let set = tableCollapsedState.get(table);
  if (!set) {
    set = new Set<number>();
    tableCollapsedState.set(table, set);
  }
  return set;
}

function getFoldableRows(table: HTMLTableElement): HTMLTableRowElement[] {
  return Array.from(table.querySelectorAll<HTMLTableRowElement>('tr')).filter((tr) =>
    tr.dataset.foldIdx !== undefined
  );
}

export function syncFoldableTableDom(table: HTMLTableElement): void {
  const collapsed = getOrCreateCollapsedSet(table);
  const rows = getFoldableRows(table);
  let hiddenUntil = -1;

  for (const tr of rows) {
    const idx = parseInt(tr.dataset.foldIdx || '-1', 10);
    if (Number.isNaN(idx) || idx < 0) continue;
    if (idx <= hiddenUntil) {
      tr.classList.add('rs-fold-hidden');
      continue;
    }
    tr.classList.remove('rs-fold-hidden');
    const endRaw = tr.dataset.foldEnd;
    if (endRaw === undefined) continue;
    const endIdx = parseInt(endRaw, 10);
    if (Number.isNaN(endIdx) || endIdx <= idx) continue;

    const isCollapsed = collapsed.has(idx);
    tr.classList.toggle('rs-fold-collapsed', isCollapsed);
    const btn = tr.querySelector<HTMLButtonElement>('.rs-fold-btn');
    if (btn) {
      btn.setAttribute('aria-expanded', isCollapsed ? 'false' : 'true');
      const kind = parseInt(tr.dataset.foldKind || '0', 10) || 0;
      const nextLabel = isCollapsed
        ? 'Expand folded block'
        : (kind === FOLD_KIND.HUNK ? 'Collapse hunk' : 'Fold block');
      btn.setAttribute('aria-label', nextLabel);
      btn.title = nextLabel;
      btn.innerHTML = lucideSvg(isCollapsed ? 'chevronRight' : 'chevronDown', 12);
    }
    const pill = tr.querySelector<HTMLButtonElement>('.rs-fold-pill');
    if (pill) {
      pill.hidden = !isCollapsed;
    }
    if (isCollapsed) {
      hiddenUntil = Math.max(hiddenUntil, endIdx);
    }
  }
}

/** Removes a foldable table row (e.g. a fully expanded hunk separator) and unfolds its body. */
export function removeFoldableRowAndSync(row: HTMLTableRowElement): void {
  const table = typeof row.closest === 'function'
    ? row.closest<HTMLTableElement>('.rs-fold-table')
    : null;
  const idx = parseInt(row.dataset.foldIdx || '-1', 10);
  const collapsed = table ? tableCollapsedState.get(table) : undefined;
  const wasCollapsed = Boolean(
    collapsed && !Number.isNaN(idx) && idx >= 0 && collapsed.delete(idx),
  );
  row.remove();
  if (table && wasCollapsed) {
    syncFoldableTableDom(table);
  }
}

export function applyFoldActionToTable(
  table: HTMLTableElement,
  action: 'fold-all' | 'unfold-all' | 'fold-comments',
): void {
  const collapsed = getOrCreateCollapsedSet(table);
  if (action === 'unfold-all') {
    collapsed.clear();
    syncFoldableTableDom(table);
    return;
  }
  const rows = getFoldableRows(table);
  if (action === 'fold-comments') {
    for (const tr of rows) {
      if (tr.dataset.foldEnd === undefined) continue;
      const kind = parseInt(tr.dataset.foldKind || '0', 10);
      if (kind === FOLD_KIND.COMMENT || kind === FOLD_KIND.IMPORTS) {
        const idx = parseInt(tr.dataset.foldIdx || '-1', 10);
        if (idx >= 0) collapsed.add(idx);
      }
    }
    syncFoldableTableDom(table);
    return;
  }
  // fold-all: fold top-level folds (preserving non-hunk blocks or collapsing all hunks if diff).
  let coveredUntil = -1;
  for (const tr of rows) {
    const idx = parseInt(tr.dataset.foldIdx || '-1', 10);
    if (idx < 0 || tr.dataset.foldEnd === undefined) continue;
    const endIdx = parseInt(tr.dataset.foldEnd, 10);
    if (Number.isNaN(endIdx) || endIdx <= idx) continue;
    if (idx > coveredUntil) {
      collapsed.add(idx);
      coveredUntil = endIdx;
    }
  }
  syncFoldableTableDom(table);
}

/** Wires delegated click listeners for fold chevrons, inline pills, and fold-all/unfold-all toolbars. */
export function wireFoldableTables(container: HTMLElement | null | undefined): void {
  if (!container || boundFoldContainers.has(container)) return;
  boundFoldContainers.add(container);
  container.addEventListener('click', (ev: Event) => {
    const target = ev.target as HTMLElement | null;
    if (!target || typeof target.closest !== 'function') return;

    const toggleBtn = target.closest<HTMLButtonElement>('.rs-fold-btn') ??
      target.closest<HTMLButtonElement>('.rs-fold-pill');
    if (toggleBtn && container.contains(toggleBtn)) {
      const table = toggleBtn.closest<HTMLTableElement>('.rs-fold-table');
      if (!table) return;
      const idx = parseInt(toggleBtn.dataset.foldToggle || '-1', 10);
      if (Number.isNaN(idx) || idx < 0) return;
      ev.preventDefault();
      ev.stopPropagation();
      const collapsed = getOrCreateCollapsedSet(table);
      if (collapsed.has(idx)) collapsed.delete(idx);
      else collapsed.add(idx);
      syncFoldableTableDom(table);
      return;
    }

    const actionBtn = target.closest<HTMLButtonElement>('.rs-fold-action-btn');
    if (actionBtn && container.contains(actionBtn)) {
      const action = actionBtn.dataset.foldAction;
      if (action !== 'fold-all' && action !== 'unfold-all' && action !== 'fold-comments') return;
      const scope = actionBtn.closest<HTMLElement>('.rs-file-viewer') ??
        actionBtn.closest<HTMLElement>('.rs-diff-file') ?? container;
      const tables = Array.from(scope.querySelectorAll<HTMLTableElement>('.rs-fold-table'));
      if (!tables.length) return;
      ev.preventDefault();
      ev.stopPropagation();
      for (const table of tables) {
        applyFoldActionToTable(table, action);
      }
    }
  });
}
