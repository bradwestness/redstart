/** Markdown parser, inline sanitizer/renderer, diff highlighter, and code card markup. */
import { escapeHtml, lucideSvg, safeEncodeURIComponent } from '@rs/dom';
import { classifyDiffLineRoles } from '@rs/diff_parse';
import { getCachedHostHighlight, renderSemanticBlockHtml } from '@rs/highlight';
import {
  collectAndRenderList,
  parseListLine,
  renderCalloutHtml,
  setDefaultInlineMdRenderer,
} from '@rs/markdown_extras';
import { renderInlineMd } from '@rs/markdown_inline';
import { healStreamingMarkdown } from '@rs/markdown_stream_heal';
import { renderSvgCardHtml } from '@rs/svg_cards';
import type { SemanticHighlight } from '@rs/types';
import {
  isStandaloneWorkspaceMediaLine,
  tryRenderStandaloneWorkspaceMedia,
} from '@rs/workspace_media';

export {
  DOWNLOADABLE_ARTIFACT_RE,
  formatFileHrefDisplayPath,
  isDownloadableArtifactPath,
  renderInlineMd,
  safeFileUrl,
  safeUrl,
} from '@rs/markdown_inline';
export {
  initMarkdownBlockPlainHtml,
  markStreamBlockIn,
  patchCalloutInPlace,
  patchCodeCardInPlace,
  patchListInPlace,
  patchMarkdownBlocksInPlace,
  patchStreamingInlineElement,
  patchTableInPlace,
  patchTableRowInPlace,
  wireCopyCodeButtons,
} from '@rs/markdown_patch';
export type { PatchedHtmlElement } from '@rs/markdown_patch';

setDefaultInlineMdRenderer(renderInlineMd);

export function splitTableCells(line: string): string[] {
  let s = line.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|')) s = s.slice(0, -1);
  return s.split('|').map((c) => c.trim());
}

export function looksLikeUnifiedDiff(code: unknown): boolean {
  const lines = String(code ?? '').split('\n');
  const limit = Math.min(lines.length, 20);
  let hasMinus = false;
  let hasPlus = false;
  for (let i = 0; i < limit; i++) {
    const rawLine = lines[i] ?? '';
    const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;
    if (/^@{2,} /.test(line)) return true;
    if (line.startsWith('--- ')) hasMinus = true;
    if (line.startsWith('+++ ')) hasPlus = true;
  }
  return hasMinus && hasPlus;
}

export function highlightDiffHtml(
  diff: unknown,
  highlight: SemanticHighlight | null = null,
): string {
  const src = String(diff ?? '');
  if (highlight) {
    return renderSemanticBlockHtml(src, highlight, true);
  }
  const lines = src.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const roles = classifyDiffLineRoles(lines);
  return lines.map((line, idx) => {
    const r = roles[idx];
    const cls = r === 'add' || r === 'del' || r === 'hunk' ? r : '';
    return `<span class="rs-diff-line ${cls}">${escapeHtml(line || ' ')}</span>`;
  }).join('');
}

export function renderCodeCard(
  lang: string,
  code: string,
  closed = true,
  precomputedHighlight: SemanticHighlight | null = null,
  isDiffOverride: boolean | null = null,
): string {
  const cleanLang = (lang || '').trim().toLowerCase();
  const isDiff = typeof isDiffOverride === 'boolean'
    ? isDiffOverride
    : (cleanLang === 'diff' || cleanLang === 'patch' || (!cleanLang && looksLikeUnifiedDiff(code)));
  const resolvedHl = precomputedHighlight ||
    (closed ? getCachedHostHighlight(code, cleanLang, '', isDiff) : null);
  const bodyHtml = isDiff
    ? `<pre style="padding:0.45rem 0;">${highlightDiffHtml(code, resolvedHl)}</pre>`
    : `<pre><code>${
      resolvedHl ? renderSemanticBlockHtml(code, resolvedHl, false) : escapeHtml(code)
    }</code></pre>`;
  const encoded = safeEncodeURIComponent(code);
  const displayLang = cleanLang ||
    (resolvedHl && resolvedHl.language && resolvedHl.language !== 'Plain Text' &&
        resolvedHl.language !== 'Code'
      ? resolvedHl.language.toLowerCase()
      : (isDiff ? 'diff' : 'code'));
  const pendingAttr = resolvedHl ? '0' : '1';
  return `<div class="rs-code-card" data-hl-lang="${escapeHtml(cleanLang)}" data-hl-diff="${
    isDiff ? '1' : '0'
  }" data-hl-complete="${
    closed ? '1' : '0'
  }" data-hl-pending="${pendingAttr}"><div class="rs-code-hdr"><span>${
    escapeHtml(displayLang)
  }</span><button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" title="Copy code">${
    lucideSvg('copy', 13)
  }</button></div>${bodyHtml}</div>`;
}

export function isTableSep(line: string | undefined): boolean {
  return /^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?$/.test((line ?? '').trim());
}

export function renderMarkdown(md: unknown, isStreaming = false): string {
  const raw = String(md ?? '');
  const source = isStreaming ? healStreamingMarkdown(raw) : raw;
  const lines = source.split('\n');
  let html = '';
  let i = 0;
  while (i < lines.length) {
    const line = lines[i] ?? '';
    const trimmed = line.trim();
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      const fence = trimmed.startsWith('```') ? '```' : '~~~';
      const lang = trimmed.slice(3).trim();
      const code: string[] = [];
      let closed = false;
      i++;
      while (i < lines.length && !(lines[i] ?? '').trimStart().startsWith(fence)) {
        code.push(lines[i] ?? '');
        i++;
      }
      if (i < lines.length) {
        closed = true;
        i++;
      }
      const langLower = lang.toLowerCase();
      if (langLower === 'mermaid' || langLower === 'svg') {
        html += renderSvgCardHtml(langLower, code.join('\n'), closed || !isStreaming);
      } else {
        html += renderCodeCard(lang, code.join('\n'), closed || !isStreaming);
      }
      continue;
    }
    if (trimmed.startsWith('![') || trimmed.startsWith('[![')) {
      const mediaHtml = tryRenderStandaloneWorkspaceMedia(trimmed);
      if (mediaHtml) {
        html += mediaHtml;
        i++;
        continue;
      }
    }
    if (trimmed.startsWith('$$')) {
      if (trimmed.length > 4 && trimmed.endsWith('$$')) {
        html += renderSvgCardHtml('math', trimmed.slice(2, -2).trim(), true);
        i++;
        continue;
      }
      const mathLines: string[] = [];
      const firstRest = trimmed.slice(2).trim();
      if (firstRest) mathLines.push(firstRest);
      let closed = false;
      i++;
      while (i < lines.length) {
        const curLine = lines[i] ?? '';
        const curTrim = curLine.trim();
        if (curTrim === '$$' || (curTrim.endsWith('$$') && curTrim.length > 2)) {
          if (curTrim.length > 2) mathLines.push(curTrim.slice(0, -2).trim());
          closed = true;
          i++;
          break;
        }
        mathLines.push(curLine);
        i++;
      }
      html += renderSvgCardHtml('math', mathLines.join('\n').trim(), closed);
      continue;
    }
    if (line.includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1])) {
      const headers = splitTableCells(line);
      const aligns = splitTableCells(lines[i + 1] ?? '').map((c) =>
        c.startsWith(':') && c.endsWith(':') ? 'center' : (c.endsWith(':') ? 'right' : 'left')
      );
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length) {
        const rowLine = lines[i] ?? '';
        if (!rowLine.trim() || !rowLine.includes('|')) break;
        rows.push(splitTableCells(rowLine));
        i++;
      }
      html += '<div class="rs-table-wrap" style="overflow-x:auto"><table><thead><tr>' +
        headers.map((h, c) =>
          `<th style="text-align:${aligns[c] ?? 'left'}">${renderInlineMd(h)}</th>`
        )
          .join('') +
        '</tr></thead><tbody>' +
        rows.map((r) =>
          '<tr>' +
          headers.map((_, c) =>
            `<td style="text-align:${aligns[c] ?? 'left'}">${renderInlineMd(r[c] ?? '')}</td>`
          ).join('') +
          '</tr>'
        ).join('') +
        '</tbody></table></div>';
      continue;
    }
    if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) {
      html += '<hr>';
      i++;
      continue;
    }
    if (trimmed.startsWith('>')) {
      const rawQ: string[] = [];
      while (i < lines.length && (lines[i] ?? '').trimStart().startsWith('>')) {
        rawQ.push((lines[i] ?? '').trimStart().replace(/^>\s?/, ''));
        i++;
      }
      const quoteLines = isStreaming && i === lines.length && rawQ.length > 0
        ? [...rawQ.slice(0, -1), (rawQ[rawQ.length - 1] ?? '').replace(/[ \t]+$/, '')]
        : rawQ;
      const firstQuote = quoteLines[0];
      const calloutM = firstQuote !== undefined
        ? firstQuote.trim().match(/^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*$/i)
        : null;
      if (calloutM) {
        html += renderCalloutHtml(calloutM[1] ?? 'note', quoteLines.slice(1), renderInlineMd);
      } else {
        html += `<blockquote>${quoteLines.map((q) => renderInlineMd(q)).join('<br>')}</blockquote>`;
      }
      continue;
    }
    const hm = trimmed.match(/^(#{1,6})\s+(.*)$/);
    if (hm) {
      const lvl = (hm[1] ?? '#').length;
      html += `<h${lvl} style="margin:0.4rem 0">${renderInlineMd(hm[2] ?? '')}</h${lvl}>`;
      i++;
      continue;
    }
    const listRes = collectAndRenderList(lines, i, renderInlineMd);
    if (listRes) {
      html += listRes.html;
      i = listRes.nextIdx;
      continue;
    }
    if (!trimmed) {
      i++;
      continue;
    }
    const para: string[] = [];
    while (i < lines.length) {
      const curLine = lines[i] ?? '';
      const curTrim = curLine.trim();
      if (
        !curTrim ||
        curTrim.startsWith('```') ||
        curTrim.startsWith('~~~') ||
        curTrim.startsWith('$$') ||
        curTrim.startsWith('>') ||
        /^#{1,6}\s+/.test(curTrim) ||
        parseListLine(curLine) !== null ||
        isStandaloneWorkspaceMediaLine(curLine) ||
        /^(?:[-*_]\s*){3,}$/.test(curTrim) ||
        (curLine.includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1]))
      ) {
        break;
      }
      const inlineSrc = isStreaming && i === lines.length - 1
        ? curLine.replace(/[ \t]+$/, '')
        : curLine;
      para.push(renderInlineMd(inlineSrc));
      i++;
    }
    if (para.length) {
      html += `<p>${para.join('<br>')}</p>`;
    } else {
      html += `<p>${renderInlineMd(line)}</p>`;
      i++;
    }
  }
  return html;
}
