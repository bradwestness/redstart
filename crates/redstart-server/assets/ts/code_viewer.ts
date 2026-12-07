/** Line-numbered, host-driven foldable workspace file viewer for Web UI. */
import { escapeHtml, lucideSvg, safeEncodeURIComponent } from '@rs/dom';
import {
  FOLD_KIND,
  type FoldRange,
  normalizeClientFolds,
  renderFoldButtonHtml,
  renderFoldPillHtml,
  renderFoldToolbarHtml,
} from '@rs/code_fold';
import { renderSemanticLineHtml } from '@rs/highlight';
import type { SemanticHighlight } from '@rs/types';

/** Renders a workspace source file with line numbers, syntax spans, and collapsible code blocks. */
export function renderFoldableFileHtml(
  lang: string,
  code: string,
  highlight: SemanticHighlight | null = null,
): string {
  const cleanLang = (lang || '').trim().toLowerCase();
  const displayLang = cleanLang ||
    (highlight && highlight.language && highlight.language !== 'Plain Text' &&
        highlight.language !== 'Code'
      ? highlight.language.toLowerCase()
      : 'code');
  const rawLines = String(code ?? '').split('\n').map((
    l,
  ) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const hlLines = highlight && Array.isArray(highlight.lines) ? highlight.lines : null;
  const folds = normalizeClientFolds(highlight?.folds, rawLines.length);
  const foldByStart = new Map<number, FoldRange>();
  let hasCommentsOrImports = false;
  for (const f of folds) {
    foldByStart.set(f.start, f);
    if (f.kind === FOLD_KIND.COMMENT || f.kind === FOLD_KIND.IMPORTS) {
      hasCommentsOrImports = true;
    }
  }

  const rowsHtml = rawLines
    .map((line, idx) => {
      const spans = hlLines && idx < hlLines.length ? (hlLines[idx] ?? null) : null;
      const codeHtml = spans
        ? renderSemanticLineHtml(line || ' ', spans, 0)
        : escapeHtml(line || ' ');
      const fold = foldByStart.get(idx);
      const foldAttrs = fold ? ` data-fold-end="${fold.end}" data-fold-kind="${fold.kind}"` : '';
      const foldBtn = fold ? renderFoldButtonHtml(idx, fold.kind, false) : '';
      const foldPill = fold ? renderFoldPillHtml(idx, fold.end - fold.start, fold.kind, false) : '';
      return `<tr class="rs-code-tr" data-fold-idx="${idx}"${foldAttrs}>` +
        `<td class="rs-code-ln">${idx + 1}</td>` +
        `<td class="rs-code-fold">${foldBtn}</td>` +
        `<td class="rs-code-cell">${codeHtml}${foldPill}</td>` +
        `</tr>`;
    })
    .join('');

  const encoded = safeEncodeURIComponent(code);
  const foldToolbar = folds.length > 0 ? renderFoldToolbarHtml(hasCommentsOrImports) : '';
  const lineSummary = `${rawLines.length} line${rawLines.length === 1 ? '' : 's'}`;

  return `<div class="rs-code-card rs-file-viewer">` +
    `<div class="rs-code-hdr">` +
    `<span class="rs-file-viewer-meta"><span>${
      escapeHtml(displayLang)
    }</span><span class="rs-muted">${escapeHtml(lineSummary)}</span></span>` +
    `<span class="rs-file-viewer-actions">${foldToolbar}` +
    `<button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" title="Copy code">${
      lucideSvg('copy', 13)
    }</button></span>` +
    `</div>` +
    `<div class="rs-code-table-wrap"><table class="rs-code-table rs-fold-table${
      folds.length > 0 ? ' rs-has-folds' : ''
    }"><tbody>${rowsHtml}</tbody></table></div>` +
    `</div>`;
}
