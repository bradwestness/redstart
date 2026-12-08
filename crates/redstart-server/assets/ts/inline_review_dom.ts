/** Interactive DOM wiring for tap-to-comment inline diff review inside Web UI diff tables. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import {
  clearReviewComments,
  formatCommentAnchorLabel,
  getReviewComments,
  type InlineDiffAnchor,
  type InlineDiffComment,
  type InlineDiffSide,
  normalizeDiffPath,
  removeReviewComment,
  sendQueuedInlineReview,
  upsertReviewComment,
} from '@rs/inline_review';
import { state } from '@rs/state';

const boundContainers = new WeakMap<HTMLElement, { cwd: string; closeViewer?: () => void }>();

function getTableColspan(table: HTMLTableElement): number {
  return table.classList.contains('rs-diff-split') ? 6 : 4;
}

function resolveFilePathForRow(row: HTMLElement, fallbackPath?: string | null): string {
  const fileEl = row.closest<HTMLElement>('.rs-diff-file[data-diff-file]');
  const fromEl = fileEl?.dataset.diffFile || '';
  return normalizeDiffPath(fromEl || fallbackPath || '');
}

function extractAnchorFromClick(
  target: Element,
  row: HTMLTableRowElement,
  fallbackPath?: string | null,
): InlineDiffAnchor | null {
  const path = resolveFilePathForRow(row, fallbackPath);
  if (!path) return null;
  const table = row.closest<HTMLTableElement>('table.rs-diff-table');
  const isSplit = Boolean(table?.classList.contains('rs-diff-split'));

  if (row.classList.contains('hunk') && !row.classList.contains('rs-diff-footer-expand')) {
    const lineStart = parseInt(row.dataset.commentLine || '0', 10) || 0;
    const hunkLabel = row.querySelector('.rs-diff-hunk-label')?.textContent?.trim() ||
      row.textContent?.trim() || '';
    return { path, side: 'hunk', lineStart, hunkHeader: hunkLabel, codeSnippet: hunkLabel };
  }

  if (isSplit) {
    const cell = target.closest<HTMLTableCellElement>(
      'td.rs-diff-ln[data-comment-side], td.rs-diff-sign[data-comment-side]',
    );
    if (!cell) return null;
    const side: InlineDiffSide = cell.dataset.commentSide === 'old' ? 'old' : 'new';
    const lineStart = parseInt(cell.dataset.commentLine || '0', 10) || 0;
    if (lineStart <= 0) return null;
    const codeCell = cell.classList.contains('rs-diff-sign')
      ? cell.nextElementSibling
      : cell.nextElementSibling?.nextElementSibling;
    return { path, side, lineStart, codeSnippet: codeCell?.textContent?.trim() || '' };
  }

  const side: InlineDiffSide = row.dataset.commentSide === 'old' ? 'old' : 'new';
  const lineStart = parseInt(row.dataset.commentLine || '0', 10) || 0;
  if (lineStart <= 0) return null;
  const codeCell = row.querySelector<HTMLElement>('td.rs-diff-code');
  return { path, side, lineStart, codeSnippet: codeCell?.textContent?.trim() || '' };
}

export function buildCommentThreadRowHtml(comment: InlineDiffComment, colspan: number): string {
  const loc = formatCommentAnchorLabel(comment);
  const idAttr = escapeHtml(comment.id);
  return `<tr class="rs-review-comment-row" data-comment-id="${idAttr}">` +
    `<td colspan="${colspan}"><div class="rs-review-comment-card">` +
    `<div class="rs-review-comment-hdr">` +
    `<span class="rs-review-comment-loc rs-mono">${lucideSvg('messageSquare', 12)}<span>${
      escapeHtml(loc)
    }</span></span>` +
    `<span class="rs-review-comment-actions">` +
    `<button type="button" class="rs-mini-icon-btn rs-review-edit-btn" data-comment-id="${idAttr}" title="Edit comment" aria-label="Edit comment">${
      lucideSvg('pencil', 12)
    }</button>` +
    `<button type="button" class="rs-mini-icon-btn rs-review-del-btn" data-comment-id="${idAttr}" title="Remove comment" aria-label="Remove comment">${
      lucideSvg('trash2', 12)
    }</button>` +
    `</span></div>` +
    `<div class="rs-review-comment-body">${escapeHtml(comment.comment)}</div>` +
    `</div></td></tr>`;
}

function findMatchingDiffRow(
  table: HTMLTableElement,
  comment: InlineDiffComment,
): HTMLTableRowElement | null {
  const isSplit = table.classList.contains('rs-diff-split');
  const rows = Array.from(table.querySelectorAll<HTMLTableRowElement>('tbody > tr.rs-diff-tr'));
  for (const row of rows) {
    if (comment.side === 'hunk') {
      if (
        row.classList.contains('hunk') &&
        !row.classList.contains('rs-diff-footer-expand') &&
        (parseInt(row.dataset.commentLine || '0', 10) || 0) === comment.lineStart
      ) {
        return row;
      }
      continue;
    }
    if (isSplit) {
      const cells = Array.from(
        row.querySelectorAll<HTMLTableCellElement>('td.rs-diff-ln[data-comment-side]'),
      );
      for (const cell of cells) {
        if (
          cell.dataset.commentSide === comment.side &&
          (parseInt(cell.dataset.commentLine || '0', 10) || 0) === comment.lineStart
        ) {
          return row;
        }
      }
    } else if (
      row.dataset.commentSide === comment.side &&
      (parseInt(row.dataset.commentLine || '0', 10) || 0) === comment.lineStart
    ) {
      return row;
    }
  }
  return null;
}

function insertHtmlAfterRow(anchorRow: HTMLTableRowElement, html: string): void {
  if (typeof anchorRow.insertAdjacentHTML === 'function') {
    anchorRow.insertAdjacentHTML('afterend', html);
    return;
  }
  const tbody = anchorRow.parentElement;
  if (!tbody) return;
  const tmp = document.createElement('tbody');
  tmp.innerHTML = html;
  const ref = anchorRow.nextElementSibling;
  for (const node of Array.from(tmp.children)) {
    tbody.insertBefore(node, ref);
  }
}

function renderViewerReviewBar(
  container: HTMLElement,
  reqCwd: string,
  closeViewer?: () => void,
): void {
  const comments = getReviewComments(reqCwd);
  let bar = container.querySelector<HTMLElement>(':scope > .rs-review-queue-bar');
  if (!comments.length) {
    bar?.remove();
    return;
  }
  if (!bar) {
    bar = document.createElement('div');
    bar.className = 'rs-review-queue-bar';
    container.insertBefore(bar, container.firstChild);
  }
  const fileCount = new Set(comments.map((c) => c.path)).size;
  const cLabel = `${comments.length} review comment${comments.length === 1 ? '' : 's'}`;
  const fLabel = `${fileCount} file${fileCount === 1 ? '' : 's'}`;
  bar.innerHTML = `<span class="rs-review-queue-info">${lucideSvg('messageSquare', 14)}` +
    `<strong>${escapeHtml(cLabel)}</strong><span class="rs-muted">across ${
      escapeHtml(fLabel)
    }</span></span>` +
    `<span class="rs-review-queue-actions">` +
    `<button type="button" class="outline secondary rs-mini-btn rs-review-clear-all">Clear</button>` +
    `<button type="button" class="rs-mini-btn rs-review-send-all">${
      lucideSvg('send', 12)
    }<span>Send review</span></button></span>`;

  const clearBtn = bar.querySelector<HTMLButtonElement>('.rs-review-clear-all');
  if (clearBtn) {
    clearBtn.onclick = () => {
      clearReviewComments(reqCwd);
      syncInlineReviewDom(
        container,
        reqCwd,
        container.dataset.reviewFallbackPath || null,
        closeViewer,
      );
    };
  }
  const sendBtn = bar.querySelector<HTMLButtonElement>('.rs-review-send-all');
  if (sendBtn) sendBtn.onclick = () => void sendQueuedInlineReview(closeViewer, reqCwd);
}

export function syncInlineReviewDom(
  container: HTMLElement,
  reqCwd: string,
  fallbackPath?: string | null,
  closeViewer?: () => void,
): void {
  renderViewerReviewBar(container, reqCwd, closeViewer);
  container.querySelectorAll('.rs-review-comment-row').forEach((el) => el.remove());

  const comments = getReviewComments(reqCwd);
  const tables = Array.from(container.querySelectorAll<HTMLTableElement>('table.rs-diff-table'));
  for (const table of tables) {
    const fileEl = table.closest<HTMLElement>('.rs-diff-file[data-diff-file]');
    const tablePath = normalizeDiffPath(fileEl?.dataset.diffFile || fallbackPath || '', reqCwd);
    if (!tablePath) continue;
    const fileComments = comments.filter((c) => c.path === tablePath);
    if (!fileComments.length) continue;
    const colspan = getTableColspan(table);
    const tbody = table.querySelector('tbody');
    if (!tbody) continue;
    for (const c of fileComments) {
      const targetRow = findMatchingDiffRow(table, c);
      const html = buildCommentThreadRowHtml(c, colspan);
      if (targetRow) {
        let insertAfter: HTMLTableRowElement = targetRow;
        while (insertAfter.nextElementSibling?.classList.contains('rs-review-comment-row')) {
          insertAfter = insertAfter.nextElementSibling as HTMLTableRowElement;
        }
        insertHtmlAfterRow(insertAfter, html);
      } else if (typeof tbody.insertAdjacentHTML === 'function') {
        tbody.insertAdjacentHTML('beforeend', html);
      } else {
        const tmp = document.createElement('tbody');
        tmp.innerHTML = html;
        for (const n of Array.from(tmp.children)) tbody.appendChild(n);
      }
    }
  }
}

function openInlineCommentEditor(
  container: HTMLElement,
  anchorRow: HTMLTableRowElement,
  anchor: InlineDiffAnchor,
  reqCwd: string,
  existing: InlineDiffComment | null,
  fallbackPath?: string | null,
  closeViewer?: () => void,
): void {
  container.querySelectorAll('.rs-review-editor-row').forEach((el) => el.remove());
  const table = anchorRow.closest<HTMLTableElement>('table.rs-diff-table');
  if (!table) return;
  const colspan = getTableColspan(table);
  const loc = `${anchor.path} · ${formatCommentAnchorLabel(anchor)}`;
  const snippetHtml = anchor.codeSnippet && anchor.side !== 'hunk'
    ? `<div class="rs-review-editor-snippet rs-mono">${escapeHtml(anchor.codeSnippet)}</div>`
    : '';
  const editorHtml = `<tr class="rs-review-editor-row"><td colspan="${colspan}">` +
    `<div class="rs-review-editor-card">` +
    `<div class="rs-review-editor-hdr"><span class="rs-mono">${escapeHtml(loc)}</span>` +
    `<span class="rs-muted" style="font-size:0.7rem;">Ctrl+Enter to save</span></div>` +
    `${snippetHtml}` +
    `<textarea class="rs-review-textarea" rows="2" placeholder="Add review comment for this line…">${
      escapeHtml(existing?.comment || '')
    }</textarea>` +
    `<div class="rs-review-editor-footer">` +
    `<button type="button" class="outline secondary rs-mini-btn rs-review-cancel-btn">Cancel</button>` +
    `<button type="button" class="rs-mini-btn rs-review-save-btn">${
      existing ? 'Update comment' : 'Add comment'
    }</button>` +
    `</div></div></td></tr>`;

  let insertAfter: HTMLTableRowElement = anchorRow;
  while (insertAfter.nextElementSibling?.classList.contains('rs-review-comment-row')) {
    insertAfter = insertAfter.nextElementSibling as HTMLTableRowElement;
  }
  insertHtmlAfterRow(insertAfter, editorHtml);
  const editorRow = insertAfter.nextElementSibling as HTMLTableRowElement | null;
  if (!editorRow) return;
  const textarea = editorRow.querySelector<HTMLTextAreaElement>('.rs-review-textarea');
  const saveBtn = editorRow.querySelector<HTMLButtonElement>('.rs-review-save-btn');
  const cancelBtn = editorRow.querySelector<HTMLButtonElement>('.rs-review-cancel-btn');

  const commit = (): void => {
    const val = textarea?.value.trim() || '';
    if (!val) {
      textarea?.focus();
      return;
    }
    const saved = upsertReviewComment(anchor, val, existing?.id ?? null, reqCwd);
    if (!saved) return;
    editorRow.remove();
    syncInlineReviewDom(container, reqCwd, fallbackPath, closeViewer);
  };
  if (cancelBtn) cancelBtn.onclick = () => editorRow.remove();
  if (saveBtn) saveBtn.onclick = commit;
  if (textarea) {
    textarea.onkeydown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        editorRow.remove();
      } else if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) {
        ev.preventDefault();
        commit();
      }
    };
    textarea.focus();
  }
}

export function wireInlineDiffComments(
  container: HTMLElement,
  reqCwd: string,
  fallbackPath?: string | null,
  closeViewer?: () => void,
): void {
  const alreadyBound = boundContainers.has(container);
  boundContainers.set(container, { cwd: reqCwd, closeViewer });
  container.dataset.reviewFallbackPath = fallbackPath || '';
  syncInlineReviewDom(container, reqCwd, fallbackPath, closeViewer);
  if (alreadyBound) return;

  container.addEventListener('click', (ev: Event) => {
    const ctx = boundContainers.get(container);
    const activeCwd = ctx?.cwd ?? state.cwd;
    const activeClose = ctx?.closeViewer;
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;

    const delBtn = target.closest<HTMLButtonElement>('.rs-review-del-btn[data-comment-id]');
    if (delBtn?.dataset.commentId) {
      ev.preventDefault();
      ev.stopPropagation();
      removeReviewComment(delBtn.dataset.commentId);
      syncInlineReviewDom(
        container,
        activeCwd,
        container.dataset.reviewFallbackPath || null,
        activeClose,
      );
      return;
    }

    const editBtn = target.closest<HTMLButtonElement>('.rs-review-edit-btn[data-comment-id]');
    if (editBtn?.dataset.commentId) {
      ev.preventDefault();
      ev.stopPropagation();
      const existing = getReviewComments(activeCwd).find((c) => c.id === editBtn.dataset.commentId);
      const commentRow = editBtn.closest<HTMLTableRowElement>('tr.rs-review-comment-row');
      if (existing && commentRow) {
        openInlineCommentEditor(
          container,
          commentRow,
          existing,
          activeCwd,
          existing,
          container.dataset.reviewFallbackPath || null,
          activeClose,
        );
      }
      return;
    }

    if (target.closest('.rs-fold-btn, .rs-diff-expand-btn, .rs-review-editor-row')) return;
    const trigger = target.closest<HTMLElement>(
      '.rs-diff-comment-trigger, td.rs-diff-ln[data-comment-line], td.rs-diff-sign[data-comment-line], tr.rs-diff-tr[data-comment-line] > td.rs-diff-ln, tr.rs-diff-tr[data-comment-line] > td.rs-diff-sign',
    );
    if (!trigger) return;
    const row = trigger.closest<HTMLTableRowElement>('tr.rs-diff-tr');
    if (!row || row.classList.contains('rs-diff-footer-expand')) return;
    const anchor = extractAnchorFromClick(
      trigger,
      row,
      container.dataset.reviewFallbackPath || null,
    );
    if (!anchor) return;
    ev.preventDefault();
    ev.stopPropagation();
    openInlineCommentEditor(
      container,
      row,
      anchor,
      activeCwd,
      null,
      container.dataset.reviewFallbackPath || null,
      activeClose,
    );
  });
}
