const SVG_CACHE_MAX_ENTRIES = 64;
const SVG_CACHE_MAX_BYTES = 4 * 1024 * 1024;
const SVG_ERR_CACHE_MAX = 64;
const MAX_SVG_RESPONSE_BYTES = 256 * 1024;
const MAX_RASTER_EXPORT_BYTES = 8 * 1024 * 1024;
const MAX_SVG_SOURCE_CHARS = 32 * 1024;

const SVG_EXPORT_FORMATS = [
  { format: 'webp', ext: 'webp', mime: 'image/webp', label: 'WebP', transparentHint: 'Lossless · Transparent', solidHint: 'Lossless · Solid backdrop', icon: 'image', supportsAlpha: true },
  { format: 'png', ext: 'png', mime: 'image/png', label: 'PNG', transparentHint: 'Universal · Transparent', solidHint: 'Universal · Solid backdrop', icon: 'image', supportsAlpha: true },
  { format: 'jpg', ext: 'jpg', mime: 'image/jpeg', label: 'JPG', transparentHint: 'Compact · Theme backdrop', solidHint: 'Compact · Theme backdrop', icon: 'image', supportsAlpha: false },
  { format: 'svg', ext: 'svg', mime: 'image/svg+xml', label: 'SVG', transparentHint: 'Vector · Transparent', solidHint: 'Vector · Solid backdrop', icon: 'fileCode', supportsAlpha: true },
];

const svgDataCache = new Map();
let svgDataCacheBytes = 0;
const svgErrCache = new Set();
const svgInFlight = new Map();
let activeSvgExportMenu = null;
let svgExportSolidBackdrop = false;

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
  const codeBody = escapeHtml(source || '');
  return `<div class="rs-code-card rs-svg-card" data-svg-kind="${cleanKind}" data-svg-source="${encoded}" data-svg-complete="${isComplete ? '1' : '0'}">`
    + `<div class="rs-code-hdr"><span class="rs-svg-kind-lbl">${cleanKind}</span>`
    + `<span class="rs-svg-actions">`
    + `<button type="button" class="rs-mini-icon-btn rs-svg-dl" aria-label="Export diagram" aria-haspopup="menu" aria-expanded="false" title="Export diagram (WebP, PNG, JPG, SVG)" hidden>${dlIcon}</button>`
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

function closeSvgExportMenu(restoreFocus = false) {
  const cur = activeSvgExportMenu;
  if (!cur) return;
  activeSvgExportMenu = null;
  if (cur.btn) {
    cur.btn.setAttribute('aria-expanded', 'false');
    if (restoreFocus && cur.btn.isConnected !== false && typeof cur.btn.focus === 'function') {
      try { cur.btn.focus(); } catch {}
    }
  }
  if (cur.hostDialog && cur.onDialogClose && typeof cur.hostDialog.removeEventListener === 'function') {
    cur.hostDialog.removeEventListener('close', cur.onDialogClose);
  }
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', cur.onDocPointer, true);
    document.removeEventListener('keydown', cur.onDocKey, true);
    document.removeEventListener('scroll', cur.onViewportChange, true);
  }
  if (typeof window !== 'undefined') {
    window.removeEventListener('resize', cur.onViewportChange);
  }
  if (cur.el && typeof cur.el.remove === 'function') cur.el.remove();
}

async function exportSvgCardFromHost(card, format, solidBackdrop = false) {
  const spec = SVG_EXPORT_FORMATS.find((f) => f.format === format);
  if (!spec || !card) return false;
  const kind = normalizeSvgKind(card.dataset.svgKind);
  let source = '';
  try { source = decodeURIComponent(card.dataset.svgSource || ''); } catch { source = ''; }
  if (!source.trim() || source.length > MAX_SVG_SOURCE_CHARS) return false;
  const theme = currentSvgTheme();
  const maxWidth = kind === 'mermaid' ? currentSvgMaxWidth() : 0;
  const background = (!spec.supportsAlpha || solidBackdrop) ? 'theme' : 'transparent';
  const payload = { kind, source, theme, format: spec.format, background, scale: 2, padding: 16 };
  if (maxWidth > 0) payload.max_width = maxWidth;
  try {
    const res = await fetch(`${basePrefix}/api/render/svg`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(payload),
    });
    if (!res.ok) return false;
    const ct = (res.headers.get('Content-Type') || '').toLowerCase();
    if (!ct.startsWith(spec.mime)) return false;
    const blob = await res.blob();
    const maxBytes = spec.format === 'svg' ? MAX_SVG_RESPONSE_BYTES : MAX_RASTER_EXPORT_BYTES;
    if (!blob || blob.size === 0 || blob.size > maxBytes) return false;
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
    triggerSvgBlobDownload(blob, `redstart-${kind}-${stamp}.${spec.ext}`);
    return true;
  } catch {
    return false;
  }
}

function renderSvgExportMenuMarkup(solidBackdrop) {
  const rows = SVG_EXPORT_FORMATS.map((spec) => {
    const icon = typeof lucideSvg === 'function' ? lucideSvg(spec.icon, 14) : '';
    const hint = solidBackdrop ? spec.solidHint : spec.transparentHint;
    return `<button type="button" class="rs-svg-export-item" role="menuitem" data-export-format="${spec.format}">`
      + `<span class="rs-svg-export-ic">${icon}</span>`
      + `<span class="rs-svg-export-txt"><span class="rs-svg-export-lbl">${spec.label}</span>`
      + `<span class="rs-svg-export-hint">${hint}</span></span></button>`;
  }).join('');
  const checkIcon = typeof lucideSvg === 'function' ? lucideSvg(solidBackdrop ? 'check' : 'square', 13) : '';
  return `<div class="rs-svg-export-list">${rows}</div>`
    + `<div class="rs-svg-export-sep" role="separator"></div>`
    + `<button type="button" class="rs-svg-export-bg" role="menuitemcheckbox" aria-checked="${solidBackdrop ? 'true' : 'false'}">`
    + `<span class="rs-svg-export-ic">${checkIcon}</span>`
    + `<span class="rs-svg-export-lbl">Solid theme backdrop</span></button>`;
}

function getSvgExportMenuItems(menu) {
  if (!menu || typeof menu.querySelectorAll !== 'function') return [];
  return Array.from(menu.querySelectorAll('[role="menuitem"], [role="menuitemcheckbox"]'));
}

function positionSvgExportMenu(menu, anchorBtn) {
  if (!menu || !anchorBtn || typeof anchorBtn.getBoundingClientRect !== 'function') return;
  const rect = anchorBtn.getBoundingClientRect();
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1024;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 768;
  const mw = menu.offsetWidth || 216;
  const mh = Math.min(menu.offsetHeight || 228, Math.max(64, vh - 16));
  const left = Math.max(8, Math.min(vw - mw - 8, rect.right - mw));
  const belowTop = rect.bottom + 6;
  const top = (belowTop + mh <= vh - 8) ? belowTop : Math.max(8, rect.top - mh - 6);
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(top)}px`;
}

function openSvgExportMenu(card, dlBtn) {
  if (activeSvgExportMenu && activeSvgExportMenu.btn === dlBtn) {
    closeSvgExportMenu(false);
    return;
  }
  closeSvgExportMenu(false);
  if (!card || !dlBtn || card.isConnected === false || dlBtn.isConnected === false) return;
  if (typeof document === 'undefined' || !document.body) return;
  const menu = document.createElement('div');
  menu.className = 'rs-svg-export-menu';
  menu.setAttribute('role', 'menu');
  menu.setAttribute('aria-label', 'Export diagram format');
  menu.innerHTML = renderSvgExportMenuMarkup(svgExportSolidBackdrop);
  const hostDialog = typeof dlBtn.closest === 'function' ? dlBtn.closest('dialog[open]') : null;
  const host = hostDialog || document.body;
  host.appendChild(menu);
  positionSvgExportMenu(menu, dlBtn);
  dlBtn.setAttribute('aria-expanded', 'true');
  const firstItem = getSvgExportMenuItems(menu)[0];
  if (firstItem && typeof firstItem.focus === 'function') {
    try { firstItem.focus(); } catch {}
  }

  const onDocPointer = (ev) => {
    const t = ev && ev.target;
    if (t && (menu.contains(t) || dlBtn.contains(t))) return;
    closeSvgExportMenu(false);
  };
  const onDocKey = (ev) => {
    if (!ev) return;
    if (ev.key === 'Escape') {
      ev.preventDefault();
      closeSvgExportMenu(true);
      return;
    }
    if (ev.key === 'Tab') {
      closeSvgExportMenu(false);
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(ev.key)) return;
    const items = getSvgExportMenuItems(menu);
    if (!items.length) return;
    ev.preventDefault();
    const curIdx = items.indexOf(document.activeElement);
    let nextIdx = 0;
    if (ev.key === 'ArrowDown') nextIdx = curIdx >= 0 ? (curIdx + 1) % items.length : 0;
    else if (ev.key === 'ArrowUp') nextIdx = curIdx >= 0 ? (curIdx - 1 + items.length) % items.length : items.length - 1;
    else if (ev.key === 'End') nextIdx = items.length - 1;
    if (items[nextIdx] && typeof items[nextIdx].focus === 'function') {
      try { items[nextIdx].focus(); } catch {}
    }
  };
  const onViewportChange = (ev) => {
    if (ev && ev.type === 'scroll' && ev.target && typeof menu.contains === 'function' && menu.contains(ev.target)) {
      return;
    }
    closeSvgExportMenu(false);
  };
  const onDialogClose = () => closeSvgExportMenu(false);

  menu.onclick = async (ev) => {
    const target = ev && ev.target;
    if (!target || typeof target.closest !== 'function') return;
    const bgBtn = target.closest('.rs-svg-export-bg');
    if (bgBtn) {
      svgExportSolidBackdrop = !svgExportSolidBackdrop;
      menu.innerHTML = renderSvgExportMenuMarkup(svgExportSolidBackdrop);
      positionSvgExportMenu(menu, dlBtn);
      const nextBg = typeof menu.querySelector === 'function' ? menu.querySelector('.rs-svg-export-bg') : null;
      if (nextBg && typeof nextBg.focus === 'function') {
        try { nextBg.focus(); } catch {}
      }
      return;
    }
    const itemBtn = target.closest('.rs-svg-export-item');
    if (!itemBtn) return;
    const format = itemBtn.dataset.exportFormat;
    const shouldRestoreFocus = (ev && ev.detail === 0)
      || Boolean(document.activeElement && typeof menu.contains === 'function' && menu.contains(document.activeElement));
    closeSvgExportMenu(false);
    if (!format || dlBtn.disabled || card.isConnected === false) {
      if (shouldRestoreFocus && dlBtn.isConnected !== false && typeof dlBtn.focus === 'function') {
        try { dlBtn.focus(); } catch {}
      }
      return;
    }
    dlBtn.disabled = true;
    let ok = false;
    try {
      ok = await exportSvgCardFromHost(card, format, svgExportSolidBackdrop);
    } finally {
      dlBtn.disabled = false;
      if (shouldRestoreFocus && dlBtn.isConnected !== false && typeof dlBtn.focus === 'function') {
        try { dlBtn.focus(); } catch {}
      }
    }
    if (typeof lucideSvg === 'function' && dlBtn.isConnected !== false) {
      dlBtn.innerHTML = lucideSvg(ok ? 'check' : 'alertTriangle', 13);
      setTimeout(() => {
        if (dlBtn.isConnected) dlBtn.innerHTML = lucideSvg('imageDown', 13);
      }, 1400);
    }
  };

  activeSvgExportMenu = {
    el: menu, btn: dlBtn, card, hostDialog, onDialogClose, onDocPointer, onDocKey, onViewportChange,
  };
  if (hostDialog && typeof hostDialog.addEventListener === 'function') {
    hostDialog.addEventListener('close', onDialogClose);
  }
  document.addEventListener('pointerdown', onDocPointer, true);
  document.addEventListener('keydown', onDocKey, true);
  document.addEventListener('scroll', onViewportChange, true);
  if (typeof window !== 'undefined') window.addEventListener('resize', onViewportChange);
}

function applySvgCardView(card) {
  const stage = card.querySelector('.rs-svg-stage');
  const srcWrap = card.querySelector('.rs-svg-source');
  const toggleBtn = card.querySelector('.rs-svg-toggle');
  const dlBtn = card.querySelector('.rs-svg-dl');
  const hasSvg = card.dataset.svgReady === '1';
  const showSource = !hasSvg || card.dataset.svgMode === 'source';
  if (!hasSvg && activeSvgExportMenu && activeSvgExportMenu.card === card) {
    closeSvgExportMenu(false);
  }
  if (stage) stage.hidden = showSource;
  if (srcWrap) srcWrap.hidden = !showSource;
  if (showSource && card.dataset.svgComplete === '1' && typeof hydrateSvgSourceCode === 'function') {
    hydrateSvgSourceCode(card);
  }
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
      if (ev && typeof ev.stopPropagation === 'function') ev.stopPropagation();
      openSvgExportMenu(card, dlBtn);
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
  const nextSource = nextCard.dataset.svgSource || '';
  const sourceChanged = curCard.dataset.svgSource !== nextSource || curCard.dataset.svgKind !== nextKind;
  curCard.dataset.svgKind = nextKind;
  curCard.dataset.svgSource = nextSource;
  curCard.dataset.svgComplete = nextCard.dataset.svgComplete || '0';
  const hdrSpan = curCard.querySelector('.rs-svg-kind-lbl');
  if (hdrSpan && hdrSpan.textContent !== nextKind) hdrSpan.textContent = nextKind;
  const img = curCard.querySelector('.rs-rendered-svg');
  if (img) img.alt = svgAltText(nextKind);
  if (curCopy && nextCopy) curCopy.dataset.code = nextCopy.dataset.code || '';
  if (sourceChanged) {
    delete curCard._rsSvgSrcHlKey;
    if (curSrcPre.innerHTML !== nextSrcPre.innerHTML) curSrcPre.innerHTML = nextSrcPre.innerHTML;
  }
  curCard._rsHtml = nextCard.outerHTML;
  hydrateSvgCard(curCard);
  return true;
}

function refreshAllSvgCardsForTheme() {
  closeSvgExportMenu(false);
  if (typeof document === 'undefined') return;
  document.querySelectorAll('.rs-svg-card').forEach((card) => hydrateSvgCard(card, true));
}
