/** Host-backed semantic syntax highlighting, span HTML rendering, and code/SVG card hydration. */
import { authHeaders } from '@rs/api';
import { classifyDiffLineRoles } from '@rs/diff_parse';
import { escapeHtml, getBasePrefix, isRecord } from '@rs/dom';
import {
  addHighlightWaiter,
  createHighlightInFlightEntry,
  deleteHighlightError,
  deleteHighlightInFlightIfSame,
  getCachedHostHighlight,
  getHighlightErrorEntry,
  getHighlightInFlight,
  HL_ERROR_TTL_MS,
  HL_FETCH_TIMEOUT_MS,
  HL_MAX_CLIENT_BYTES,
  HL_TRANSIENT_ERROR_TTL_MS,
  isHighlightEntryAlive,
  makeHighlightCacheKey,
  putHighlightError,
  putHostHighlightCache,
  scheduleHighlightFetch,
  setHighlightInFlight,
} from '@rs/highlight_cache';
import type { SemanticHighlight } from '@rs/types';

export {
  getCachedHostHighlight,
  HL_CACHE_MAX_BYTES,
  HL_CACHE_MAX_ENTRIES,
  HL_ERROR_CACHE_MAX,
  HL_ERROR_CACHE_MAX_BYTES,
  HL_ERROR_TTL_MS,
  HL_FETCH_TIMEOUT_MS,
  HL_MAX_CLIENT_BYTES,
  HL_MAX_CONCURRENT,
  HL_MAX_QUEUE,
  HL_TRANSIENT_ERROR_TTL_MS,
  makeHighlightCacheKey,
  resetHighlightCachesForTest,
} from '@rs/highlight_cache';

export const SEMANTIC_TOKEN_CLASSES: Readonly<Record<number, string>> = Object.freeze({
  1: 'hl-kw',
  2: 'hl-type',
  3: 'hl-str',
  4: 'hl-cmt',
  5: 'hl-num',
  6: 'hl-ann',
  7: 'hl-prop',
  8: 'hl-fn',
  9: 'hl-op',
  10: 'hl-diff-add',
  11: 'hl-diff-del',
  12: 'hl-diff-hunk',
  13: 'hl-diff-meta',
});

export interface HostHighlightRequest {
  code: string;
  language?: string;
  path?: string;
  isDiff?: boolean;
  isAlive?: (() => boolean) | null;
}

export interface HighlightableCodeCardElement extends HTMLElement {
  _rsHlKey?: string;
  _rsHlReqKey?: string;
}

export interface HighlightableSvgCardElement extends HTMLElement {
  _rsSvgSrcHlKey?: string;
}

function isSemanticHighlight(val: unknown): val is SemanticHighlight {
  return isRecord(val) && Array.isArray(val.lines);
}

function isCodeCardElement(node: unknown): node is HighlightableCodeCardElement {
  return isRecord(node) &&
    isRecord(node.classList) &&
    typeof node.classList.contains === 'function' &&
    Boolean(node.classList.contains('rs-code-card'));
}

export function renderSemanticLineHtml(
  line: string,
  spans: readonly (readonly number[])[] | null | undefined,
  shiftUtf16 = 0,
): string {
  const text = String(line || '');
  if (!Array.isArray(spans) || !spans.length || !text.length) {
    return escapeHtml(text);
  }
  const n = text.length;
  let out = '';
  let cursor = 0;
  for (let i = 0; i < spans.length; i++) {
    const sp = spans[i];
    if (!Array.isArray(sp) || sp.length < 3) continue;
    const rawStart = Number(sp[0]);
    const rawLen = Number(sp[1]);
    const kind = Number(sp[2]);
    if (!Number.isFinite(rawStart) || !Number.isFinite(rawLen) || rawLen <= 0) continue;
    const adjStart = rawStart - shiftUtf16;
    const adjEnd = adjStart + rawLen;
    if (adjEnd <= 0 || adjStart >= n) continue;
    const s = Math.max(cursor, Math.max(0, Math.floor(adjStart)));
    const e = Math.min(n, Math.floor(adjEnd));
    if (e <= s) continue;
    if (s > cursor) out += escapeHtml(text.slice(cursor, s));
    const cls = Object.prototype.hasOwnProperty.call(SEMANTIC_TOKEN_CLASSES, kind)
      ? (SEMANTIC_TOKEN_CLASSES[kind] ?? '')
      : '';
    const seg = escapeHtml(text.slice(s, e));
    out += cls ? `<span class="${cls}">${seg}</span>` : seg;
    cursor = e;
  }
  if (cursor < n) out += escapeHtml(text.slice(cursor));
  return out;
}

export function renderSemanticBlockHtml(
  text: string,
  highlight: SemanticHighlight | null | undefined,
  isDiff = false,
): string {
  const rawLines = String(text || '').split('\n').map((
    l,
  ) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const hlLines = highlight && Array.isArray(highlight.lines) ? highlight.lines : null;
  if (isDiff) {
    const roles = classifyDiffLineRoles(rawLines);
    return rawLines.map((line, idx) => {
      const role = roles[idx];
      const cls = role === 'add' || role === 'del' || role === 'hunk' ? role : '';
      const spans = hlLines && idx < hlLines.length ? (hlLines[idx] ?? null) : null;
      const rendered = spans
        ? renderSemanticLineHtml(line || ' ', spans, 0)
        : escapeHtml(line || ' ');
      return `<span class="rs-diff-line ${cls}">${rendered}</span>`;
    }).join('');
  }
  return rawLines.map((line, idx) => {
    const spans = hlLines && idx < hlLines.length ? (hlLines[idx] ?? null) : null;
    return spans ? renderSemanticLineHtml(line, spans, 0) : escapeHtml(line);
  }).join('\n');
}

function runHighlightFetch(
  key: string,
  src: string,
  language: string,
  path: string,
  isDiff: boolean,
): Promise<SemanticHighlight | null> {
  const prefix = getBasePrefix();
  const headers: Record<string, string> = {
    ...authHeaders(),
    'Content-Type': 'application/json',
  };
  const body = JSON.stringify({
    code: src,
    language: language || null,
    path: path || null,
    is_diff: Boolean(isDiff),
  });
  const hasTimeout = typeof setTimeout === 'function' && typeof clearTimeout === 'function';
  const controller = hasTimeout && typeof AbortController === 'function'
    ? new AbortController()
    : null;
  const fetchOpts: RequestInit = controller
    ? { method: 'POST', headers, body, signal: controller.signal }
    : { method: 'POST', headers, body };
  let timer: ReturnType<typeof setTimeout> | null = null;
  let timedOut = false;
  const clearTimer = (): void => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };
  let reqPromise: Promise<SemanticHighlight | null>;
  try {
    reqPromise = Promise.resolve(fetch(`${prefix}/api/highlight`, fetchOpts)).then(
      async (res): Promise<SemanticHighlight | null> => {
        if (timedOut) return null;
        if (!res.ok) {
          const isTransient = res.status === 503 || res.status === 429;
          putHighlightError(key, isTransient ? HL_TRANSIENT_ERROR_TTL_MS : HL_ERROR_TTL_MS);
          return null;
        }
        const data: unknown = await res.json();
        if (timedOut) return null;
        if (!isSemanticHighlight(data)) {
          putHighlightError(key, HL_ERROR_TTL_MS);
          return null;
        }
        deleteHighlightError(key);
        putHostHighlightCache(key, data);
        return data;
      },
    );
  } catch (err) {
    clearTimer();
    return Promise.reject(err);
  }
  if (!hasTimeout) return reqPromise;
  const timeoutPromise = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => {
      timedOut = true;
      if (controller) {
        try {
          controller.abort();
        } catch {
          /* ignore abort error */
        }
      }
      reject(new Error('highlight fetch timeout'));
    }, HL_FETCH_TIMEOUT_MS);
  });
  reqPromise.catch(() => {});
  return Promise.race([reqPromise, timeoutPromise]).finally(clearTimer);
}

export function requestHostHighlight({
  code,
  language = '',
  path = '',
  isDiff = false,
  isAlive = null,
}: HostHighlightRequest): Promise<SemanticHighlight | null> {
  const src = String(code || '');
  if (!src || src.length > HL_MAX_CLIENT_BYTES || typeof fetch !== 'function') {
    return Promise.resolve(null);
  }
  const key = makeHighlightCacheKey(src, language, path, isDiff);
  const cached = getCachedHostHighlight(src, language, path, isDiff);
  if (cached) return Promise.resolve(cached);
  const failed = getHighlightErrorEntry(key);
  if (failed) {
    const ttl = Number.isFinite(failed.ttl) ? failed.ttl : HL_ERROR_TTL_MS;
    if (Date.now() - failed.ts < ttl) {
      return Promise.resolve(null);
    }
    deleteHighlightError(key);
  }
  const existing = getHighlightInFlight(key);
  if (existing) {
    addHighlightWaiter(existing, isAlive);
    return existing.promise ?? Promise.resolve(null);
  }

  const entry = createHighlightInFlightEntry();
  addHighlightWaiter(entry, isAlive);
  const scheduled = scheduleHighlightFetch(
    () => runHighlightFetch(key, src, language, path, isDiff),
    {
      shouldRun: () => isHighlightEntryAlive(entry),
      onCancel: () => deleteHighlightInFlightIfSame(key, entry),
    },
  );
  if (!scheduled) return Promise.resolve(null);
  const promise = scheduled
    .catch(() => {
      putHighlightError(key, HL_TRANSIENT_ERROR_TTL_MS);
      return null;
    })
    .finally(() => {
      deleteHighlightInFlightIfSame(key, entry);
    });
  entry.promise = promise;
  setHighlightInFlight(key, entry);
  return promise;
}

export function applyHighlightToCodeCard(
  card: HighlightableCodeCardElement | null | undefined,
  code: string,
  isDiff: boolean,
  hl: SemanticHighlight | null | undefined,
): void {
  if (!card || !hl) return;
  const pre = card.querySelector<HTMLElement>('pre');
  if (!pre) return;
  if (isDiff) {
    pre.innerHTML = renderSemanticBlockHtml(code, hl, true);
  } else {
    const codeEl = pre.querySelector<HTMLElement>('code') || pre;
    codeEl.innerHTML = renderSemanticBlockHtml(code, hl, false);
  }
  const hdrSpan = card.querySelector<HTMLElement>('.rs-code-hdr > span');
  if (hdrSpan && hl.language && hl.language !== 'Plain Text' && hl.language !== 'Code') {
    const curLabel = (hdrSpan.textContent || '').trim().toLowerCase();
    if (!curLabel || curLabel === 'code') {
      hdrSpan.textContent = hl.language.toLowerCase();
    }
  }
  card.dataset.hlPending = '0';
}

export function hydrateCodeCard(card: HighlightableCodeCardElement | null | undefined): void {
  if (!card || !card.classList || card.classList.contains('rs-svg-card')) return;
  if (card.dataset.hlPending !== '1' || card.dataset.hlComplete === '0') return;
  const copyBtn = card.querySelector<HTMLElement>('.rs-copy-code');
  if (!copyBtn) return;
  let code = '';
  try {
    code = decodeURIComponent(copyBtn.dataset.code || '');
  } catch {
    return;
  }
  if (!code || code.length > HL_MAX_CLIENT_BYTES) return;
  const lang = card.dataset.hlLang || '';
  const isDiff = card.dataset.hlDiff === '1';
  const key = makeHighlightCacheKey(code, lang, '', isDiff);
  if (card._rsHlKey === key && card.dataset.hlPending !== '1') return;
  const cached = getCachedHostHighlight(code, lang, '', isDiff);
  if (cached) {
    card._rsHlKey = key;
    applyHighlightToCodeCard(card, code, isDiff, cached);
    return;
  }
  if (card._rsHlReqKey === key) return;
  card._rsHlReqKey = key;
  requestHostHighlight({
    code,
    language: lang,
    isDiff,
    isAlive: () => Boolean(card && card.isConnected && card._rsHlReqKey === key),
  }).then((hl) => {
    if (card._rsHlReqKey !== key) return;
    if (!hl || !card.isConnected) {
      delete card._rsHlReqKey;
      return;
    }
    card._rsHlKey = key;
    applyHighlightToCodeCard(card, code, isDiff, hl);
  });
}

export function hydrateCodeCards(root: ParentNode | null | undefined): void {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (isCodeCardElement(root)) {
    hydrateCodeCard(root);
    return;
  }
  root.querySelectorAll<HighlightableCodeCardElement>('.rs-code-card[data-hl-pending="1"]')
    .forEach((card) => hydrateCodeCard(card));
}

export function hydrateSvgSourceCode(card: HighlightableSvgCardElement | null | undefined): void {
  if (!card || !card.classList || !card.classList.contains('rs-svg-card')) return;
  if (card.dataset.svgComplete !== '1') return;
  let source = '';
  try {
    source = decodeURIComponent(card.dataset.svgSource || '');
  } catch {
    return;
  }
  if (!source || source.length > HL_MAX_CLIENT_BYTES) return;
  const kind = (card.dataset.svgKind || '').toLowerCase();
  const lang = kind === 'svg' ? 'xml' : '';
  if (!lang) return;
  const key = makeHighlightCacheKey(source, lang, '', false);
  const cached = getCachedHostHighlight(source, lang, '', false);
  if (cached) {
    card._rsSvgSrcHlKey = key;
    const codeEl = card.querySelector<HTMLElement>('.rs-svg-source pre code');
    if (codeEl) codeEl.innerHTML = renderSemanticBlockHtml(source, cached, false);
    return;
  }
  if (card._rsSvgSrcHlKey === key) return;
  card._rsSvgSrcHlKey = key;
  requestHostHighlight({
    code: source,
    language: lang,
    isAlive: () => Boolean(card && card.isConnected && card._rsSvgSrcHlKey === key),
  }).then((hl) => {
    if (card._rsSvgSrcHlKey !== key) return;
    if (!hl || !card.isConnected) {
      delete card._rsSvgSrcHlKey;
      return;
    }
    const codeEl = card.querySelector<HTMLElement>('.rs-svg-source pre code');
    if (codeEl) codeEl.innerHTML = renderSemanticBlockHtml(source, hl, false);
  });
}
