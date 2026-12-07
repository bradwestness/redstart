/** Desktop Unified/Split diff layout preference, shared diff row model, and Split/Unified renderers. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import { isDiffHunkHeader } from '@rs/diff_parse';
import { renderSemanticLineHtml } from '@rs/highlight';
import type { SemanticHighlight } from '@rs/types';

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

export interface DiffModelRow {
  kind: 'hunk' | 'add' | 'del' | 'context' | 'meta';
  oldLine: number | null;
  newLine: number | null;
  sign: string;
  code: string;
  origLineIdx: number | null;
  shiftUtf16: number;
  hunkOldStart?: number;
  hunkOldCount?: number;
  hunkNewStart?: number;
  hunkNewCount?: number;
  hunkLabel?: string;
}

export interface DiffTableModel {
  rows: DiffModelRow[];
  highlight: SemanticHighlight | null;
  lastOldLine: number;
  lastNewLine: number;
  hasStandardHunks: boolean;
  finalHunkIncomplete: boolean;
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

export function parseDiffTableModel(
  lines: readonly string[],
  highlight: SemanticHighlight | null,
  lineIndices: readonly number[] | null,
): DiffTableModel {
  let oldLn = 0;
  let newLn = 0;
  let hunkOldRem = 0;
  let hunkNewRem = 0;
  let lastOldLine = 0;
  let lastNewLine = 0;
  let hasStandardHunks = false;
  const rows: DiffModelRow[] = [];

  for (let idx = 0; idx < lines.length; idx++) {
    const line = lines[idx] ?? '';
    const origLineIdx = Array.isArray(lineIndices) ? (lineIndices[idx] ?? null) : null;
    if (isDiffHunkHeader(line)) {
      const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/.exec(line);
      if (m && m[1] !== undefined && m[3] !== undefined) {
        hasStandardHunks = true;
        oldLn = parseInt(m[1], 10);
        const oldCount = m[2] !== undefined ? parseInt(m[2], 10) : 1;
        newLn = parseInt(m[3], 10);
        const newCount = m[4] !== undefined ? parseInt(m[4], 10) : 1;
        hunkOldRem = oldCount;
        hunkNewRem = newCount;
        if (oldCount === 0) lastOldLine = Math.max(lastOldLine, oldLn);
        if (newCount === 0) lastNewLine = Math.max(lastNewLine, newLn);
        const ctx = (m[5] ?? '').trim();
        const label = ctx ? `Lines ${oldLn} to ${newLn} · ${ctx}` : `Lines ${oldLn} to ${newLn}`;
        rows.push({
          kind: 'hunk',
          oldLine: null,
          newLine: null,
          sign: '',
          code: label,
          origLineIdx,
          shiftUtf16: 0,
          hunkOldStart: oldLn,
          hunkOldCount: oldCount,
          hunkNewStart: newLn,
          hunkNewCount: newCount,
          hunkLabel: label,
        });
      } else {
        hunkOldRem = 0;
        hunkNewRem = 0;
        rows.push({
          kind: 'hunk',
          oldLine: null,
          newLine: null,
          sign: '',
          code: line,
          origLineIdx,
          shiftUtf16: 0,
          hunkLabel: line,
        });
      }
      continue;
    }
    if (line.startsWith('\\ No newline')) {
      rows.push({
        kind: 'meta',
        oldLine: null,
        newLine: null,
        sign: '',
        code: line,
        origLineIdx,
        shiftUtf16: 0,
      });
      continue;
    }
    if (line.startsWith('+')) {
      if (hunkNewRem > 0) hunkNewRem--;
      const curNew = newLn++;
      lastNewLine = curNew;
      rows.push({
        kind: 'add',
        oldLine: null,
        newLine: curNew,
        sign: '+',
        code: line.slice(1),
        origLineIdx,
        shiftUtf16: 1,
      });
    } else if (line.startsWith('-')) {
      if (hunkOldRem > 0) hunkOldRem--;
      const curOld = oldLn++;
      lastOldLine = curOld;
      rows.push({
        kind: 'del',
        oldLine: curOld,
        newLine: null,
        sign: '-',
        code: line.slice(1),
        origLineIdx,
        shiftUtf16: 1,
      });
    } else {
      if (hunkOldRem > 0) hunkOldRem--;
      if (hunkNewRem > 0) hunkNewRem--;
      const hasSp = line.startsWith(' ');
      const curOld = oldLn++;
      const curNew = newLn++;
      lastOldLine = curOld;
      lastNewLine = curNew;
      rows.push({
        kind: 'context',
        oldLine: curOld,
        newLine: curNew,
        sign: ' ',
        code: hasSp ? line.slice(1) : line,
        origLineIdx,
        shiftUtf16: hasSp ? 1 : 0,
      });
    }
  }
  const finalHunkIncomplete = hasStandardHunks && (hunkOldRem > 0 || hunkNewRem > 0);
  return { rows, highlight, lastOldLine, lastNewLine, hasStandardHunks, finalHunkIncomplete };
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
  const inner = `<span class="rs-diff-hunk-bar">${
    btnsHtml ? `<span class="rs-diff-expand-group">${btnsHtml}</span>` : ''
  }<span class="rs-diff-hunk-label">${label}</span></span>`;
  if (mode === 'split') {
    return `<tr class="rs-diff-tr hunk"${dataAttrs}><td class="rs-diff-ln">…</td><td class="rs-diff-hunk-cell" colspan="5">${inner}</td></tr>`;
  }
  return `<tr class="rs-diff-tr hunk"${dataAttrs}><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${inner}</td></tr>`;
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

export function renderUnifiedDiffTableFromModel(
  model: DiffTableModel,
  expandMeta: DiffExpandMeta | null = null,
): string {
  const out: string[] = [];
  let prevOldEnd = 0;
  let prevNewEnd = 0;
  let seenHunk = false;

  for (const row of model.rows) {
    if (row.kind === 'hunk') {
      out.push(renderHunkRowHtml(row, 'unified', expandMeta, prevOldEnd, prevNewEnd, !seenHunk));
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
    if (row.kind === 'meta') {
      out.push(
        `<tr class="rs-diff-tr"><td class="rs-diff-ln"></td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${
          escapeHtml(row.code)
        }</td></tr>`,
      );
    } else if (row.kind === 'add') {
      out.push(
        `<tr class="rs-diff-tr add"><td class="rs-diff-ln"></td><td class="rs-diff-ln">${
          row.newLine ?? ''
        }</td><td class="rs-diff-sign">+</td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }</td></tr>`,
      );
    } else if (row.kind === 'del') {
      out.push(
        `<tr class="rs-diff-tr del"><td class="rs-diff-ln">${
          row.oldLine ?? ''
        }</td><td class="rs-diff-ln"></td><td class="rs-diff-sign">-</td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }</td></tr>`,
      );
    } else {
      out.push(
        `<tr class="rs-diff-tr"><td class="rs-diff-ln">${
          row.oldLine ?? ''
        }</td><td class="rs-diff-ln">${
          row.newLine ?? ''
        }</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${
          renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16)
        }</td></tr>`,
      );
    }
  }
  const footer = renderBottomExpandRowHtml(model, 'unified', expandMeta);
  if (footer) out.push(footer);
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table"><tbody>${
    out.join('')
  }</tbody></table></div>`;
}

function renderSplitSideCells(
  row: DiffModelRow | null,
  side: 'old' | 'new',
  highlight: SemanticHighlight | null,
): string {
  if (!row) {
    return `<td class="rs-diff-ln rs-diff-empty"></td><td class="rs-diff-sign rs-diff-empty"></td><td class="rs-diff-code rs-diff-empty"></td>`;
  }
  const cls = row.kind === 'add' ? ' add' : row.kind === 'del' ? ' del' : '';
  const ln = side === 'old' ? (row.oldLine ?? '') : (row.newLine ?? '');
  const code = renderCodeCellHtml(row.code, highlight, row.origLineIdx, row.shiftUtf16);
  return `<td class="rs-diff-ln${cls}">${ln}</td><td class="rs-diff-sign${cls}">${row.sign}</td><td class="rs-diff-code${cls}">${code}</td>`;
}

export function renderSplitDiffTableFromModel(
  model: DiffTableModel,
  expandMeta: DiffExpandMeta | null = null,
): string {
  const out: string[] = [];
  let prevOldEnd = 0;
  let prevNewEnd = 0;
  let seenHunk = false;
  let i = 0;
  const rows = model.rows;

  while (i < rows.length) {
    const row = rows[i]!;
    if (row.kind === 'hunk') {
      out.push(renderHunkRowHtml(row, 'split', expandMeta, prevOldEnd, prevNewEnd, !seenHunk));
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
        const leftHtml = renderSplitSideCells(dels[k] ?? null, 'old', model.highlight);
        const rightHtml = renderSplitSideCells(adds[k] ?? null, 'new', model.highlight);
        out.push(`<tr class="rs-diff-tr rs-diff-split-row">${leftHtml}${rightHtml}</tr>`);
      }
      continue;
    }
    if (row.oldLine != null) prevOldEnd = row.oldLine;
    if (row.newLine != null) prevNewEnd = row.newLine;
    if (row.kind === 'meta') {
      const escaped = escapeHtml(row.code);
      out.push(
        `<tr class="rs-diff-tr"><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escaped}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escaped}</td></tr>`,
      );
    } else {
      const code = renderCodeCellHtml(row.code, model.highlight, row.origLineIdx, row.shiftUtf16);
      out.push(
        `<tr class="rs-diff-tr rs-diff-split-row">` +
          `<td class="rs-diff-ln">${
            row.oldLine ?? ''
          }</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${code}</td>` +
          `<td class="rs-diff-ln">${
            row.newLine ?? ''
          }</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${code}</td>` +
          `</tr>`,
      );
    }
    i++;
  }
  const footer = renderBottomExpandRowHtml(model, 'split', expandMeta);
  if (footer) out.push(footer);
  const colgroup = `<colgroup>` +
    `<col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code">` +
    `<col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code">` +
    `</colgroup>`;
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table rs-diff-split">${colgroup}<tbody>${
    out.join('')
  }</tbody></table></div>`;
}
