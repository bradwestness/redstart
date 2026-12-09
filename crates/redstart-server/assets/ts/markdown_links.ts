/** URL/file link sanitizers, autolink parsing, and O(N) cached link destination helpers (Web UI). */

const BARE_URL_PREFIX_CHARS = ' \t\r\n([{:,;"\'—–';
const BARE_URL_STOP_CHARS = '<>"\'`\\';
const BARE_URL_TRAILING_PUNCT = '.,;:!?';
const BARE_URL_TRIM_CANDIDATE_CHARS = '.,;:!?)]}';

export interface ParsedSpan {
  text: string;
  endExclusive: number;
}

export interface InlineScanCache {
  readonly parenMatch: Map<number, number>;
  readonly mathNextStop: Map<number, number>;
  bareUrlRunStart: number;
  bareUrlRunEnd: number;
  bareUrlRunLastNonTrim: number;
}

export function createInlineScanCache(): InlineScanCache {
  return {
    parenMatch: new Map<number, number>(),
    mathNextStop: new Map<number, number>(),
    bareUrlRunStart: -1,
    bareUrlRunEnd: -1,
    bareUrlRunLastNonTrim: -1,
  };
}

export function isWhitespace(ch: string | undefined): boolean {
  return ch !== undefined && /\s/.test(ch);
}

function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    if (s.charCodeAt(i) <= 0x1f) return true;
  }
  return false;
}

function isBareUrlChar(src: string, idx: number): boolean {
  const code = src.charCodeAt(idx);
  if (code <= 0x20 || code === 0x7f) return false;
  const ch = src[idx] ?? '';
  return !/\s/.test(ch) && !BARE_URL_STOP_CHARS.includes(ch);
}

function httpSchemeLength(src: string, start: number): number {
  const head = src.slice(start, start + 8).toLowerCase();
  if (head.startsWith('https://')) return 8;
  if (head.startsWith('http://')) return 7;
  return 0;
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

export function isValidHttpAuthority(authority: string): boolean {
  if (!authority) return false;
  const atIdx = authority.lastIndexOf('@');
  const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
  if (!hostPort) return false;
  if (hostPort.startsWith('[')) {
    return hostPort.indexOf(']') > 1;
  }
  const colonIdx = hostPort.lastIndexOf(':');
  const host = colonIdx >= 0 ? hostPort.slice(0, colonIdx) : hostPort;
  if (!host || host.startsWith('.') || host.endsWith('.') || host.includes('..')) return false;
  return /^localhost$/i.test(host) || host.includes('.');
}

/**
 * Validates that `raw` is a complete, safe `http://` or `https://` URL suitable for
 * autolinking (used for backtick-wrapped URLs and bare/angle-bracket autolinks).
 */
export function safeAutoLinkHttpUrl(raw: unknown): string {
  const u = String(raw ?? '').trim();
  if (!/^https?:\/\//i.test(u)) return '';
  for (let i = 0; i < u.length; i++) {
    const code = u.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) return '';
  }
  if (/[<>"'`\\]/.test(u)) return '';
  const afterScheme = u.slice(u.indexOf('://') + 3);
  const authorityEnd = afterScheme.search(/[/?#]/);
  const authority = authorityEnd === -1 ? afterScheme : afterScheme.slice(0, authorityEnd);
  return isValidHttpAuthority(authority) ? u : '';
}

/**
 * Splits trailing sentence punctuation and unmatched closing brackets off a bare URL candidate
 * in O(N) time while keeping balanced parentheses/brackets (e.g. Wikipedia URLs) intact.
 */
export function splitBareUrlCandidate(raw: string): { url: string; trailing: string } {
  let end = raw.length;
  let counted = false;
  let parenBal = 0;
  let bracketBal = 0;
  let braceBal = 0;
  while (end > 0) {
    const ch = raw[end - 1] ?? '';
    if (BARE_URL_TRAILING_PUNCT.includes(ch)) {
      end--;
      continue;
    }
    if (ch === ')' || ch === ']' || ch === '}') {
      if (!counted) {
        counted = true;
        for (let i = 0; i < end; i++) {
          const c = raw[i];
          if (c === '(') parenBal--;
          else if (c === ')') parenBal++;
          else if (c === '[') bracketBal--;
          else if (c === ']') bracketBal++;
          else if (c === '{') braceBal--;
          else if (c === '}') braceBal++;
        }
      }
      if (ch === ')' && parenBal > 0) {
        parenBal--;
        end--;
        continue;
      }
      if (ch === ']' && bracketBal > 0) {
        bracketBal--;
        end--;
        continue;
      }
      if (ch === '}' && braceBal > 0) {
        braceBal--;
        end--;
        continue;
      }
    }
    break;
  }
  return { url: raw.slice(0, end), trailing: raw.slice(end) };
}

/**
 * Matches all `(` / `)` pairs within the maximal non-whitespace run containing `openParenIdx`
 * in a single O(runLen) pass so repeated unclosed `[a](` prefixes resolve in O(1).
 *
 * Encoded value in `cache.parenMatch`:
 * - `>= 0`: matching closing `)` index within the run.
 * - `<= -2`: reached whitespace at `runEnd = -val - 2` with balanced inner parens (eligible for title).
 * - `-1`: unmatched before EOF or unbalanced inner `(` before whitespace.
 */
function lookupUnbracketedLinkParen(
  src: string,
  openParenIdx: number,
  cache?: InlineScanCache,
): number {
  if (cache) {
    const cached = cache.parenMatch.get(openParenIdx);
    if (cached !== undefined) return cached;
    let runStart = openParenIdx;
    while (runStart > 0 && !isWhitespace(src[runStart - 1])) runStart--;
    const stack: number[] = [];
    let j = runStart;
    while (j < src.length && !isWhitespace(src[j])) {
      const ch = src[j];
      if (ch === '(') {
        stack.push(j);
      } else if (ch === ')') {
        const open = stack.pop();
        if (open !== undefined) cache.parenMatch.set(open, j);
      }
      j++;
    }
    const runEnd = j;
    for (let s = 0; s < stack.length; s++) {
      const open = stack[s];
      if (open === undefined) continue;
      const val = s === stack.length - 1 && runEnd < src.length ? -(runEnd + 2) : -1;
      cache.parenMatch.set(open, val);
    }
    return cache.parenMatch.get(openParenIdx) ?? -1;
  }
  let depth = 0;
  let j = openParenIdx + 1;
  while (j < src.length && !isWhitespace(src[j])) {
    const ch = src[j];
    if (ch === '(') {
      depth++;
    } else if (ch === ')') {
      if (depth === 0) return j;
      depth--;
    }
    j++;
  }
  return depth === 0 && j < src.length ? -(j + 2) : -1;
}

export function parseLinkDestination(
  src: string,
  openParenIdx: number,
  allowTitle: boolean,
  cache?: InlineScanCache,
): ParsedSpan | null {
  const pos = openParenIdx + 1;
  if (pos >= src.length) return null;
  let rawUrl = '';
  let afterUrl = pos;
  if (src[pos] === '<') {
    let j = pos + 1;
    while (j < src.length) {
      const ch = src[j];
      if (ch === '<' || ch === '\r' || ch === '\n') return null;
      if (ch === '>') break;
      j++;
    }
    if (j >= src.length || j === pos + 1) return null;
    rawUrl = src.slice(pos, j + 1);
    afterUrl = j + 1;
  } else {
    const matched = lookupUnbracketedLinkParen(src, openParenIdx, cache);
    if (matched >= 0) {
      if (matched === pos) return null;
      return { text: src.slice(pos, matched), endExclusive: matched + 1 };
    }
    if (!allowTitle || matched === -1) return null;
    const runEnd = -matched - 2;
    if (runEnd <= pos) return null;
    rawUrl = src.slice(pos, runEnd);
    afterUrl = runEnd;
  }
  if (src[afterUrl] === ')') return { text: rawUrl, endExclusive: afterUrl + 1 };
  if (allowTitle) {
    let k = afterUrl;
    while (k < src.length && isWhitespace(src[k])) k++;
    if (k > afterUrl && src[k] === '"') {
      const closeQ = src.indexOf('"', k + 1);
      if (closeQ !== -1 && src[closeQ + 1] === ')') {
        return { text: rawUrl, endExclusive: closeQ + 2 };
      }
    }
  }
  return null;
}

export function parseAngleAutoLink(src: string, start: number): ParsedSpan | null {
  if (src[start] !== '<' || httpSchemeLength(src, start + 1) === 0) return null;
  let j = start + 1;
  while (j < src.length && isBareUrlChar(src, j)) {
    j++;
  }
  if (src[j] !== '>') return null;
  const safe = safeAutoLinkHttpUrl(src.slice(start + 1, j));
  return safe ? { text: safe, endExclusive: j + 1 } : null;
}

export function parseBareAutoLink(
  src: string,
  start: number,
  cache?: InlineScanCache,
): ParsedSpan | null {
  if (start > 0 && !BARE_URL_PREFIX_CHARS.includes(src[start - 1] ?? '')) return null;
  const schemeLen = httpSchemeLength(src, start);
  if (schemeLen === 0) return null;
  let scanEnd: number;
  let lastNonTrim: number;
  if (cache && start >= cache.bareUrlRunStart && start < cache.bareUrlRunEnd) {
    scanEnd = cache.bareUrlRunEnd;
    lastNonTrim = cache.bareUrlRunLastNonTrim;
  } else {
    let scan = start;
    let nonTrim = start - 1;
    while (scan < src.length && isBareUrlChar(src, scan)) {
      if (!BARE_URL_TRIM_CANDIDATE_CHARS.includes(src[scan] ?? '')) nonTrim = scan;
      scan++;
    }
    scanEnd = scan;
    lastNonTrim = nonTrim;
    if (cache) {
      cache.bareUrlRunStart = start;
      cache.bareUrlRunEnd = scanEnd;
      cache.bareUrlRunLastNonTrim = lastNonTrim;
    }
  }
  const schemeEnd = start + schemeLen;
  let authDelim = schemeEnd;
  while (authDelim < scanEnd) {
    const ch = src[authDelim];
    if (ch === '/' || ch === '?' || ch === '#') break;
    authDelim++;
  }
  if (
    authDelim < scanEnd &&
    (src[authDelim] === '/' || src[authDelim] === '#' || lastNonTrim > authDelim)
  ) {
    if (!isValidHttpAuthority(src.slice(schemeEnd, authDelim))) return null;
  }
  const { url } = splitBareUrlCandidate(src.slice(start, scanEnd));
  const safe = safeAutoLinkHttpUrl(url);
  return safe ? { text: safe, endExclusive: start + url.length } : null;
}
