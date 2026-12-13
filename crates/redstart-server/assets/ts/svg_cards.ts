/** Host-rendered SVG/Mermaid/math card caching, hydration, view toggling, and in-place patching. */
import { authHeaders } from '@rs/api';
import { escapeHtml, getBasePrefix, isRecord, lucideSvg } from '@rs/dom';
import { hydrateSvgSourceCode } from '@rs/highlight';
import { appHooks } from '@rs/state';
import {
  closeSvgExportMenu,
  closeSvgExportMenuForCard,
  currentSvgMaxWidth,
  currentSvgTheme,
  MAX_SVG_RESPONSE_BYTES,
  MAX_SVG_SOURCE_CHARS,
  normalizeSvgKind,
  openSvgExportMenu,
  resetSvgExportStateForTest,
  type SvgKind,
  type SvgTheme,
} from '@rs/svg_export';

export {
  closeSvgExportMenu,
  closeSvgExportMenuForCard,
  currentSvgMaxWidth,
  currentSvgTheme,
  exportSvgCardFromHost,
  MAX_RASTER_EXPORT_BYTES,
  MAX_SVG_RESPONSE_BYTES,
  MAX_SVG_SOURCE_CHARS,
  normalizeSvgKind,
  openSvgExportMenu,
  SVG_EXPORT_FORMATS,
  type SvgExportFormatId,
  type SvgExportFormatSpec,
  type SvgKind,
  type SvgTheme,
} from '@rs/svg_export';

export const SVG_CACHE_MAX_ENTRIES = 64;
export const SVG_CACHE_MAX_BYTES = 4 * 1024 * 1024;
export const SVG_ERR_CACHE_MAX = 64;

export interface SvgCardElement extends HTMLElement {
  _rsSvgKey?: string;
  _rsSvgSrcHlKey?: string;
  _rsHtml?: string;
}

interface SvgActionButtonElement extends HTMLButtonElement {
  _rsWired?: boolean;
}

interface SvgRenderedImageElement extends HTMLImageElement {
  _rsErrWired?: boolean;
}

interface SvgRenderPayload {
  kind: SvgKind;
  source: string;
  theme: SvgTheme;
  max_width?: number;
}

const svgDataCache = new Map<string, string>();
let svgDataCacheBytes = 0;
const svgErrCache = new Set<string>();
const svgInFlight = new Map<string, Promise<string | null>>();

function encodeSvgUriComponent(raw: unknown): string {
  const s = String(raw || '');
  try {
    return encodeURIComponent(typeof s.toWellFormed === 'function' ? s.toWellFormed() : s);
  } catch {
    return encodeURIComponent(s.replace(/[\uD800-\uDFFF]/g, '\uFFFD'));
  }
}

function getSvgCacheEntry(key: string): string | null {
  const val = svgDataCache.get(key);
  if (val === undefined) return null;
  svgDataCache.delete(key);
  svgDataCache.set(key, val);
  return val;
}

function putSvgCacheEntry(key: string, dataUrl: string): void {
  const existing = svgDataCache.get(key);
  if (existing !== undefined) {
    svgDataCacheBytes -= existing.length;
    svgDataCache.delete(key);
  }
  if (dataUrl.length > SVG_CACHE_MAX_BYTES) return;
  while (
    svgDataCache.size >= SVG_CACHE_MAX_ENTRIES ||
    svgDataCacheBytes + dataUrl.length > SVG_CACHE_MAX_BYTES
  ) {
    const oldestKey = svgDataCache.keys().next().value;
    if (oldestKey === undefined) break;
    const oldestVal = svgDataCache.get(oldestKey);
    if (oldestVal !== undefined) svgDataCacheBytes -= oldestVal.length;
    svgDataCache.delete(oldestKey);
  }
  svgDataCache.set(key, dataUrl);
  svgDataCacheBytes += dataUrl.length;
}

function putSvgErrEntry(key: string): void {
  if (svgErrCache.has(key)) return;
  if (svgErrCache.size >= SVG_ERR_CACHE_MAX) {
    const oldest = svgErrCache.values().next().value;
    if (oldest !== undefined) svgErrCache.delete(oldest);
  }
  svgErrCache.add(key);
}

function isSvgCardElement(node: unknown): node is SvgCardElement {
  return isRecord(node) &&
    isRecord(node.classList) &&
    typeof node.classList.contains === 'function' &&
    Boolean(node.classList.contains('rs-svg-card'));
}

export function svgAltText(kind: SvgKind | string): string {
  if (kind === 'math') return 'Rendered math equation';
  if (kind === 'svg') return 'Rendered SVG graphic';
  return 'Rendered Mermaid diagram';
}

export function requestRenderedSvg(
  kind: string | null | undefined,
  source: string,
  theme: SvgTheme,
  maxWidth?: number,
): Promise<string | null> {
  if (!source || source.length > MAX_SVG_SOURCE_CHARS) return Promise.resolve(null);
  const cleanKind = normalizeSvgKind(kind);
  const wHint = cleanKind === 'mermaid' ? (maxWidth || currentSvgMaxWidth()) : 0;
  const key = `${cleanKind}:${theme}:${wHint}:${source}`;
  const cached = getSvgCacheEntry(key);
  if (cached) return Promise.resolve(cached);
  if (svgErrCache.has(key)) return Promise.resolve(null);
  const inFlight = svgInFlight.get(key);
  if (inFlight) return inFlight;

  const promise = (async (): Promise<string | null> => {
    try {
      const payload: SvgRenderPayload = { kind: cleanKind, source, theme };
      if (wHint > 0) payload.max_width = wHint;
      const res = await fetch(`${getBasePrefix()}/api/render/svg`, {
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
      if (
        !rawText ||
        rawText.length > MAX_SVG_RESPONSE_BYTES ||
        !rawText.trimStart().startsWith('<svg')
      ) {
        putSvgErrEntry(key);
        return null;
      }
      // Opaque data: URI guarantees null origin even if opened in a new tab and avoids Blob revocation leaks.
      const dataUrl = `data:image/svg+xml;charset=utf-8,${encodeSvgUriComponent(rawText)}`;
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

export function renderSvgCardHtml(
  kind: string | null | undefined,
  source: string,
  isComplete = true,
): string {
  const cleanKind = normalizeSvgKind(kind);
  const encoded = encodeSvgUriComponent(source || '');
  const alt = svgAltText(cleanKind);
  const copyIcon = lucideSvg('copy', 13);
  const dlIcon = lucideSvg('imageDown', 13);
  const codeIcon = lucideSvg('code', 13);
  const codeBody = escapeHtml(source || '');
  return `<div class="rs-code-card rs-svg-card" data-svg-kind="${cleanKind}" data-svg-source="${encoded}" data-svg-complete="${
    isComplete ? '1' : '0'
  }">` +
    `<div class="rs-code-hdr"><span class="rs-svg-kind-lbl">${cleanKind}</span>` +
    `<span class="rs-svg-actions">` +
    `<button type="button" class="rs-mini-icon-btn rs-svg-dl" aria-label="Export diagram" aria-haspopup="menu" aria-expanded="false" title="Export diagram (WebP, PNG, JPG, SVG)" hidden>${dlIcon}</button>` +
    `<button type="button" class="rs-mini-icon-btn rs-svg-toggle" aria-label="View source" title="View source" hidden>${codeIcon}</button>` +
    `<button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" aria-label="Copy source" title="Copy source">${copyIcon}</button>` +
    `</span></div>` +
    `<div class="rs-svg-stage" hidden><img class="rs-rendered-svg" alt="${alt}" loading="lazy"></div>` +
    `<div class="rs-svg-source"><pre><code>${codeBody}</code></pre></div>` +
    `</div>`;
}

export function applySvgCardView(card: SvgCardElement): void {
  const stage = card.querySelector<HTMLElement>('.rs-svg-stage');
  const srcWrap = card.querySelector<HTMLElement>('.rs-svg-source');
  const toggleBtn = card.querySelector<HTMLButtonElement>('.rs-svg-toggle');
  const dlBtn = card.querySelector<HTMLButtonElement>('.rs-svg-dl');
  const hasSvg = card.dataset.svgReady === '1';
  const showSource = !hasSvg || card.dataset.svgMode === 'source';
  if (!hasSvg) {
    closeSvgExportMenuForCard(card);
  }
  if (stage) stage.hidden = showSource;
  if (srcWrap) srcWrap.hidden = !showSource;
  if (showSource && card.dataset.svgComplete === '1') {
    hydrateSvgSourceCode(card);
  }
  if (dlBtn) dlBtn.hidden = !hasSvg;
  if (toggleBtn) {
    toggleBtn.hidden = !hasSvg;
    const label = showSource ? 'View diagram' : 'View source';
    toggleBtn.title = label;
    toggleBtn.setAttribute('aria-label', label);
    toggleBtn.innerHTML = lucideSvg(showSource ? 'image' : 'code', 13);
  }
}

export function hydrateSvgCard(
  card: SvgCardElement | null | undefined,
  forceRefresh = false,
): void {
  if (!card || !card.classList || !card.classList.contains('rs-svg-card')) return;
  const toggleBtn = card.querySelector<SvgActionButtonElement>('.rs-svg-toggle');
  if (toggleBtn && !toggleBtn._rsWired) {
    toggleBtn._rsWired = true;
    toggleBtn.onclick = () => {
      card.dataset.svgMode = card.dataset.svgMode === 'source' ? 'diagram' : 'source';
      applySvgCardView(card);
    };
  }
  const dlBtn = card.querySelector<SvgActionButtonElement>('.rs-svg-dl');
  if (dlBtn && !dlBtn._rsWired) {
    dlBtn._rsWired = true;
    dlBtn.onclick = (ev: MouseEvent) => {
      if (ev && typeof ev.stopPropagation === 'function') ev.stopPropagation();
      openSvgExportMenu(card, dlBtn);
    };
  }
  const img = card.querySelector<SvgRenderedImageElement>('.rs-rendered-svg');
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
  try {
    source = decodeURIComponent(card.dataset.svgSource || '');
  } catch {
    source = '';
  }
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
    const targetImg = card.querySelector<HTMLImageElement>('.rs-rendered-svg');
    if (dataUrl && targetImg) {
      targetImg.src = dataUrl;
      card.dataset.svgReady = '1';
    } else {
      card.dataset.svgReady = '0';
    }
    applySvgCardView(card);
    if (card.dataset.svgReady === '1') {
      appHooks.syncTimelinePinnedBottom();
      appHooks.evaluateNudgesSoon(700);
    }
  });
}

export function hydrateSvgCards(root: ParentNode | null | undefined): void {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (isSvgCardElement(root)) {
    hydrateSvgCard(root);
    return;
  }
  root.querySelectorAll<SvgCardElement>('.rs-svg-card').forEach((card) => hydrateSvgCard(card));
}

export function patchSvgCardInPlace(curCard: SvgCardElement, nextCard: SvgCardElement): boolean {
  const curSrcPre = curCard.querySelector<HTMLElement>('.rs-svg-source pre');
  const nextSrcPre = nextCard.querySelector<HTMLElement>('.rs-svg-source pre');
  const curCopy = curCard.querySelector<HTMLElement>('.rs-copy-code');
  const nextCopy = nextCard.querySelector<HTMLElement>('.rs-copy-code');
  if (!curSrcPre || !nextSrcPre) return false;
  const nextKind = normalizeSvgKind(nextCard.dataset.svgKind);
  const nextSource = nextCard.dataset.svgSource || '';
  const sourceChanged = curCard.dataset.svgSource !== nextSource ||
    curCard.dataset.svgKind !== nextKind;
  curCard.dataset.svgKind = nextKind;
  curCard.dataset.svgSource = nextSource;
  curCard.dataset.svgComplete = nextCard.dataset.svgComplete || '0';
  const hdrSpan = curCard.querySelector<HTMLElement>('.rs-svg-kind-lbl');
  if (hdrSpan && hdrSpan.textContent !== nextKind) hdrSpan.textContent = nextKind;
  const img = curCard.querySelector<HTMLImageElement>('.rs-rendered-svg');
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

export function refreshAllSvgCardsForTheme(): void {
  closeSvgExportMenu(false);
  if (typeof document === 'undefined') return;
  document.querySelectorAll<SvgCardElement>('.rs-svg-card').forEach((card) =>
    hydrateSvgCard(card, true)
  );
}

export function resetSvgCachesForTest(): void {
  resetSvgExportStateForTest();
  svgDataCache.clear();
  svgDataCacheBytes = 0;
  svgErrCache.clear();
  svgInFlight.clear();
}
