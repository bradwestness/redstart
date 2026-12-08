/** Desktop Unified/Split diff layout preference, shared diff row model, and Split/Unified renderers. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import {
  type FoldRange,
  foldRowAttrs,
  foldRowWidgets,
  mapDiffFoldsToSplitRows,
  mapDiffFoldsToUnifiedRows,
  type SplitFoldMappedRow,
} from '@rs/code_fold';
import { type DiffModelRow, type DiffTableModel, parseDiffTableModel } from '@rs/diff_parse';
import { renderSemanticLineHtml } from '@rs/highlight';
import type { SemanticHighlight } from '@rs/types';

export { type DiffModelRow, type DiffTableModel, parseDiffTableModel };

export type DiffLayoutMode = 'unified' | 'split';

export interface DiffExpandMeta {
  path: string;
  gitRef?: string | null;
  /** Set true when `path` is repo-root-relative (e.g. `git show` commit detail diffs). */
  repoRelative?: boolean;
  /** Which coordinate side (`new` for live/updated files, `old` for deleted files) to expand against. */
  side?: 'new' | 'old';
  /** Set true for binary, added, or deleted files where there is no hidden file context to expand. */
  disabled?: boolean;
  /** Set true when server diff truncation means the bottom of this file may omit later hunks. */
  disableBottomExpand?: boolean;
}

const LAYOUT_STORAGE_KEY = 'rs-diff-layout';
export const DIFF_EXPAND_STEP = 20;

export function getPreferredDiffLayout(): DiffLayoutMode {
  try {
    if (typeof globalThis.innerWidth === 'number' && globalThis.innerWidth <= 760) {
      return 'unified';
    }
    const raw = globalThis.localStorage?.getItem(LAYOUT_STORAGE_KEY);
    return raw === 'split' ? 'split' : 'unified';
  } catch {
    return 'unified';
  }
}

export function setPreferredDiffLayout(mode: DiffLayoutMode): void {
  try {
    globalThis.localStorage?.setItem(LAYOUT_STORAGE_KEY, mode);
  } catch {
    // Ignore storage quota / privacy mode errors.
  }
}

export function renderDiffLayoutToggleHtml(activeMode?: DiffLayoutMode): string {
  const mode = activeMode ?? getPreferredDiffLayout();
  return `<span class="rs-diff-layout-toggle" role="group" aria-label="Diff layout">` +
    `<button type="button" class="rs-layout-btn${
      mode === 'unified' ? ' active' : ''
    }" data-diff-layout="unified" title="Unified diff view" aria-pressed="${
      mode === 'unified' ? 'true' : 'false'
    }">${lucideSvg('rows2', 13)}<span>Unified</span></button>` +
    `<button type="button" class="rs-layout-btn${
      mode === 'split' ? ' active' : ''
    }" data-diff-layout="split" title="Side-by-side split diff view" aria-pressed="${
      mode === 'split' ? 'true' : 'false'
    }">${lucideSvg('columns2', 13)}<span>Split</span></button>` +
    `</span>`;
}

export function renderCodeCellHtml(
  text: string,
  highlight: SemanticHighlight | null | undefined,
  origLineIdx: number | null | undefined,
  shiftUtf16 = 0,
): string {
  const validIdx = origLineIdx != null && origLineIdx >= 0;
  const spans = highlight && Array.isArray(highlight.lines) && validIdx
    ? highlight.lines[origLineIdx]
    : null;
  const intra = highlight && Array.isArray(highlight.intraline) && validIdx
    ? highlight.intraline[origLineIdx]
    : null;
  if (spans || (intra && intra.length)) {
    return renderSemanticLineHtml(text || ' ', spans, shiftUtf16, intra);
  }
  return escapeHtml(text || ' ');
}

function buildHunkSeparatorAttrs(
  meta: DiffExpandMeta,
  mode: DiffLayoutMode,
  gapStart: number,
  gapEnd: number,
  delta: number,
): string {
  const side = meta.side === 'old' ? 'old' : 'new';
  const refAttr = meta.gitRef ? ` data-expand-ref="${escapeHtml(meta.gitRef)}"` : '';
  const rootAttr = meta.repoRelative ? ' data-expand-root="1"' : '';
  return `data-expand-path="${
    escapeHtml(meta.path)
  }"${refAttr}${rootAttr} data-expand-mode="${mode}" data-expand-side="${side}" data-expand-delta="${delta}" data-gap-start="${gapStart}" data-gap-end="${gapEnd}"`;
}

export function renderHunkExpandButtonsHtml(
  gapStart: number,
  gapEnd: number,
  isFirstHunk: boolean,
): string {
  const count = gapEnd - gapStart + 1;
  if (count <= 0) return '';
  if (count <= DIFF_EXPAND_STEP) {
    return `<button type="button" class="rs-diff-expand-btn" data-expand-dir="all" title="Expand ${count} hidden line${
      count === 1 ? '' : 's'
    }">${lucideSvg('chevronsUpDown', 12)}<span>Expand ${count}</span></button>`;
  }
  if (isFirstHunk) {
    return `<button type="button" class="rs-diff-expand-btn" data-expand-dir="up" title="Expand ${DIFF_EXPAND_STEP} lines above">${
      lucideSvg('chevronsUp', 12)
    }<span>+${DIFF_EXPAND_STEP} up</span></button>`;
  }
  return `<button type="button" class="rs-diff-expand-btn" data-expand-dir="down" title="Expand ${DIFF_EXPAND_STEP} lines below previous hunk">${
    lucideSvg('chevronsDown', 12)
  }<span>+${DIFF_EXPAND_STEP}</span></button>` +
    `<button type="button" class="rs-diff-expand-btn" data-expand-dir="up" title="Expand ${DIFF_EXPAND_STEP} lines above next hunk">${
      lucideSvg('chevronsUp', 12)
    }<span>+${DIFF_EXPAND_STEP}</span></button>`;
}

function renderHunkRowHtml(
  row: DiffModelRow,
  mode: DiffLayoutMode,
  expandMeta: DiffExpandMeta | null,
  prevOldEnd: number,
  prevNewEnd: number,
  isFirstHunk: boolean,
  rowIdx: number,
  fold: FoldRange | undefined,
): string {
  const label = escapeHtml(row.hunkLabel || row.code);
  const canExpand = Boolean(
    expandMeta && !expandMeta.disabled && expandMeta.path && row.hunkOldStart != null &&
      row.hunkNewStart != null,
  );
  let btnsHtml = '';
  let dataAttrs = '';
  if (canExpand && expandMeta && row.hunkOldStart != null && row.hunkNewStart != null) {
    const side = expandMeta.side === 'old' ? 'old' : 'new';
    const effOldStart = row.hunkOldCount === 0 ? row.hunkOldStart + 1 : row.hunkOldStart;
    const effNewStart = row.hunkNewCount === 0 ? row.hunkNewStart + 1 : row.hunkNewStart;
    const targetStart = side === 'old' ? effOldStart : effNewStart;
    const prevEnd = side === 'old' ? prevOldEnd : prevNewEnd;
    const gapStart = isFirstHunk ? 1 : prevEnd + 1;
    const gapEnd = targetStart - 1;
    const delta = effOldStart - effNewStart;
    if (gapEnd >= gapStart && gapStart >= 1) {
      dataAttrs = ' ' + buildHunkSeparatorAttrs(expandMeta, mode, gapStart, gapEnd, delta);
      btnsHtml = renderHunkExpandButtonsHtml(gapStart, gapEnd, isFirstHunk);
    }
  }
  const { btn: foldBtn, pill: foldPill } = foldRowWidgets(rowIdx, fold);
  const fAttrs = foldRowAttrs(rowIdx, fold);
  const lnCell = foldBtn || '…';
  const hunkLine = row.hunkNewStart ?? row.hunkOldStart ?? 0;
  const hunkCommentAttr = hunkLine > 0
    ? ` data-comment-side="hunk" data-comment-line="${hunkLine}"`
    : '';
  const hunkCommentBtn = hunkLine > 0
    ? `<button type="button" class="rs-diff-comment-trigger rs-hunk-comment-btn" title="Comment on this hunk" aria-label="Comment on this hunk">${
      lucideSvg('plus', 11)
    }</button>`
    : '';
  const inner = `<span class="rs-diff-hunk-bar">${
    btnsHtml ? `<span class="rs-diff-expand-group">${btnsHtml}</span>` : ''
  }<span class="rs-diff-hunk-label">${label}</span>${hunkCommentBtn}${foldPill}</span>`;
  if (mode === 'split') {
    return `<tr class="rs-diff-tr hunk"${dataAttrs}${fAttrs}${hunkCommentAttr}><td class="rs-diff-ln">${lnCell}</td><td class="rs-diff-hunk-cell" colspan="5">${inner}</td></tr>`;
  }
  return `<tr class="rs-diff-tr hunk"${dataAttrs}${fAttrs}${hunkCommentAttr}><td class="rs-diff-ln">${lnCell}</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${inner}</td></tr>`;
}

function renderBottomExpandRowHtml(
  model: DiffTableModel,
  mode: DiffLayoutMode,
  expandMeta: DiffExpandMeta | null,
): string {
  if (
    !expandMeta || expandMeta.disabled || expandMeta.disableBottomExpand || !expandMeta.path ||
    !model.hasStandardHunks || model.finalHunkIncomplete
  ) {
    return '';
  }
  const side = expandMeta.side === 'old' ? 'old' : 'new';
  const afterLine = side === 'old' ? model.lastOldLine : model.lastNewLine;
  if (afterLine < 0) return '';
  const delta = model.lastOldLine - model.lastNewLine;
  const refAttr = expandMeta.gitRef ? ` data-expand-ref="${escapeHtml(expandMeta.gitRef)}"` : '';
  const rootAttr = expandMeta.repoRelative ? ' data-expand-root="1"' : '';
  const attrs = `data-expand-path="${
    escapeHtml(expandMeta.path)
  }"${refAttr}${rootAttr} data-expand-mode="${mode}" data-expand-side="${side}" data-expand-delta="${delta}" data-after-line="${afterLine}"`;
  const inner = `<span class="rs-diff-hunk-bar"><span class="rs-diff-expand-group">` +
    `<button type="button" class="rs-diff-expand-btn" data-expand-dir="down" title="Expand ${DIFF_EXPAND_STEP} lines below">${
      lucideSvg('chevronsDown', 12)
    }<span>Expand ${DIFF_EXPAND_STEP} lines below</span></button></span></span>`;
  if (mode === 'split') {
    return `<tr class="rs-diff-tr hunk rs-diff-footer-expand" ${attrs}><td class="rs-diff-ln">…</td><td class="rs-diff-hunk-cell" colspan="5">${inner}</td></tr>`;
  }
  return `<tr class="rs-diff-tr hunk rs-diff-footer-expand" ${attrs}><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${inner}</td></tr>`;
}

function commentTriggerBtn(line: number | null | undefined, isOld = false): string {
  if (line == null) return '';
  const lbl = `Comment on ${isOld ? 'old ' : ''}line ${line}`;
  return `<button type="button" class="rs-diff-comment-trigger" title="${lbl}" aria-label="${lbl}">${
    lucideSvg('plus', 11)
  }</button>`;
}

export function renderUnifiedDiffTableFromModel(
  model: DiffTableModel,
  expandMeta: DiffExpandMeta | null = null,
): string {
  const folds = mapDiffFoldsToUnifiedRows(model.rows, model.highlight?.folds);
  const foldByStart = new Map(folds.map((f) => [f.start, f]));
  const out: string[] = [];
  let prevOldEnd = 0;
  let prevNewEnd = 0;
  let seenHunk = false;

  for (let rowIdx = 0; rowIdx < model.rows.length; rowIdx++) {
    const row = model.rows[rowIdx]!;
    const fold = foldByStart.get(rowIdx);
    if (row.kind === 'hunk') {
      out.push(
        renderHunkRowHtml(
          row,
          'unified',
          expandMeta,
          prevOldEnd,
          prevNewEnd,
          !seenHunk,
          rowIdx,
          fold,
        ),
      );
      if (row.hunkOldStart != null && row.hunkOldCount === 0) {
        prevOldEnd = Math.max(prevOldEnd, row.hunkOldStart);
      }
      if (row.hunkNewStart != null && row.hunkNewCount === 0) {
        prevNewEnd = Math.max(prevNewEnd, row.hunkNewStart);
      }
      seenHunk = true;
      continue;
    }
    if (row.oldLine != null) prevOldEnd = row.oldLine;
    if (row.newLine != null) prevNewEnd = row.newLine;
    const fAttrs = foldRowAttrs(rowIdx, fold);
    const { btn: foldBtn, pill: foldPill } = foldRowWidgets(rowIdx, fold);
    if (row.kind === 'meta') {
      out.push(
        `<tr class="rs-diff-tr"${fAttrs}><td class="rs-diff-ln">${foldBtn}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${
          escapeHtml(row.code)
        }${foldPill}</td></tr>`,
      );
    } else if (row.kind === 'add') {
      const cAttr = row.newLine != null
        ? ` data-comment-side="new" data-comment-line="${row.newLine}"`
        : '';
      out.push(
        `<tr class="rs-diff-tr add"${fAttrs}${cAttr}><td class="rs-diff-ln">${foldBtn}</td><td class="rs-diff-ln">${
          row.newLine ?? ''
        }</td><td class="rs-diff-sign">${
          commentTriggerBtn(row.newLine)
        }+</td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }${foldPill}</td></tr>`,
      );
    } else if (row.kind === 'del') {
      const cAttr = row.oldLine != null
        ? ` data-comment-side="old" data-comment-line="${row.oldLine}"`
        : '';
      out.push(
        `<tr class="rs-diff-tr del"${fAttrs}${cAttr}><td class="rs-diff-ln">${foldBtn}${
          row.oldLine ?? ''
        }</td><td class="rs-diff-ln"></td><td class="rs-diff-sign">${
          commentTriggerBtn(row.oldLine, true)
        }-</td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }${foldPill}</td></tr>`,
      );
    } else {
      const cLine = row.newLine ?? row.oldLine;
      const cSide = row.newLine != null ? 'new' : 'old';
      const cAttr = cLine != null
        ? ` data-comment-side="${cSide}" data-comment-line="${cLine}"`
        : '';
      out.push(
        `<tr class="rs-diff-tr"${fAttrs}${cAttr}><td class="rs-diff-ln">${foldBtn}${
          row.oldLine ?? ''
        }</td><td class="rs-diff-ln">${row.newLine ?? ''}</td><td class="rs-diff-sign">${
          commentTriggerBtn(cLine, cSide === 'old')
        } </td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }${foldPill}</td></tr>`,
      );
    }
  }
  const footer = renderBottomExpandRowHtml(model, 'unified', expandMeta);
  if (footer) out.push(footer);
  const foldCls = folds.length > 0 ? ' rs-fold-table rs-has-folds' : ' rs-fold-table';
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table${foldCls}"><tbody>${
    out.join('')
  }</tbody></table></div>`;
}

function renderSplitSideCells(
  row: DiffModelRow | null,
  side: 'old' | 'new',
  highlight: SemanticHighlight | null,
  foldBtn = '',
  foldPill = '',
): string {
  if (!row) {
    return `<td class="rs-diff-ln rs-diff-empty">${foldBtn}</td><td class="rs-diff-sign rs-diff-empty"></td><td class="rs-diff-code rs-diff-empty">${foldPill}</td>`;
  }
  const cls = row.kind === 'add' ? ' add' : row.kind === 'del' ? ' del' : '';
  const lnVal = side === 'old' ? row.oldLine : row.newLine;
  const ln = lnVal ?? '';
  const cAttr = lnVal != null ? ` data-comment-side="${side}" data-comment-line="${lnVal}"` : '';
  const code = renderCodeCellHtml(row.code, highlight, row.origLineIdx, row.shiftUtf16);
  return `<td class="rs-diff-ln${cls}"${cAttr}>${foldBtn}${ln}</td><td class="rs-diff-sign${cls}"${cAttr}>${
    commentTriggerBtn(lnVal, side === 'old')
  }${row.sign}</td><td class="rs-diff-code${cls}">${code}${foldPill}</td>`;
}

export function renderSplitDiffTableFromModel(
  model: DiffTableModel,
  expandMeta: DiffExpandMeta | null = null,
): string {
  type SplitRowBuilder = SplitFoldMappedRow & {
    render: (rowIdx: number, fold: FoldRange | undefined) => string;
  };
  const entries: SplitRowBuilder[] = [];
  let prevOldEnd = 0;
  let prevNewEnd = 0;
  let seenHunk = false;
  let i = 0;
  const rows = model.rows;

  while (i < rows.length) {
    const row = rows[i]!;
    if (row.kind === 'hunk') {
      const pOld = prevOldEnd;
      const pNew = prevNewEnd;
      const first = !seenHunk;
      entries.push({
        origIndices: row.origLineIdx != null ? [row.origLineIdx] : [],
        isHunk: true,
        render: (rIdx, fold) =>
          renderHunkRowHtml(row, 'split', expandMeta, pOld, pNew, first, rIdx, fold),
      });
      if (row.hunkOldStart != null && row.hunkOldCount === 0) {
        prevOldEnd = Math.max(prevOldEnd, row.hunkOldStart);
      }
      if (row.hunkNewStart != null && row.hunkNewCount === 0) {
        prevNewEnd = Math.max(prevNewEnd, row.hunkNewStart);
      }
      seenHunk = true;
      i++;
      continue;
    }
    if (row.kind === 'del' || row.kind === 'add') {
      const dels: DiffModelRow[] = [];
      const adds: DiffModelRow[] = [];
      while (i < rows.length && rows[i]!.kind === 'del') {
        const d = rows[i]!;
        if (d.oldLine != null) prevOldEnd = d.oldLine;
        dels.push(d);
        i++;
      }
      while (i < rows.length && rows[i]!.kind === 'add') {
        const a = rows[i]!;
        if (a.newLine != null) prevNewEnd = a.newLine;
        adds.push(a);
        i++;
      }
      const maxLen = Math.max(dels.length, adds.length);
      for (let k = 0; k < maxLen; k++) {
        const dRow = dels[k] ?? null;
        const aRow = adds[k] ?? null;
        const origIndices: number[] = [];
        if (dRow?.origLineIdx != null) origIndices.push(dRow.origLineIdx);
        if (aRow?.origLineIdx != null) origIndices.push(aRow.origLineIdx);
        entries.push({
          origIndices,
          isHunk: false,
          render: (rIdx, fold) => {
            const { btn, pill } = foldRowWidgets(rIdx, fold);
            const pillOnRight = dRow == null;
            const leftHtml = renderSplitSideCells(
              dRow,
              'old',
              model.highlight,
              btn,
              pillOnRight ? '' : pill,
            );
            const rightHtml = renderSplitSideCells(
              aRow,
              'new',
              model.highlight,
              '',
              pillOnRight ? pill : '',
            );
            return `<tr class="rs-diff-tr rs-diff-split-row"${
              foldRowAttrs(rIdx, fold)
            }>${leftHtml}${rightHtml}</tr>`;
          },
        });
      }
      continue;
    }
    if (row.oldLine != null) prevOldEnd = row.oldLine;
    if (row.newLine != null) prevNewEnd = row.newLine;
    const origIndices = row.origLineIdx != null ? [row.origLineIdx] : [];
    if (row.kind === 'meta') {
      const escaped = escapeHtml(row.code);
      entries.push({
        origIndices,
        isHunk: false,
        render: (rIdx, fold) =>
          `<tr class="rs-diff-tr"${
            foldRowAttrs(rIdx, fold)
          }><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escaped}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escaped}</td></tr>`,
      });
    } else {
      const code = renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16);
      entries.push({
        origIndices,
        isHunk: false,
        render: (rIdx, fold) => {
          const { btn, pill } = foldRowWidgets(rIdx, fold);
          const oldAttr = row.oldLine != null
            ? ` data-comment-side="old" data-comment-line="${row.oldLine}"`
            : '';
          const newAttr = row.newLine != null
            ? ` data-comment-side="new" data-comment-line="${row.newLine}"`
            : '';
          return `<tr class="rs-diff-tr rs-diff-split-row"${foldRowAttrs(rIdx, fold)}>` +
            `<td class="rs-diff-ln"${oldAttr}>${btn}${row.oldLine ?? ''}</td>` +
            `<td class="rs-diff-sign"${oldAttr}>${commentTriggerBtn(row.oldLine, true)} </td>` +
            `<td class="rs-diff-code">${code}${pill}</td>` +
            `<td class="rs-diff-ln"${newAttr}>${row.newLine ?? ''}</td>` +
            `<td class="rs-diff-sign"${newAttr}>${commentTriggerBtn(row.newLine)} </td>` +
            `<td class="rs-diff-code">${code}</td></tr>`;
        },
      });
    }
    i++;
  }
  const folds = mapDiffFoldsToSplitRows(entries, model.highlight?.folds);
  const foldByStart = new Map(folds.map((f) => [f.start, f]));
  const out = entries.map((entry, idx) => entry.render(idx, foldByStart.get(idx)));
  const footer = renderBottomExpandRowHtml(model, 'split', expandMeta);
  if (footer) out.push(footer);
  const colgroup = `<colgroup>` +
    `<col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code">` +
    `<col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code">` +
    `</colgroup>`;
  const foldCls = folds.length > 0 ? ' rs-fold-table rs-has-folds' : ' rs-fold-table';
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table rs-diff-split${foldCls}">${colgroup}<tbody>${
    out.join('')
  }</tbody></table></div>`;
}
