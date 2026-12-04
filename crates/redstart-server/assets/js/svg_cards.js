const SVG_CACHE_MAX_ENTRIES = 64;
const SVG_CACHE_MAX_BYTES = 4 * 1024 * 1024;
const SVG_ERR_CACHE_MAX = 64;
const MAX_SVG_RESPONSE_BYTES = 256 * 1024;
const MAX_SVG_SOURCE_CHARS = 32 * 1024;

const svgDataCache = new Map();
let svgDataCacheBytes = 0;
const svgErrCache = new Set();
const svgInFlight = new Map();

function safeEncodeURIComponent(raw) {
  const s = String(raw || '');
  try {
    return encodeURIComponent(typeof s.toWellFormed === 'function' ? s.toWellFormed() : s);
  } catch {
    return encodeURIComponent(s.replace(/[\uD800-\uDFFF]/g, '\uFFFD'));
  }
}

function currentSvgTheme() {
  if (typeof document === 'undefined' || !document.documentElement) return 'dark';
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

function getSvgCacheEntry(key) {
  if (!svgDataCache.has(key)) return null;
  const val = svgDataCache.get(key);
  svgDataCache.delete(key);
  svgDataCache.set(key, val);
  return val;
}

function putSvgCacheEntry(key, dataUrl) {
  if (svgDataCache.has(key)) {
    svgDataCacheBytes -= svgDataCache.get(key).length;
    svgDataCache.delete(key);
  }
  if (dataUrl.length > SVG_CACHE_MAX_BYTES) return;
  while (svgDataCache.size >= SVG_CACHE_MAX_ENTRIES || svgDataCacheBytes + dataUrl.length > SVG_CACHE_MAX_BYTES) {
    const oldestKey = svgDataCache.keys().next().value;
    if (oldestKey === undefined) break;
    svgDataCacheBytes -= svgDataCache.get(oldestKey).length;
    svgDataCache.delete(oldestKey);
  }
  svgDataCache.set(key, dataUrl);
  svgDataCacheBytes += dataUrl.length;
}

function putSvgErrEntry(key) {
  if (svgErrCache.has(key)) return;
  if (svgErrCache.size >= SVG_ERR_CACHE_MAX) {
    const oldest = svgErrCache.values().next().value;
    if (oldest !== undefined) svgErrCache.delete(oldest);
  }
  svgErrCache.add(key);
}

function currentSvgMaxWidth() {
  if (typeof window === 'undefined') return 900;
  const tl = typeof document !== 'undefined' ? document.getElementById('rs-timeline') : null;
  const w = (tl && tl.clientWidth > 120 ? tl.clientWidth - 48 : window.innerWidth - 48);
  return Math.max(280, Math.min(1200, Math.round(w / 80) * 80));
}

function normalizeSvgKind(kind) {
  if (kind === 'math') return 'math';
  if (kind === 'svg') return 'svg';
  return 'mermaid';
}

function svgAltText(kind) {
  if (kind === 'math') return 'Rendered math equation';
  if (kind === 'svg') return 'Rendered SVG graphic';
  return 'Rendered Mermaid diagram';
}

async function requestRenderedSvg(kind, source, theme, maxWidth) {
  if (!source || source.length > MAX_SVG_SOURCE_CHARS) return null;
  const cleanKind = normalizeSvgKind(kind);
  const wHint = cleanKind === 'mermaid' ? (maxWidth || currentSvgMaxWidth()) : 0;
  const key = `${cleanKind}:${theme}:${wHint}:${source}`;
  const cached = getSvgCacheEntry(key);
  if (cached) return cached;
  if (svgErrCache.has(key)) return null;
  if (svgInFlight.has(key)) return svgInFlight.get(key);
  const promise = (async () => {
    try {
      const payload = { kind: cleanKind, source, theme };
      if (wHint > 0) payload.max_width = wHint;
      const res = await fetch(`${basePrefix}/api/render/svg`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...authHeaders() },
        body: JSON.stringify(payload),
      });
      if (!res.ok) {
        if (res.status === 422 || res.status === 413 || res.status === 400) putSvgErrEntry(key);
        return null;
      }
      const ct = (res.headers.get('Content-Type') || '').toLowerCase();
      if (!ct.startsWith('image/svg+xml')) {
        putSvgErrEntry(key);
        return null;
      }
      const rawText = await res.text();
      if (!rawText || rawText.length > MAX_SVG_RESPONSE_BYTES || !rawText.trimStart().startsWith('<svg')) {
        putSvgErrEntry(key);
        return null;
      }
      // Opaque data: URI guarantees null origin even if opened in a new tab and avoids Blob revocation leaks.
      const dataUrl = `data:image/svg+xml;charset=utf-8,${safeEncodeURIComponent(rawText)}`;
      putSvgCacheEntry(key, dataUrl);
      return dataUrl;
    } catch {
      return null;
    } finally {
      svgInFlight.delete(key);
    }
  })();
  svgInFlight.set(key, promise);
  return promise;
}

function renderSvgCardHtml(kind, source, isComplete = true) {
  const cleanKind = normalizeSvgKind(kind);
  const encoded = safeEncodeURIComponent(source || '');
  const alt = svgAltText(cleanKind);
  const copyIcon = typeof lucideSvg === 'function' ? lucideSvg('copy', 13) : '';
  const dlIcon = typeof lucideSvg === 'function' ? lucideSvg('imageDown', 13) : '';
  const codeIcon = typeof lucideSvg === 'function' ? lucideSvg('code', 13) : '';
  const codeBody = typeof highlightLine === 'function'
    ? String(source || '').split('\n').map(highlightLine).join('\n')
    : escapeHtml(source || '');
  return `<div class="rs-code-card rs-svg-card" data-svg-kind="${cleanKind}" data-svg-source="${encoded}" data-svg-complete="${isComplete ? '1' : '0'}">`
    + `<div class="rs-code-hdr"><span class="rs-svg-kind-lbl">${cleanKind}</span>`
    + `<span class="rs-svg-actions">`
    + `<button type="button" class="rs-mini-icon-btn rs-svg-dl" aria-label="Save image" title="Save as PNG (Shift+click for SVG)" hidden>${dlIcon}</button>`
    + `<button type="button" class="rs-mini-icon-btn rs-svg-toggle" aria-label="View source" title="View source" hidden>${codeIcon}</button>`
    + `<button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" aria-label="Copy source" title="Copy source">${copyIcon}</button>`
    + `</span></div>`
    + `<div class="rs-svg-stage" hidden><img class="rs-rendered-svg" alt="${alt}" loading="lazy"></div>`
    + `<div class="rs-svg-source"><pre><code>${codeBody}</code></pre></div>`
    + `</div>`;
}

function triggerSvgBlobDownload(blob, filename) {
  const objUrl = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = objUrl;
  a.download = filename;
  a.rel = 'noopener noreferrer';
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => {
    a.remove();
    try { URL.revokeObjectURL(objUrl); } catch {}
  }, 5000);
}

function downloadSvgCardImage(card, asRawSvg = false) {
  const img = card.querySelector('.rs-rendered-svg');
  if (!img || !img.src || !img.src.startsWith('data:image/svg+xml')) return false;
  const kind = normalizeSvgKind(card.dataset.svgKind);
  const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
  const comma = img.src.indexOf(',');
  const svgXml = comma >= 0 ? decodeURIComponent(img.src.slice(comma + 1)) : '';
  if (!svgXml) return false;
  if (asRawSvg) {
    triggerSvgBlobDownload(new Blob([svgXml], { type: 'image/svg+xml;charset=utf-8' }), `redstart-${kind}-${stamp}.svg`);
    return true;
  }
  const natW = img.naturalWidth || img.clientWidth || 480;
  const natH = img.naturalHeight || img.clientHeight || 240;
  const scale = 2;
  const pad = 16;
  const cw = Math.min(3200, Math.max(64, Math.ceil((natW + pad * 2) * scale)));
  const ch = Math.min(3200, Math.max(64, Math.ceil((natH + pad * 2) * scale)));
  const canvas = document.createElement('canvas');
  canvas.width = cw;
  canvas.height = ch;
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    triggerSvgBlobDownload(new Blob([svgXml], { type: 'image/svg+xml;charset=utf-8' }), `redstart-${kind}-${stamp}.svg`);
    return true;
  }
  ctx.fillStyle = currentSvgTheme() === 'light' ? '#ffffff' : '#0b1220';
  ctx.fillRect(0, 0, cw, ch);
  ctx.drawImage(img, pad * scale, pad * scale, cw - pad * 2 * scale, ch - pad * 2 * scale);
  canvas.toBlob((pngBlob) => {
    if (pngBlob) triggerSvgBlobDownload(pngBlob, `redstart-${kind}-${stamp}.png`);
    else triggerSvgBlobDownload(new Blob([svgXml], { type: 'image/svg+xml;charset=utf-8' }), `redstart-${kind}-${stamp}.svg`);
  }, 'image/png');
  return true;
}

function applySvgCardView(card) {
  const stage = card.querySelector('.rs-svg-stage');
  const srcWrap = card.querySelector('.rs-svg-source');
  const toggleBtn = card.querySelector('.rs-svg-toggle');
  const dlBtn = card.querySelector('.rs-svg-dl');
  const hasSvg = card.dataset.svgReady === '1';
  const showSource = !hasSvg || card.dataset.svgMode === 'source';
  if (stage) stage.hidden = showSource;
  if (srcWrap) srcWrap.hidden = !showSource;
  if (dlBtn) dlBtn.hidden = !hasSvg;
  if (toggleBtn) {
    toggleBtn.hidden = !hasSvg;
    const label = showSource ? 'View diagram' : 'View source';
    toggleBtn.title = label;
    toggleBtn.setAttribute('aria-label', label);
    if (typeof lucideSvg === 'function') {
      toggleBtn.innerHTML = lucideSvg(showSource ? 'image' : 'code', 13);
    }
  }
}

function hydrateSvgCard(card, forceRefresh = false) {
  if (!card || !card.classList || !card.classList.contains('rs-svg-card')) return;
  const toggleBtn = card.querySelector('.rs-svg-toggle');
  if (toggleBtn && !toggleBtn._rsWired) {
    toggleBtn._rsWired = true;
    toggleBtn.onclick = () => {
      card.dataset.svgMode = card.dataset.svgMode === 'source' ? 'diagram' : 'source';
      applySvgCardView(card);
    };
  }
  const dlBtn = card.querySelector('.rs-svg-dl');
  if (dlBtn && !dlBtn._rsWired) {
    dlBtn._rsWired = true;
    dlBtn.onclick = (ev) => {
      if (downloadSvgCardImage(card, Boolean(ev && ev.shiftKey)) && typeof lucideSvg === 'function') {
        dlBtn.innerHTML = lucideSvg('check', 13);
        setTimeout(() => { dlBtn.innerHTML = lucideSvg('imageDown', 13); }, 1200);
      }
    };
  }
  const img = card.querySelector('.rs-rendered-svg');
  if (img && !img._rsErrWired) {
    img._rsErrWired = true;
    img.onerror = () => {
      card.dataset.svgReady = '0';
      applySvgCardView(card);
    };
  }
  if (card.dataset.svgComplete !== '1') {
    delete card._rsSvgKey;
    card.dataset.svgReady = '0';
    applySvgCardView(card);
    return;
  }
  const kind = normalizeSvgKind(card.dataset.svgKind);
  let source = '';
  try { source = decodeURIComponent(card.dataset.svgSource || ''); } catch { source = ''; }
  if (!source.trim() || source.length > MAX_SVG_SOURCE_CHARS) return;
  const theme = currentSvgTheme();
  const maxWidth = kind === 'mermaid' ? currentSvgMaxWidth() : 0;
  const reqKey = `${kind}:${theme}:${maxWidth}:${source}`;
  if (!forceRefresh && card._rsSvgKey === reqKey) {
    applySvgCardView(card);
    return;
  }
  card._rsSvgKey = reqKey;
  requestRenderedSvg(kind, source, theme, maxWidth).then((dataUrl) => {
    if (!card.isConnected || card._rsSvgKey !== reqKey) return;
    const targetImg = card.querySelector('.rs-rendered-svg');
    if (dataUrl && targetImg) {
      targetImg.src = dataUrl;
      card.dataset.svgReady = '1';
    } else {
      card.dataset.svgReady = '0';
    }
    applySvgCardView(card);
  });
}

function hydrateSvgCards(root) {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (root.classList && root.classList.contains('rs-svg-card')) {
    hydrateSvgCard(root);
    return;
  }
  root.querySelectorAll('.rs-svg-card').forEach((card) => hydrateSvgCard(card));
}

function patchSvgCardInPlace(curCard, nextCard) {
  const curSrcPre = curCard.querySelector('.rs-svg-source pre');
  const nextSrcPre = nextCard.querySelector('.rs-svg-source pre');
  const curCopy = curCard.querySelector('.rs-copy-code');
  const nextCopy = nextCard.querySelector('.rs-copy-code');
  if (!curSrcPre || !nextSrcPre) return false;
  const nextKind = normalizeSvgKind(nextCard.dataset.svgKind);
  curCard.dataset.svgKind = nextKind;
  curCard.dataset.svgSource = nextCard.dataset.svgSource || '';
  curCard.dataset.svgComplete = nextCard.dataset.svgComplete || '0';
  const hdrSpan = curCard.querySelector('.rs-svg-kind-lbl');
  if (hdrSpan && hdrSpan.textContent !== nextKind) hdrSpan.textContent = nextKind;
  const img = curCard.querySelector('.rs-rendered-svg');
  if (img) img.alt = svgAltText(nextKind);
  if (curCopy && nextCopy) curCopy.dataset.code = nextCopy.dataset.code || '';
  if (curSrcPre.innerHTML !== nextSrcPre.innerHTML) curSrcPre.innerHTML = nextSrcPre.innerHTML;
  curCard._rsHtml = nextCard.outerHTML;
  hydrateSvgCard(curCard);
  return true;
}

function refreshAllSvgCardsForTheme() {
  if (typeof document === 'undefined') return;
  document.querySelectorAll('.rs-svg-card').forEach((card) => hydrateSvgCard(card, true));
}
