/** Clickable expandable hunk context controls on Unified and Split Web UI diff tables. */
import { apiGet } from '@rs/api';
import { removeFoldableRowAndSync } from '@rs/code_fold';
import { escapeHtml, lucideSvg } from '@rs/dom';
import { DIFF_EXPAND_STEP, type DiffLayoutMode, renderHunkExpandButtonsHtml } from '@rs/diff_split';
import { renderSemanticLineHtml } from '@rs/highlight';
import { state } from '@rs/state';
import type { SemanticHighlight } from '@rs/types';

export interface GitDiffContextResponse {
  path: string;
  start_line: number;
  end_line: number;
  total_lines: number;
  lines: string[];
  highlight?: SemanticHighlight | null;
}

function renderExpandedContextRowsHtml(
  resp: GitDiffContextResponse,
  mode: DiffLayoutMode,
  side: 'new' | 'old',
  delta: number,
): string {
  const hlLines = resp.highlight?.lines ?? null;
  const rows: string[] = [];
  for (let i = 0; i < resp.lines.length; i++) {
    const lineNum = resp.start_line + i;
    const oldLn = side === 'old' ? lineNum : lineNum + delta;
    const newLn = side === 'old' ? lineNum - delta : lineNum;
    const oldText = oldLn > 0 ? String(oldLn) : '';
    const newText = newLn > 0 ? String(newLn) : '';
    const rawLine = resp.lines[i] ?? '';
    const spans = hlLines && i < hlLines.length ? hlLines[i] : null;
    const codeHtml = spans
      ? renderSemanticLineHtml(rawLine || ' ', spans, 0)
      : escapeHtml(rawLine || ' ');
    if (mode === 'split') {
      const oldAttr = oldLn > 0 ? ` data-comment-side="old" data-comment-line="${oldLn}"` : '';
      const newAttr = newLn > 0 ? ` data-comment-side="new" data-comment-line="${newLn}"` : '';
      const oldBtn = oldLn > 0
        ? `<button type="button" class="rs-diff-comment-trigger" title="Comment on old line ${oldLn}" aria-label="Comment on old line ${oldLn}">${
          lucideSvg('plus', 11)
        }</button>`
        : '';
      const newBtn = newLn > 0
        ? `<button type="button" class="rs-diff-comment-trigger" title="Comment on line ${newLn}" aria-label="Comment on line ${newLn}">${
          lucideSvg('plus', 11)
        }</button>`
        : '';
      rows.push(
        `<tr class="rs-diff-tr rs-diff-split-row rs-diff-ctx-expanded">` +
          `<td class="rs-diff-ln"${oldAttr}>${oldText}</td><td class="rs-diff-sign"${oldAttr}>${oldBtn} </td><td class="rs-diff-code">${codeHtml}</td>` +
          `<td class="rs-diff-ln"${newAttr}>${newText}</td><td class="rs-diff-sign"${newAttr}>${newBtn} </td><td class="rs-diff-code">${codeHtml}</td>` +
          `</tr>`,
      );
    } else {
      const cLine = newLn > 0 ? newLn : oldLn;
      const cSide = newLn > 0 ? 'new' : 'old';
      const cAttr = cLine > 0 ? ` data-comment-side="${cSide}" data-comment-line="${cLine}"` : '';
      const cBtn = cLine > 0
        ? `<button type="button" class="rs-diff-comment-trigger" title="Comment on line ${cLine}" aria-label="Comment on line ${cLine}">${
          lucideSvg('plus', 11)
        }</button>`
        : '';
      rows.push(
        `<tr class="rs-diff-tr rs-diff-ctx-expanded"${cAttr}>` +
          `<td class="rs-diff-ln">${oldText}</td><td class="rs-diff-ln">${newText}</td><td class="rs-diff-sign">${cBtn} </td><td class="rs-diff-code">${codeHtml}</td>` +
          `</tr>`,
      );
    }
  }
  return rows.join('');
}

function insertRowsRelative(
  anchorRow: HTMLTableRowElement,
  rowsHtml: string,
  position: 'beforebegin' | 'afterend',
): void {
  if (!rowsHtml) return;
  if (typeof anchorRow.insertAdjacentHTML === 'function') {
    anchorRow.insertAdjacentHTML(position, rowsHtml);
    return;
  }
  // Fallback for minimal mock DOMs in unit tests.
  const tbody = anchorRow.parentElement;
  if (!tbody) return;
  const temp = document.createElement('tbody');
  temp.innerHTML = rowsHtml;
  const nodes = Array.from(temp.children);
  const refNode = position === 'beforebegin' ? anchorRow : anchorRow.nextElementSibling;
  for (const node of nodes) {
    tbody.insertBefore(node, refNode);
  }
}

async function handleExpandClick(
  btn: HTMLButtonElement,
  row: HTMLTableRowElement,
  reqCwd: string,
): Promise<void> {
  if (row.dataset.expanding === '1') return;
  const path = row.dataset.expandPath || '';
  if (!path) return;
  const gitRef = row.dataset.expandRef || '';
  const repoRelative = row.dataset.expandRoot === '1';
  const mode: DiffLayoutMode = row.dataset.expandMode === 'split' ? 'split' : 'unified';
  const side: 'new' | 'old' = row.dataset.expandSide === 'old' ? 'old' : 'new';
  const delta = parseInt(row.dataset.expandDelta || '0', 10) || 0;
  const dir = btn.dataset.expandDir || 'up';

  const isFooter = row.dataset.afterLine !== undefined;
  let fetchStart = 1;
  let fetchEnd = DIFF_EXPAND_STEP;
  let gapStart = 0;
  let gapEnd = 0;

  if (isFooter) {
    const afterLine = parseInt(row.dataset.afterLine || '-1', 10);
    if (Number.isNaN(afterLine) || afterLine < 0) return;
    fetchStart = afterLine + 1;
    fetchEnd = afterLine + DIFF_EXPAND_STEP;
  } else {
    gapStart = parseInt(row.dataset.gapStart || '0', 10) || 0;
    gapEnd = parseInt(row.dataset.gapEnd || '0', 10) || 0;
    if (gapStart <= 0 || gapEnd < gapStart) return;
    if (dir === 'all') {
      fetchStart = gapStart;
      fetchEnd = Math.min(gapEnd, gapStart + 79);
    } else if (dir === 'down') {
      fetchStart = gapStart;
      fetchEnd = Math.min(gapEnd, gapStart + DIFF_EXPAND_STEP - 1);
    } else {
      fetchEnd = gapEnd;
      fetchStart = Math.max(gapStart, gapEnd - DIFF_EXPAND_STEP + 1);
    }
  }

  row.dataset.expanding = '1';
  btn.disabled = true;
  const refParam = gitRef ? `&ref=${encodeURIComponent(gitRef)}` : '';
  const rootParam = repoRelative && gitRef ? '&root_relative=1' : '';
  let resp: GitDiffContextResponse;
  try {
    resp = await apiGet<GitDiffContextResponse>(
      `/workspace/diff-context?cwd=${encodeURIComponent(reqCwd)}&path=${
        encodeURIComponent(path)
      }&start=${fetchStart}&end=${fetchEnd}${refParam}${rootParam}`,
    );
  } catch {
    delete row.dataset.expanding;
    if (row.isConnected) btn.disabled = false;
    return;
  }
  delete row.dataset.expanding;
  if (!row.isConnected || state.cwd !== reqCwd) return;

  const html = renderExpandedContextRowsHtml(resp, mode, side, delta);
  if (isFooter) {
    insertRowsRelative(row, html, 'beforebegin');
    if (resp.lines.length === 0 || resp.end_line >= resp.total_lines) {
      row.remove();
    } else {
      row.dataset.afterLine = String(resp.end_line);
      btn.disabled = false;
    }
    return;
  }

  if (dir === 'down' || dir === 'all') {
    insertRowsRelative(row, html, 'beforebegin');
    const nextStart = resp.end_line + 1;
    if (resp.lines.length === 0 || nextStart > gapEnd) {
      removeFoldableRowAndSync(row);
      return;
    }
    row.dataset.gapStart = String(nextStart);
    updateSeparatorButtons(row, nextStart, gapEnd, gapStart === 1);
  } else {
    insertRowsRelative(row, html, 'afterend');
    const nextEnd = resp.start_line - 1;
    if (resp.lines.length === 0 || nextEnd < gapStart) {
      removeFoldableRowAndSync(row);
      return;
    }
    row.dataset.gapEnd = String(nextEnd);
    updateSeparatorButtons(row, gapStart, nextEnd, gapStart === 1);
  }
}

function updateSeparatorButtons(
  row: HTMLTableRowElement,
  gapStart: number,
  gapEnd: number,
  isFirstHunk: boolean,
): void {
  const group = row.querySelector<HTMLElement>('.rs-diff-expand-group');
  if (!group) return;
  group.innerHTML = renderHunkExpandButtonsHtml(gapStart, gapEnd, isFirstHunk);
}

const boundExpandCwd = new WeakMap<HTMLElement, string>();

export function wireDiffExpandControls(container: HTMLElement, reqCwd: string): void {
  const alreadyBound = boundExpandCwd.has(container);
  boundExpandCwd.set(container, reqCwd);
  if (alreadyBound) return;
  container.addEventListener('click', (ev: Event) => {
    const target = ev.target as HTMLElement | null;
    const btn = target && typeof target.closest === 'function'
      ? (target.closest('.rs-diff-expand-btn') as HTMLButtonElement | null)
      : null;
    if (!btn || !container.contains(btn)) return;
    const row = typeof btn.closest === 'function'
      ? (btn.closest('.rs-diff-tr') as HTMLTableRowElement | null)
      : null;
    if (!row) return;
    const activeCwd = boundExpandCwd.get(container) ?? state.cwd;
    ev.preventDefault();
    ev.stopPropagation();
    void handleExpandClick(btn, row, activeCwd);
  });
}
