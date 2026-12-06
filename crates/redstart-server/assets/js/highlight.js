const SEMANTIC_TOKEN_CLASSES = Object.freeze({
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

const HL_CACHE_MAX_ENTRIES = 128;
const HL_CACHE_MAX_BYTES = 2 * 1024 * 1024;
const HL_ERROR_CACHE_MAX = 64;
const HL_ERROR_CACHE_MAX_BYTES = 512 * 1024;
const HL_ERROR_TTL_MS = 30_000;
const HL_TRANSIENT_ERROR_TTL_MS = 2_000;
const HL_MAX_CLIENT_BYTES = 256 * 1024;
const HL_MAX_CONCURRENT = 4;
const HL_MAX_QUEUE = 64;
const HL_FETCH_TIMEOUT_MS = 10_000;

const hlCache = new Map();
const hlInFlight = new Map();
const hlErrorCache = new Map();
const hlFetchQueue = [];
let hlCacheBytes = 0;
let hlErrorCacheBytes = 0;
let hlActiveFetches = 0;
let hlSyncEpoch = 0;
let hlEpochScheduled = false;

function currentHighlightEpoch() {
  if (!hlEpochScheduled) {
    hlEpochScheduled = true;
    Promise.resolve().then(() => {
      hlSyncEpoch += 1;
      hlEpochScheduled = false;
    });
  }
  return hlSyncEpoch;
}

function addHighlightWaiter(entry, isAlive) {
  if (!entry || entry.alwaysAlive) return;
  if (typeof isAlive !== 'function') {
    entry.alwaysAlive = true;
    return;
  }
  let initiallyAlive = false;
  try { initiallyAlive = Boolean(isAlive()); } catch { initiallyAlive = false; }
  entry.waiters.push({
    check: isAlive,
    seenAlive: initiallyAlive,
    epoch: initiallyAlive ? -1 : currentHighlightEpoch(),
  });
}

function isHighlightEntryAlive(entry) {
  if (!entry) return false;
  if (entry.alwaysAlive) return true;
  for (let i = 0; i < entry.waiters.length; i++) {
    const w = entry.waiters[i];
    let alive = false;
    try { alive = Boolean(w.check()); } catch { alive = false; }
    if (alive) {
      w.seenAlive = true;
      return true;
    }
    if (!w.seenAlive && w.epoch === hlSyncEpoch) {
      return true;
    }
  }
  return false;
}

function pruneDeadHighlightQueue() {
  if (hlFetchQueue.length === 0) return;
  let writeIdx = 0;
  for (let i = 0; i < hlFetchQueue.length; i++) {
    const item = hlFetchQueue[i];
    if (item.shouldRun && !item.shouldRun()) {
      item.cancel();
    } else {
      hlFetchQueue[writeIdx++] = item;
    }
  }
  hlFetchQueue.length = writeIdx;
}

function pumpHighlightQueue() {
  while (hlFetchQueue.length > 0 && hlActiveFetches < HL_MAX_CONCURRENT) {
    const next = hlFetchQueue.shift();
    if (!next) continue;
    if (next.shouldRun && !next.shouldRun()) {
      next.cancel();
      continue;
    }
    next.run();
  }
}

function scheduleHighlightFetch(task, options = {}) {
  const shouldRun = typeof options.shouldRun === 'function' ? options.shouldRun : null;
  const onCancel = typeof options.onCancel === 'function' ? options.onCancel : null;
  if (hlActiveFetches >= HL_MAX_CONCURRENT) {
    pruneDeadHighlightQueue();
    if (hlFetchQueue.length >= HL_MAX_QUEUE) {
      return null;
    }
  }
  return new Promise((resolve, reject) => {
    let settled = false;
    const cancel = () => {
      if (settled) return;
      settled = true;
      if (onCancel) onCancel();
      resolve(null);
    };
    const run = () => {
      if (settled) return;
      hlActiveFetches += 1;
      Promise.resolve()
        .then(() => {
          if (settled) return null;
          if (shouldRun && !shouldRun()) {
            settled = true;
            if (onCancel) onCancel();
            return null;
          }
          return task();
        })
        .then(
          (val) => { settled = true; resolve(val); },
          (err) => { settled = true; reject(err); },
        )
        .finally(() => {
          hlActiveFetches = Math.max(0, hlActiveFetches - 1);
          pumpHighlightQueue();
        });
    };
    if (hlActiveFetches < HL_MAX_CONCURRENT) {
      run();
    } else {
      hlFetchQueue.push({ run, cancel, shouldRun });
    }
  });
}

function deleteHighlightError(key) {
  const prev = hlErrorCache.get(key);
  if (!prev) return;
  hlErrorCache.delete(key);
  hlErrorCacheBytes = Math.max(0, hlErrorCacheBytes - prev.bytes);
}

function putHighlightError(key, ttlMs = HL_ERROR_TTL_MS) {
  const bytes = String(key || '').length * 2 + 64;
  if (bytes > HL_ERROR_CACHE_MAX_BYTES) return;
  deleteHighlightError(key);
  while (
    hlErrorCache.size >= HL_ERROR_CACHE_MAX ||
    (hlErrorCacheBytes + bytes > HL_ERROR_CACHE_MAX_BYTES && hlErrorCache.size > 0)
  ) {
    const oldestKey = hlErrorCache.keys().next().value;
    if (oldestKey === undefined) break;
    deleteHighlightError(oldestKey);
  }
  hlErrorCache.set(key, { ts: Date.now(), ttl: ttlMs, bytes });
  hlErrorCacheBytes += bytes;
}

function estimateHighlightBytes(key, hl) {
  let spans = 0;
  if (hl && Array.isArray(hl.lines)) {
    for (let i = 0; i < hl.lines.length; i++) {
      const row = hl.lines[i];
      if (Array.isArray(row)) spans += row.length;
    }
  }
  return String(key || '').length * 2 + spans * 24 + 128;
}

function makeHighlightCacheKey(code, language = '', path = '', isDiff = false) {
  return `${isDiff ? 1 : 0}\0${String(language || '').trim().toLowerCase()}\0${String(path || '').trim()}\0${String(code || '')}`;
}

function getCachedHostHighlight(code, language = '', path = '', isDiff = false) {
  const key = makeHighlightCacheKey(code, language, path, isDiff);
  const entry = hlCache.get(key);
  if (!entry) return null;
  // Refresh LRU recency.
  hlCache.delete(key);
  hlCache.set(key, entry);
  return entry.value;
}

function putHostHighlightCache(key, value) {
  const bytes = estimateHighlightBytes(key, value);
  if (bytes > HL_CACHE_MAX_BYTES) return;
  const existing = hlCache.get(key);
  if (existing) {
    hlCacheBytes = Math.max(0, hlCacheBytes - existing.bytes);
    hlCache.delete(key);
  }
  while (hlCache.size >= HL_CACHE_MAX_ENTRIES || (hlCacheBytes + bytes > HL_CACHE_MAX_BYTES && hlCache.size > 0)) {
    const oldestKey = hlCache.keys().next().value;
    const oldest = hlCache.get(oldestKey);
    hlCache.delete(oldestKey);
    if (oldest) hlCacheBytes = Math.max(0, hlCacheBytes - oldest.bytes);
  }
  hlCache.set(key, { value, bytes });
  hlCacheBytes += bytes;
}

function renderSemanticLineHtml(line, spans, shiftUtf16 = 0) {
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
      ? SEMANTIC_TOKEN_CLASSES[kind]
      : '';
    const seg = escapeHtml(text.slice(s, e));
    out += cls ? `<span class="${cls}">${seg}</span>` : seg;
    cursor = e;
  }
  if (cursor < n) out += escapeHtml(text.slice(cursor));
  return out;
}

function renderSemanticBlockHtml(text, highlight, isDiff = false) {
  const rawLines = String(text || '').split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const hlLines = highlight && Array.isArray(highlight.lines) ? highlight.lines : null;
  if (isDiff) {
    const roles = classifyDiffLineRoles(rawLines);
    return rawLines.map((line, idx) => {
      const role = roles[idx];
      const cls = (role === 'add' || role === 'del' || role === 'hunk') ? role : '';
      const spans = hlLines && idx < hlLines.length ? hlLines[idx] : null;
      const rendered = spans ? renderSemanticLineHtml(line || ' ', spans, 0) : escapeHtml(line || ' ');
      return `<span class="rs-diff-line ${cls}">${rendered}</span>`;
    }).join('');
  }
  return rawLines.map((line, idx) => {
    const spans = hlLines && idx < hlLines.length ? hlLines[idx] : null;
    return spans ? renderSemanticLineHtml(line, spans, 0) : escapeHtml(line);
  }).join('\n');
}

function runHighlightFetch(key, src, language, path, isDiff) {
  const prefix = typeof basePrefix === 'string' ? basePrefix : '';
  const headers = typeof authHeaders === 'function' ? authHeaders() : {};
  headers['Content-Type'] = 'application/json';
  const body = JSON.stringify({
    code: src,
    language: language || null,
    path: path || null,
    is_diff: Boolean(isDiff),
  });
  const hasTimeout = typeof setTimeout === 'function' && typeof clearTimeout === 'function';
  const controller = hasTimeout && typeof AbortController === 'function' ? new AbortController() : null;
  const fetchOpts = controller
    ? { method: 'POST', headers, body, signal: controller.signal }
    : { method: 'POST', headers, body };
  let timer = null;
  let timedOut = false;
  const clearTimer = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };
  let reqPromise;
  try {
    reqPromise = Promise.resolve(fetch(`${prefix}/api/highlight`, fetchOpts)).then(async (res) => {
      if (timedOut) return null;
      if (!res.ok) {
        const isTransient = res.status === 503 || res.status === 429;
        putHighlightError(key, isTransient ? HL_TRANSIENT_ERROR_TTL_MS : HL_ERROR_TTL_MS);
        return null;
      }
      const data = await res.json();
      if (timedOut) return null;
      if (!data || !Array.isArray(data.lines)) {
        putHighlightError(key, HL_ERROR_TTL_MS);
        return null;
      }
      deleteHighlightError(key);
      putHostHighlightCache(key, data);
      return data;
    });
  } catch (err) {
    clearTimer();
    return Promise.reject(err);
  }
  if (!hasTimeout) return reqPromise;
  const timeoutPromise = new Promise((_, reject) => {
    timer = setTimeout(() => {
      timedOut = true;
      if (controller) {
        try { controller.abort(); } catch {}
      }
      reject(new Error('highlight fetch timeout'));
    }, HL_FETCH_TIMEOUT_MS);
  });
  reqPromise.catch(() => {});
  return Promise.race([reqPromise, timeoutPromise]).finally(clearTimer);
}

function requestHostHighlight({ code, language = '', path = '', isDiff = false, isAlive = null }) {
  const src = String(code || '');
  if (!src || src.length > HL_MAX_CLIENT_BYTES || typeof fetch !== 'function') {
    return Promise.resolve(null);
  }
  const key = makeHighlightCacheKey(src, language, path, isDiff);
  const cached = getCachedHostHighlight(src, language, path, isDiff);
  if (cached) return Promise.resolve(cached);
  const failed = hlErrorCache.get(key);
  if (failed) {
    const ttl = Number.isFinite(failed.ttl) ? failed.ttl : HL_ERROR_TTL_MS;
    if ((Date.now() - failed.ts) < ttl) {
      return Promise.resolve(null);
    }
    deleteHighlightError(key);
  }
  const existing = hlInFlight.get(key);
  if (existing) {
    addHighlightWaiter(existing, isAlive);
    return existing.promise;
  }

  const entry = { promise: null, alwaysAlive: false, waiters: [] };
  addHighlightWaiter(entry, isAlive);
  const scheduled = scheduleHighlightFetch(() => runHighlightFetch(key, src, language, path, isDiff), {
    shouldRun: () => isHighlightEntryAlive(entry),
    onCancel: () => {
      if (hlInFlight.get(key) === entry) hlInFlight.delete(key);
    },
  });
  if (!scheduled) return Promise.resolve(null);
  const promise = scheduled
    .catch(() => {
      putHighlightError(key, HL_TRANSIENT_ERROR_TTL_MS);
      return null;
    })
    .finally(() => {
      if (hlInFlight.get(key) === entry) hlInFlight.delete(key);
    });
  entry.promise = promise;
  hlInFlight.set(key, entry);
  return promise;
}

function applyHighlightToCodeCard(card, code, isDiff, hl) {
  if (!card || !hl) return;
  const pre = card.querySelector('pre');
  if (!pre) return;
  if (isDiff) {
    pre.innerHTML = renderSemanticBlockHtml(code, hl, true);
  } else {
    const codeEl = pre.querySelector('code') || pre;
    codeEl.innerHTML = renderSemanticBlockHtml(code, hl, false);
  }
  const hdrSpan = card.querySelector('.rs-code-hdr > span');
  if (hdrSpan && hl.language && hl.language !== 'Plain Text' && hl.language !== 'Code') {
    const curLabel = (hdrSpan.textContent || '').trim().toLowerCase();
    if (!curLabel || curLabel === 'code') {
      hdrSpan.textContent = hl.language.toLowerCase();
    }
  }
  card.dataset.hlPending = '0';
}

function hydrateCodeCard(card) {
  if (!card || !card.classList || card.classList.contains('rs-svg-card')) return;
  if (card.dataset.hlPending !== '1' || card.dataset.hlComplete === '0') return;
  const copyBtn = card.querySelector('.rs-copy-code');
  if (!copyBtn) return;
  let code = '';
  try { code = decodeURIComponent(copyBtn.dataset.code || ''); } catch { return; }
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

function hydrateCodeCards(root) {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (root.classList && root.classList.contains('rs-code-card')) {
    hydrateCodeCard(root);
    return;
  }
  root.querySelectorAll('.rs-code-card[data-hl-pending="1"]').forEach((card) => hydrateCodeCard(card));
}

function hydrateSvgSourceCode(card) {
  if (!card || !card.classList || !card.classList.contains('rs-svg-card')) return;
  if (card.dataset.svgComplete !== '1') return;
  let source = '';
  try { source = decodeURIComponent(card.dataset.svgSource || ''); } catch { return; }
  if (!source || source.length > HL_MAX_CLIENT_BYTES) return;
  const kind = (card.dataset.svgKind || '').toLowerCase();
  const lang = kind === 'svg' ? 'xml' : '';
  if (!lang) return;
  const key = makeHighlightCacheKey(source, lang, '', false);
  const cached = getCachedHostHighlight(source, lang, '', false);
  if (cached) {
    card._rsSvgSrcHlKey = key;
    const codeEl = card.querySelector('.rs-svg-source pre code');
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
    const codeEl = card.querySelector('.rs-svg-source pre code');
    if (codeEl) codeEl.innerHTML = renderSemanticBlockHtml(source, hl, false);
  });
}
