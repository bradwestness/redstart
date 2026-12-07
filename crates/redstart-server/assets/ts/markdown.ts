/** Markdown parser, inline sanitizer/renderer, diff highlighter, and code card markup. */
import { escapeHtml, lucideSvg, safeEncodeURIComponent } from '@rs/dom';
import { classifyDiffLineRoles } from '@rs/diff_parse';
import { getCachedHostHighlight, renderSemanticBlockHtml } from '@rs/highlight';
import {
  collectAndRenderList,
  parseListLine,
  renderCalloutHtml,
  renderInlineLatexHtml,
  setDefaultInlineMdRenderer,
} from '@rs/markdown_extras';
import { renderSvgCardHtml } from '@rs/svg_cards';
import type { SemanticHighlight } from '@rs/types';
import {
  isStandaloneWorkspaceMediaLine,
  tryRenderInlineWorkspaceMedia,
  tryRenderStandaloneWorkspaceMedia,
} from '@rs/workspace_media';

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

const TOKEN_PREFIX = '\u0000T';
const TOKEN_SUFFIX = '\u0000';

function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    if (s.charCodeAt(i) <= 0x1f) return true;
  }
  return false;
}

function hasTokenPlaceholder(text: string): boolean {
  let pos = text.indexOf(TOKEN_PREFIX);
  while (pos !== -1) {
    const digitsStart = pos + TOKEN_PREFIX.length;
    const end = text.indexOf(TOKEN_SUFFIX, digitsStart);
    if (end === -1) return false;
    if (end > digitsStart && /^\d+$/.test(text.slice(digitsStart, end))) return true;
    pos = text.indexOf(TOKEN_PREFIX, pos + 1);
  }
  return false;
}

function replaceTokenPlaceholders(text: string, table: readonly string[]): string {
  let pos = text.indexOf(TOKEN_PREFIX);
  if (pos === -1) return text;
  let out = '';
  let cursor = 0;
  while (pos !== -1) {
    const digitsStart = pos + TOKEN_PREFIX.length;
    const end = text.indexOf(TOKEN_SUFFIX, digitsStart);
    if (end === -1) break;
    const numStr = text.slice(digitsStart, end);
    if (numStr.length > 0 && /^\d+$/.test(numStr)) {
      out += text.slice(cursor, pos) + (table[Number(numStr)] ?? '');
      cursor = end + TOKEN_SUFFIX.length;
      pos = text.indexOf(TOKEN_PREFIX, cursor);
    } else {
      pos = text.indexOf(TOKEN_PREFIX, pos + 1);
    }
  }
  return out + text.slice(cursor);
}

export function safeUrl(raw: unknown): string {
  let u = String(raw ?? '').trim();
  if (u.startsWith('<') && u.endsWith('>') && u.length >= 2) u = u.slice(1, -1).trim();
  if (!u || hasControlChar(u) || /\s/.test(u)) return '';
  return /^(https?:|mailto:|data:image\/(png|jpeg|jpg|gif|webp);base64,)/i.test(u) ? u : '';
}

export function safeFileUrl(raw: unknown): string {
  let u = String(raw ?? '').trim();
  const br = u.startsWith('<') && u.endsWith('>') && u.length >= 2;
  if (br) u = u.slice(1, -1).trim();
  if (!u || hasControlChar(u) || (br ? /[<>]/.test(u) : /\s/.test(u))) return '';
  return /^file:\/\/\//i.test(u) ? u : '';
}

export const DOWNLOADABLE_ARTIFACT_RE =
  /\.(?:aab|apk|zip|tar|gz|tgz|xz|bz2|7z|rar|pdf|dmg|pkg|deb|rpm|exe|msi|appimage|wasm|bin|so|dylib|dll|jar|whl|csv|xlsx|docx|pptx|mp3|mp4|mov|wav|ogg|flac)$/i;

export function isDownloadableArtifactPath(rawPath: unknown): boolean {
  const beforeHash = String(rawPath ?? '').split('#')[0] ?? '';
  const clean = (beforeHash.split('?')[0] ?? '').trim();
  return DOWNLOADABLE_ARTIFACT_RE.test(clean);
}

export function formatFileHrefDisplayPath(fileHref: unknown): string {
  const raw = String(fileHref ?? '');
  const beforeHash = raw.replace(/^file:\/\//i, '').split('#')[0] ?? '';
  let stripped = beforeHash.split('?')[0] ?? '';
  try {
    stripped = decodeURIComponent(stripped);
  } catch {
    /* keep raw percent-encoded path */
  }
  return stripped || raw;
}

export function renderInlineMd(s: unknown): string {
  const tokens: string[] = [];
  const plainTokens: string[] = [];
  const stash = (html: string, plain = ''): string => {
    const idx = tokens.length;
    tokens.push(html);
    plainTokens.push(plain);
    return `${TOKEN_PREFIX}${idx}${TOKEN_SUFFIX}`;
  };
  const renderLabelHtml = (label: string): string =>
    replaceTokenPlaceholders(escapeHtml(label), tokens);
  const renderPlainText = (text: string): string => replaceTokenPlaceholders(text, plainTokens);
  let raw = String(s ?? '').replaceAll(TOKEN_SUFFIX, '');
  // Extract code spans (multi-backtick first per CommonMark), inline LaTeX math,
  // images, and links into inert placeholders BEFORE emphasis formatting
  // so link/image/emphasis passes can never nest into or break HTML attributes.
  raw = raw.replace(/``([\s\S]+?)``/g, (_, code: string) => {
    const inner =
      code.length >= 2 && code.startsWith(' ') && code.endsWith(' ') && code.trim().length > 0
        ? code.slice(1, -1)
        : code;
    return stash(`<code>${escapeHtml(inner)}</code>`, inner);
  });
  raw = raw.replace(
    /`([^`]+)`/g,
    (_, code: string) => stash(`<code>${escapeHtml(code)}</code>`, code),
  );
  raw = raw.replace(
    /(^|[^\\$])\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g,
    (full, pre: string, expr: string) => {
      if (/^\d[\d,.]*[kKmMbB]?$/.test(expr.trim())) return full;
      return `${pre}${stash(renderInlineLatexHtml(expr), expr)}`;
    },
  );
  raw = raw.replace(
    /!\[([^[\]]*)\]\((<[^>\r\n]+>|[^)\s]+)(?:\s+"[^"]*")?\)/g,
    (_, alt: string, url: string) => {
      const plainAlt = renderPlainText(alt);
      const wsHtml = tryRenderInlineWorkspaceMedia(plainAlt, url);
      if (wsHtml) return stash(wsHtml, plainAlt);
      const safe = safeUrl(url);
      return safe
        ? stash(
          `<img src="${escapeHtml(safe)}" alt="${escapeHtml(plainAlt)}" loading="lazy">`,
          plainAlt,
        )
        : alt;
    },
  );
  raw = raw.replace(/\[([^[\]]+)\]\((<[^>\r\n]+>|[^)\s]+)\)/g, (_, label: string, url: string) => {
    if (hasTokenPlaceholder(label) && renderLabelHtml(label).includes('rs-ws-media-card')) {
      return label;
    }
    const fileHref = safeFileUrl(url);
    if (fileHref) {
      const isArtifact = isDownloadableArtifactPath(fileHref);
      const cls = isArtifact ? 'rs-file-link is-download' : 'rs-file-link';
      const icon = lucideSvg(isArtifact ? 'download' : 'file', 13);
      const targetPath = formatFileHrefDisplayPath(fileHref);
      const tip = isArtifact
        ? `Download from host: ${targetPath}`
        : `Open from host: ${targetPath}`;
      return stash(
        `<a href="#" class="${cls}" data-file-href="${escapeHtml(fileHref)}" title="${
          escapeHtml(tip)
        }">${icon}<span>${renderLabelHtml(label)}</span></a>`,
        renderPlainText(label),
      );
    }
    const safe = safeUrl(url);
    return safe
      ? stash(
        `<a href="${escapeHtml(safe)}" target="_blank" rel="noopener noreferrer">${
          renderLabelHtml(label)
        }</a>`,
        renderPlainText(label),
      )
      : label;
  });
  let out = escapeHtml(raw);
  out = out.replace(/\*\*\*([^*]+)\*\*\*/g, '<strong><em>$1</em></strong>');
  out = out.replace(/\*\*([^*]+)\*\*\*/g, '<strong>$1</strong>*');
  out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  out = out.replace(/__([^_]+)__/g, '<strong>$1</strong>');
  out = out.replace(/~~([^~]+)~~/g, '<del>$1</del>');
  out = out.replace(/\*([^*]+)\*/g, '<em>$1</em>');
  return replaceTokenPlaceholders(out, tokens);
}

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
  const lines = String(md ?? '').split('\n');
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
      const firstQuote = rawQ[0];
      const calloutM = firstQuote !== undefined
        ? firstQuote.trim().match(/^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*$/i)
        : null;
      if (calloutM) {
        html += renderCalloutHtml(calloutM[1] ?? 'note', rawQ.slice(1), renderInlineMd);
      } else {
        html += `<blockquote>${rawQ.map((q) => renderInlineMd(q)).join('<br>')}</blockquote>`;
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
      para.push(renderInlineMd(curLine));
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
