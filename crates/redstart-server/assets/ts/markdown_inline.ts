/** Inline Markdown scanner, formatting, inline math, and autolinking (Web UI). */
import { escapeHtml, lucideSvg } from '@rs/dom';
import { renderInlineLatexHtml } from '@rs/markdown_extras';
import {
  createInlineScanCache,
  formatFileHrefDisplayPath,
  isDownloadableArtifactPath,
  isWhitespace,
  parseAngleAutoLink,
  parseBareAutoLink,
  parseLinkDestination,
  safeAutoLinkHttpUrl,
  safeFileUrl,
  safeUrl,
} from '@rs/markdown_links';
import type { InlineScanCache, ParsedSpan } from '@rs/markdown_links';
import { tryRenderInlineWorkspaceMedia } from '@rs/workspace_media';

export {
  DOWNLOADABLE_ARTIFACT_RE,
  formatFileHrefDisplayPath,
  isDownloadableArtifactPath,
  safeFileUrl,
  safeUrl,
} from '@rs/markdown_links';

const MAX_INLINE_DEPTH = 8;

interface DelimRule {
  readonly delim: string;
  readonly openTag: string;
  readonly closeTag: string;
}

const DELIM_RULES: readonly DelimRule[] = [
  { delim: '***', openTag: '<strong><em>', closeTag: '</em></strong>' },
  { delim: '**', openTag: '<strong>', closeTag: '</strong>' },
  { delim: '__', openTag: '<strong>', closeTag: '</strong>' },
  { delim: '~~', openTag: '<del>', closeTag: '</del>' },
  { delim: '*', openTag: '<em>', closeTag: '</em>' },
];

function parseInlineCodeSpan(src: string, start: number): ParsedSpan | null {
  if (src.startsWith('``', start)) {
    const end = src.indexOf('``', start + 2);
    if (end > start + 2) {
      const raw = src.slice(start + 2, end);
      const inner =
        raw.length >= 2 && raw.startsWith(' ') && raw.endsWith(' ') && raw.trim().length > 0
          ? raw.slice(1, -1)
          : raw;
      return { text: inner, endExclusive: end + 2 };
    }
  }
  const end = src.indexOf('`', start + 1);
  if (end <= start + 1) return null;
  return { text: src.slice(start + 1, end), endExclusive: end + 1 };
}

function renderCodeSpanHtml(code: string, allowAutoLink: boolean): string {
  const codeHtml = `<code>${escapeHtml(code)}</code>`;
  if (!allowAutoLink) return codeHtml;
  const autoUrl = safeAutoLinkHttpUrl(code);
  return autoUrl
    ? `<a class="rs-code-link" href="${
      escapeHtml(autoUrl)
    }" target="_blank" rel="noopener noreferrer">${codeHtml}</a>`
    : codeHtml;
}

function findImageSpanEnd(src: string, start: number, cache: InlineScanCache): number {
  if (src[start] !== '!' || src[start + 1] !== '[') return -1;
  const closeBracket = findBracketClose(src, start + 1, false, cache);
  if (closeBracket < 0 || src[closeBracket + 1] !== '(') return -1;
  const dest = parseLinkDestination(src, closeBracket + 1, true, cache);
  return dest ? dest.endExclusive : -1;
}

function findBracketClose(
  src: string,
  openIdx: number,
  allowNestedImages: boolean,
  cache: InlineScanCache,
): number {
  let j = openIdx + 1;
  while (j < src.length) {
    const ch = src[j];
    if (ch === '`') {
      const code = parseInlineCodeSpan(src, j);
      if (code) {
        j = code.endExclusive;
        continue;
      }
    }
    if (allowNestedImages && ch === '!' && src[j + 1] === '[') {
      const imgEnd = findImageSpanEnd(src, j, cache);
      if (imgEnd > j) {
        j = imgEnd;
        continue;
      }
    }
    if (ch === '[') return -1;
    if (ch === ']') return j;
    j++;
  }
  return -1;
}

function findLinkSpanEnd(src: string, start: number, cache: InlineScanCache): number {
  if (src[start] !== '[') return -1;
  const closeBracket = findBracketClose(src, start, true, cache);
  if (closeBracket <= start + 1 || src[closeBracket + 1] !== '(') return -1;
  const dest = parseLinkDestination(src, closeBracket + 1, false, cache);
  return dest ? dest.endExclusive : -1;
}

function skipAtomicInlineInMath(
  src: string,
  idx: number,
  cache: InlineScanCache,
  allowLinks: boolean,
  allowImages: boolean,
): number {
  const ch = src[idx];
  if (ch === '`') {
    const code = parseInlineCodeSpan(src, idx);
    if (code) return code.endExclusive;
  }
  if (allowImages && ch === '!' && src[idx + 1] === '[') {
    const imgEnd = findImageSpanEnd(src, idx, cache);
    if (imgEnd > idx) return imgEnd;
  }
  if (allowLinks && ch === '[') {
    const linkEnd = findLinkSpanEnd(src, idx, cache);
    if (linkEnd > idx) return linkEnd;
  }
  if (ch === '<') {
    const angle = parseAngleAutoLink(src, idx);
    if (angle) return angle.endExclusive;
  }
  if (ch === 'h' || ch === 'H') {
    const bare = parseBareAutoLink(src, idx, cache);
    if (bare) return bare.endExclusive;
  }
  return -1;
}

function parseInlineMath(
  src: string,
  start: number,
  cache: InlineScanCache,
  allowLinks: boolean,
  allowImages: boolean,
): { span: ParsedSpan | null; reachedEnd: number } {
  if (src[start] !== '$') return { span: null, reachedEnd: -1 };
  if (start > 0 && (src[start - 1] === '\\' || src[start - 1] === '$')) {
    return { span: null, reachedEnd: -1 };
  }
  if (start + 2 >= src.length || src[start + 1] === '$' || isWhitespace(src[start + 1])) {
    return { span: null, reachedEnd: -1 };
  }
  let end = start + 1;
  let visited: number[] | null = null;
  while (end < src.length) {
    const cachedStop = cache.mathNextStop.get(end);
    if (cachedStop !== undefined) {
      end = cachedStop;
      break;
    }
    if (src[end] === '\n') break;
    if (src[end] === '$' && src[end - 1] !== '\\') break;
    const skipEnd = skipAtomicInlineInMath(src, end, cache, allowLinks, allowImages);
    if (skipEnd > end) {
      const nl = src.indexOf('\n', end);
      if (nl !== -1 && nl < skipEnd) {
        end = nl;
        break;
      }
      if (!visited) visited = [start + 1];
      visited.push(end, skipEnd);
      end = skipEnd;
      continue;
    }
    end++;
  }
  if (visited) {
    for (const pos of visited) cache.mathNextStop.set(pos, end);
  }
  if (end >= src.length) return { span: null, reachedEnd: src.length };
  if (src[end] === '\n') return { span: null, reachedEnd: end };
  if (end <= start + 1 || isWhitespace(src[end - 1])) return { span: null, reachedEnd: -1 };
  if (end + 1 < src.length && /\d/.test(src[end + 1] ?? '')) return { span: null, reachedEnd: -1 };
  const expr = src.slice(start + 1, end);
  if (/^\d[\d,.]*[kKmMbB]?$/.test(expr.trim())) return { span: null, reachedEnd: -1 };
  return { span: { text: expr, endExclusive: end + 1 }, reachedEnd: -1 };
}

function extractPlainAlt(alt: string): string {
  const cache = createInlineScanCache();
  let out = '';
  let i = 0;
  let noMathUntil = -1;
  while (i < alt.length) {
    const ch = alt[i] ?? '';
    if (ch === '`') {
      const code = parseInlineCodeSpan(alt, i);
      if (code) {
        out += code.text;
        i = code.endExclusive;
        continue;
      }
    }
    if (ch === '<') {
      const angle = parseAngleAutoLink(alt, i);
      if (angle) {
        out += alt.slice(i, angle.endExclusive);
        i = angle.endExclusive;
        continue;
      }
    }
    if (ch === 'h' || ch === 'H') {
      const bare = parseBareAutoLink(alt, i, cache);
      if (bare) {
        out += bare.text;
        i = bare.endExclusive;
        continue;
      }
    }
    if (ch === '$' && i >= noMathUntil) {
      const res = parseInlineMath(alt, i, cache, false, false);
      if (res.span) {
        out += res.span.text;
        i = res.span.endExclusive;
        continue;
      }
      if (res.reachedEnd > noMathUntil) noMathUntil = res.reachedEnd;
    }
    out += ch;
    i++;
  }
  return out;
}

function findClosingDelimiter(
  src: string,
  contentStart: number,
  delim: string,
  cache: InlineScanCache,
): number {
  let j = contentStart;
  const limit = src.length - delim.length;
  while (j <= limit) {
    const ch = src[j];
    if (ch === '`') {
      const code = parseInlineCodeSpan(src, j);
      if (code) {
        j = code.endExclusive;
        continue;
      }
    }
    if (ch === '!' && src[j + 1] === '[') {
      const imgEnd = findImageSpanEnd(src, j, cache);
      if (imgEnd > j) {
        j = imgEnd;
        continue;
      }
    }
    if (ch === '[') {
      const linkEnd = findLinkSpanEnd(src, j, cache);
      if (linkEnd > j) {
        j = linkEnd;
        continue;
      }
    }
    if (ch === '<') {
      const angle = parseAngleAutoLink(src, j);
      if (angle) {
        j = angle.endExclusive;
        continue;
      }
    }
    if (src.startsWith(delim, j)) return j;
    j++;
  }
  return -1;
}

function tryRenderImageAt(
  src: string,
  start: number,
  depth: number,
  inLink: boolean,
  cache: InlineScanCache,
): ParsedSpan | null {
  if (src[start] !== '!' || src[start + 1] !== '[') return null;
  const closeBracket = findBracketClose(src, start + 1, false, cache);
  if (closeBracket < 0 || src[closeBracket + 1] !== '(') return null;
  const dest = parseLinkDestination(src, closeBracket + 1, true, cache);
  if (!dest) return null;
  const alt = src.slice(start + 2, closeBracket);
  const plainAlt = extractPlainAlt(alt);
  const wsHtml = tryRenderInlineWorkspaceMedia(plainAlt, dest.text);
  if (wsHtml) return { text: wsHtml, endExclusive: dest.endExclusive };
  const safe = safeUrl(dest.text);
  if (safe) {
    return {
      text: `<img src="${escapeHtml(safe)}" alt="${escapeHtml(plainAlt)}" loading="lazy">`,
      endExclusive: dest.endExclusive,
    };
  }
  return {
    text: depth < MAX_INLINE_DEPTH ? scanInline(alt, depth + 1, inLink) : escapeHtml(alt),
    endExclusive: dest.endExclusive,
  };
}

function tryRenderLinkAt(
  src: string,
  start: number,
  depth: number,
  cache: InlineScanCache,
): ParsedSpan | null {
  const closeBracket = findBracketClose(src, start, true, cache);
  if (closeBracket <= start + 1 || src[closeBracket + 1] !== '(') return null;
  const dest = parseLinkDestination(src, closeBracket + 1, false, cache);
  if (!dest) return null;
  const label = src.slice(start + 1, closeBracket);
  const labelHtml = depth < MAX_INLINE_DEPTH
    ? scanInline(label, depth + 1, true)
    : escapeHtml(label);
  if (labelHtml.includes('rs-ws-media-card')) {
    return { text: labelHtml, endExclusive: dest.endExclusive };
  }
  const fileHref = safeFileUrl(dest.text);
  if (fileHref) {
    const isArtifact = isDownloadableArtifactPath(fileHref);
    const cls = isArtifact ? 'rs-file-link is-download' : 'rs-file-link';
    const icon = lucideSvg(isArtifact ? 'download' : 'file', 13);
    const targetPath = formatFileHrefDisplayPath(fileHref);
    const tip = isArtifact ? `Download from host: ${targetPath}` : `Open from host: ${targetPath}`;
    return {
      text: `<a href="#" class="${cls}" data-file-href="${escapeHtml(fileHref)}" title="${
        escapeHtml(tip)
      }">${icon}<span>${labelHtml}</span></a>`,
      endExclusive: dest.endExclusive,
    };
  }
  const safe = safeUrl(dest.text);
  if (safe) {
    return {
      text: `<a href="${
        escapeHtml(safe)
      }" target="_blank" rel="noopener noreferrer">${labelHtml}</a>`,
      endExclusive: dest.endExclusive,
    };
  }
  return { text: labelHtml, endExclusive: dest.endExclusive };
}

function renderAutoLinkAnchor(url: string): string {
  const escaped = escapeHtml(url);
  return `<a href="${escaped}" target="_blank" rel="noopener noreferrer">${escaped}</a>`;
}

function matchDelimRule(src: string, start: number): DelimRule | null {
  for (const rule of DELIM_RULES) {
    if (src.startsWith(rule.delim, start)) return rule;
  }
  return null;
}

function scanInline(src: string, depth: number, inLink: boolean): string {
  if (!src) return '';
  const cache = createInlineScanCache();
  let out = '';
  let i = 0;
  const exhaustedDelims = new Set<string>();
  let noMathUntil = -1;
  while (i < src.length) {
    const ch = src[i] ?? '';
    if (ch === '`') {
      const code = parseInlineCodeSpan(src, i);
      if (code) {
        out += renderCodeSpanHtml(code.text, !inLink);
        i = code.endExclusive;
        continue;
      }
      out += '`';
      i++;
      continue;
    }
    if (ch === '!' && src[i + 1] === '[') {
      const img = tryRenderImageAt(src, i, depth, inLink, cache);
      if (img) {
        out += img.text;
        i = img.endExclusive;
        continue;
      }
    }
    if (ch === '[' && !inLink) {
      const link = tryRenderLinkAt(src, i, depth, cache);
      if (link) {
        out += link.text;
        i = link.endExclusive;
        continue;
      }
    }
    if (ch === '<') {
      const angle = parseAngleAutoLink(src, i);
      if (angle) {
        out += inLink
          ? escapeHtml(src.slice(i, angle.endExclusive))
          : renderAutoLinkAnchor(angle.text);
        i = angle.endExclusive;
        continue;
      }
    }
    if (ch === 'h' || ch === 'H') {
      const bare = parseBareAutoLink(src, i, cache);
      if (bare) {
        out += inLink ? escapeHtml(bare.text) : renderAutoLinkAnchor(bare.text);
        i = bare.endExclusive;
        continue;
      }
    }
    if (ch === '$' && i >= noMathUntil) {
      const res = parseInlineMath(src, i, cache, !inLink, true);
      if (res.span) {
        out += renderInlineLatexHtml(res.span.text);
        i = res.span.endExclusive;
        continue;
      }
      if (res.reachedEnd > noMathUntil) noMathUntil = res.reachedEnd;
    }
    if (depth < MAX_INLINE_DEPTH && (ch === '*' || ch === '_' || ch === '~')) {
      const rule = matchDelimRule(src, i);
      if (rule) {
        const contentStart = i + rule.delim.length;
        const end = exhaustedDelims.has(rule.delim)
          ? -1
          : findClosingDelimiter(src, contentStart, rule.delim, cache);
        if (end > contentStart) {
          const inner = src.slice(contentStart, end);
          out += `${rule.openTag}${scanInline(inner, depth + 1, inLink)}${rule.closeTag}`;
          i = end + rule.delim.length;
          continue;
        }
        if (end === -1) exhaustedDelims.add(rule.delim);
        out += rule.delim;
        i = contentStart;
        continue;
      }
    }
    out += escapeHtml(ch);
    i++;
  }
  return out;
}

export function renderInlineMd(s: unknown): string {
  return scanInline(String(s ?? ''), 0, false);
}
