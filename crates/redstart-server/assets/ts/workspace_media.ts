/** Workspace markdown media resolution, card rendering, lazy hydration, and teardown. */
import { authHeaders } from '@rs/api';
import { $, escapeHtml, getBasePrefix, getToken, lucideSvg, safeEncodeURIComponent } from '@rs/dom';
import { parseLinkDestination } from '@rs/markdown_links';
import { state } from '@rs/state';
import { fetchMediaWithRetry, fetchToolMediaBlobUrl, normalizePosixPath } from '@rs/tool_media';
import { downloadWorkspaceFile, openViewerDialog } from '@rs/viewer';

export type WorkspaceMediaKind = 'image' | 'svg' | 'audio' | 'video';

export interface WorkspaceMediaTarget {
  fetchCwd: string;
  fetchPath: string;
  fileName: string;
  mimeType: string;
  mediaKind: WorkspaceMediaKind;
  badgeLabel: string;
  key: string;
}

export interface WorkspaceMediaCardElement extends HTMLElement {
  _rsMediaKey?: string;
  _rsMediaObserved?: boolean;
  _rsMediaReadyToLoad?: boolean;
  _rsHtml?: string;
}

export const WS_MEDIA_SVG_CACHE_MAX = 32;

const wsMediaSvgCache = new Map<string, string>();
const wsMediaSvgInFlight = new Map<string, Promise<string | null>>();
let wsMediaObserver: IntersectionObserver | null = null;

function parseStandaloneMediaSyntax(line: string): { alt: string; dest: string } | null {
  const linked = line.startsWith('[![');
  if (!linked && !line.startsWith('![')) return null;
  const altStart = linked ? 3 : 2;
  let closeBracket = altStart;
  while (closeBracket < line.length && line[closeBracket] !== ']') {
    if (line[closeBracket] === '[') return null;
    closeBracket++;
  }
  if (closeBracket >= line.length || line[closeBracket + 1] !== '(') return null;
  const imgDest = parseLinkDestination(line, closeBracket + 1, true);
  if (!imgDest) return null;
  if (!linked) {
    return imgDest.endExclusive === line.length
      ? { alt: line.slice(altStart, closeBracket), dest: imgDest.text }
      : null;
  }
  if (line[imgDest.endExclusive] !== ']' || line[imgDest.endExclusive + 1] !== '(') return null;
  const linkDest = parseLinkDestination(line, imgDest.endExclusive + 1, false);
  return linkDest && linkDest.endExclusive === line.length
    ? { alt: line.slice(altStart, closeBracket), dest: imgDest.text }
    : null;
}

const WS_MEDIA_EXT_MIME: ReadonlyMap<string, string> = new Map(
  (
    'png:image/png,jpg:image/jpeg,jpeg:image/jpeg,webp:image/webp,gif:image/gif,bmp:image/bmp,' +
    'ico:image/x-icon,avif:image/avif,heic:image/heic,heif:image/heif,svg:image/svg+xml,' +
    'mp3:audio/mpeg,wav:audio/wav,ogg:audio/ogg,opus:audio/ogg,m4a:audio/mp4,aac:audio/aac,' +
    'flac:audio/flac,mp4:video/mp4,m4v:video/mp4,webm:video/webm,mov:video/quicktime'
  ).split(',').map((pair) => {
    const idx = pair.indexOf(':');
    return [pair.slice(0, idx), pair.slice(idx + 1)] as const;
  }),
);

function hasControlChars(s: string): boolean {
  for (let i = 0; i < s.length; i++) if (s.charCodeAt(i) <= 0x1f) return true;
  return false;
}

function normalizeWsHomeAlias(p: string | null | undefined): string {
  return String(p || '').replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
}

function decodePathPart(raw: string): string {
  const clean = raw.split('#')[0]?.split('?')[0] ?? '';
  try {
    return decodeURIComponent(clean);
  } catch {
    return clean;
  }
}

function setStageMuted(stage: HTMLElement, text: string): void {
  stage.innerHTML = `<span class="rs-muted" style="font-size:0.78rem;">${escapeHtml(text)}</span>`;
}

function safeCall(fn: () => void): void {
  try {
    fn();
  } catch {
    /* ignore DOM teardown error */
  }
}

export function clearWorkspaceMediaCaches(): void {
  wsMediaSvgCache.clear();
  wsMediaSvgInFlight.clear();
  if (wsMediaObserver) {
    const obs = wsMediaObserver;
    wsMediaObserver = null;
    safeCall(() => obs.disconnect());
  }
}

export function wsMediaMimeFromExt(rawPath: string | null | undefined): string | null {
  const clean = String(rawPath || '').split('#')[0]?.split('?')[0]?.trim() ?? '';
  const name = clean.split(/[\\/]/).pop() || '';
  const dot = name.lastIndexOf('.');
  return dot < 0 ? null : (WS_MEDIA_EXT_MIME.get(name.slice(dot + 1).toLowerCase()) ?? null);
}

export function resolveMarkdownWorkspaceMedia(
  rawUrl: string | null | undefined,
  sessionCwdOverride?: string | null,
): WorkspaceMediaTarget | null {
  let u = String(rawUrl || '').trim();
  if (!u || hasControlChars(u)) return null;
  const isBracketed = u.startsWith('<') && u.endsWith('>') && u.length >= 2;
  if (isBracketed) u = u.slice(1, -1).trim();
  if (!u || (isBracketed ? /[\r\n<>]/.test(u) : /\s/.test(u))) return null;
  if (/^(?:https?:|mailto:|data:|javascript:|blob:|vbscript:)/i.test(u)) return null;

  let decoded = '';
  if (/^file:\/\/\//i.test(u)) decoded = decodePathPart(u.replace(/^file:\/\//i, ''));
  else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(u)) return null;
  else decoded = decodePathPart(u);
  if (!decoded || hasControlChars(decoded)) return null;

  const mimeType = wsMediaMimeFromExt(decoded);
  const baseCwd = String(sessionCwdOverride != null ? sessionCwdOverride : (state.cwd || ''))
    .trim();
  if (!mimeType || !baseCwd) return null;

  let fetchPath = '';
  if (decoded.startsWith('/')) {
    const normAbs = normalizePosixPath(decoded);
    if (!normAbs.startsWith('/') || normAbs.split('/').includes('..')) return null;
    const normCwd = normalizeWsHomeAlias(baseCwd);
    const normTarget = normalizeWsHomeAlias(normAbs);
    fetchPath = normCwd && normTarget.startsWith(`${normCwd}/`)
      ? normTarget.slice(normCwd.length + 1)
      : normAbs;
  } else {
    const normRel = normalizePosixPath(decoded);
    if (!normRel || normRel === '.' || normRel.startsWith('..') || normRel.includes('/../')) {
      return null;
    }
    fetchPath = normRel;
  }

  const fileName = fetchPath.split('/').pop() || fetchPath;
  const ext = (fileName.split('.').pop() || '').toUpperCase();
  const badgeLabel = ext === 'JPEG'
    ? 'JPG'
    : (ext.length >= 2 && ext.length <= 5 ? ext : (mimeType.split('/')[0] ?? '').toUpperCase());
  const mediaKind: WorkspaceMediaKind = mimeType === 'image/svg+xml'
    ? 'svg'
    : mimeType.startsWith('audio/')
    ? 'audio'
    : mimeType.startsWith('video/')
    ? 'video'
    : 'image';
  return {
    fetchCwd: baseCwd,
    fetchPath,
    fileName,
    mimeType,
    mediaKind,
    badgeLabel,
    key: `${mediaKind}\0${baseCwd}\0${fetchPath}`,
  };
}

export function renderWorkspaceMediaCardHtml(
  alt: string | null | undefined,
  target: WorkspaceMediaTarget | null | undefined,
  inline = false,
): string {
  if (!target) return '';
  const tag = inline ? 'span' : 'div';
  const iconName = target.mediaKind === 'audio'
    ? 'music'
    : (target.mediaKind === 'video' ? 'film' : 'image');
  const caption = String(alt || '').trim();
  const eName = escapeHtml(target.fileName);
  const eBadge = escapeHtml(target.badgeLabel);
  const attrs = `data-media-key="${safeEncodeURIComponent(target.key)}" ` +
    `data-media-kind="${escapeHtml(target.mediaKind)}" ` +
    `data-media-cwd="${safeEncodeURIComponent(target.fetchCwd)}" ` +
    `data-media-path="${safeEncodeURIComponent(target.fetchPath)}" ` +
    `data-media-name="${eName}" data-media-mime="${escapeHtml(target.mimeType)}" ` +
    `data-media-badge="${eBadge}" data-media-alt="${escapeHtml(caption)}"`;
  return `<${tag} class="rs-ws-media-card" ${attrs}><span class="rs-ws-media-hdr">` +
    `<span class="rs-ws-media-hdr-left">${lucideSvg(iconName, 14)}` +
    `<span class="rs-ws-media-title" title="${escapeHtml(target.fetchPath)}">${
      escapeHtml(caption || target.fileName)
    }</span></span><span class="rs-ws-media-hdr-right"><span class="rs-ws-media-badge">${eBadge}</span>` +
    `<button type="button" class="rs-mini-icon-btn rs-ws-media-dl" aria-label="Download ${eName}" title="Download ${eName}">${
      lucideSvg('download', 13)
    }</button></span></span><span class="rs-ws-media-stage"><span class="rs-muted" style="font-size:0.78rem;">Loading ${eName}…</span></span></${tag}>`;
}

export function tryRenderInlineWorkspaceMedia(
  alt: string | null | undefined,
  url: string | null | undefined,
): string {
  const target = resolveMarkdownWorkspaceMedia(url);
  return target ? renderWorkspaceMediaCardHtml(alt, target, true) : '';
}

export function tryRenderStandaloneWorkspaceMedia(trimmedLine: string): string | null {
  const parsed = parseStandaloneMediaSyntax(trimmedLine);
  if (!parsed) return null;
  const target = resolveMarkdownWorkspaceMedia(parsed.dest);
  return target ? renderWorkspaceMediaCardHtml(parsed.alt, target, false) : null;
}

export function isStandaloneWorkspaceMediaLine(line: string | null | undefined): boolean {
  const t = String(line || '').trim();
  return (t.startsWith('![') || t.startsWith('[![')) &&
    Boolean(tryRenderStandaloneWorkspaceMedia(t));
}

export function buildWorkspaceRawMediaUrl(
  cwd: string,
  filePath: string,
  sanitizeSvg = false,
): string {
  const suffix = sanitizeSvg ? '&sanitize=1' : '';
  return `${getBasePrefix()}/workspace/raw?cwd=${encodeURIComponent(cwd)}&path=${
    encodeURIComponent(filePath)
  }${suffix}`;
}

export function fetchSanitizedWorkspaceSvgDataUrl(
  cacheKey: string,
  cwd: string,
  filePath: string,
): Promise<string | null> {
  const cached = wsMediaSvgCache.get(cacheKey);
  if (cached) {
    wsMediaSvgCache.delete(cacheKey);
    wsMediaSvgCache.set(cacheKey, cached);
    return Promise.resolve(cached);
  }
  const existing = wsMediaSvgInFlight.get(cacheKey);
  if (existing) return existing;
  const url = buildWorkspaceRawMediaUrl(cwd, filePath, true);
  const promise = (async () => {
    try {
      const res = await fetchMediaWithRetry(url, {
        headers: { ...authHeaders(), Accept: 'image/svg+xml' },
      });
      const ct = (res.headers.get('Content-Type') || '').toLowerCase();
      if (!res.ok || !ct.startsWith('image/svg+xml')) return null;
      const rawText = await res.text();
      if (!rawText || !rawText.includes('<svg')) return null;
      const dataUrl = `data:image/svg+xml;charset=utf-8,${safeEncodeURIComponent(rawText)}`;
      while (wsMediaSvgCache.size >= WS_MEDIA_SVG_CACHE_MAX) {
        const oldest = wsMediaSvgCache.keys().next().value;
        if (oldest !== undefined) wsMediaSvgCache.delete(oldest);
        else break;
      }
      wsMediaSvgCache.set(cacheKey, dataUrl);
      return dataUrl;
    } catch {
      return null;
    } finally {
      wsMediaSvgInFlight.delete(cacheKey);
    }
  })();
  wsMediaSvgInFlight.set(cacheKey, promise);
  return promise;
}

function getWsMediaObserver(): IntersectionObserver | null {
  if (typeof IntersectionObserver !== 'function') return null;
  if (!wsMediaObserver) {
    wsMediaObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const card = entry.target as WorkspaceMediaCardElement;
          wsMediaObserver?.unobserve(card);
          card._rsMediaObserved = false;
          card._rsMediaReadyToLoad = true;
          hydrateWorkspaceMediaCard(card);
        }
      },
      { rootMargin: '240px 0px' },
    );
  }
  return wsMediaObserver;
}

function stopMediaElement(el: HTMLMediaElement): void {
  if (typeof el.pause === 'function') safeCall(() => el.pause());
  if (typeof el.removeAttribute === 'function') safeCall(() => el.removeAttribute('src'));
  if (typeof el.load === 'function') safeCall(() => el.load());
}

function unobserveCard(card: WorkspaceMediaCardElement): void {
  if (!wsMediaObserver || !card._rsMediaObserved) return;
  const obs = wsMediaObserver;
  safeCall(() => obs.unobserve(card));
  card._rsMediaObserved = false;
}

export function teardownMediaElements(root: Element | null | undefined): void {
  if (!root) return;
  if (root.tagName === 'AUDIO' || root.tagName === 'VIDEO') {
    stopMediaElement(root as HTMLMediaElement);
  }
  if (typeof root.querySelectorAll === 'function') {
    root.querySelectorAll<HTMLMediaElement>('audio, video').forEach(stopMediaElement);
    if (wsMediaObserver) {
      root.querySelectorAll<WorkspaceMediaCardElement>('.rs-ws-media-card').forEach(unobserveCard);
    }
  }
  unobserveCard(root as WorkspaceMediaCardElement);
}

export function replaceInnerHtmlPreservingMedia(
  el: Element | null | undefined,
  nextInner: string,
): void {
  if (!el) return;
  const preserved = new Map<string, WorkspaceMediaCardElement[]>();
  if (typeof el.querySelectorAll === 'function') {
    el.querySelectorAll<WorkspaceMediaCardElement>('.rs-ws-media-card').forEach((card) => {
      const k = card.dataset?.mediaKey;
      if (k && card._rsMediaKey) {
        const bucket = preserved.get(k);
        if (bucket) bucket.push(card);
        else preserved.set(k, [card]);
      } else {
        teardownMediaElements(card);
      }
    });
  }
  el.innerHTML = nextInner;
  if (preserved.size > 0 && typeof el.querySelectorAll === 'function') {
    el.querySelectorAll<WorkspaceMediaCardElement>('.rs-ws-media-card').forEach((nextCard) => {
      const k = nextCard.dataset?.mediaKey;
      const bucket = k ? preserved.get(k) : undefined;
      if (bucket && bucket.length > 0 && typeof nextCard.replaceWith === 'function') {
        const reuse = bucket.shift();
        if (reuse) {
          nextCard.replaceWith(reuse);
          hydrateWorkspaceMediaCard(reuse);
        }
      }
    });
    preserved.forEach((bucket) => bucket.forEach((unused) => teardownMediaElements(unused)));
  }
  hydrateWorkspaceMedia(el);
}

export function hydrateWorkspaceMediaCard(
  card: WorkspaceMediaCardElement | null | undefined,
): void {
  if (!card?.classList?.contains('rs-ws-media-card')) return;
  let cwd = '';
  let filePath = '';
  let key = '';
  try {
    cwd = decodeURIComponent(card.dataset.mediaCwd || '');
    filePath = decodeURIComponent(card.dataset.mediaPath || '');
    key = decodeURIComponent(card.dataset.mediaKey || '');
  } catch {
    return;
  }
  if (!cwd || !filePath) return;

  const dlBtn = card.querySelector<HTMLElement>('.rs-ws-media-dl');
  if (dlBtn) {
    dlBtn.onclick = (ev: MouseEvent) => {
      if (ev && typeof ev.stopPropagation === 'function') ev.stopPropagation();
      void downloadWorkspaceFile(filePath, cwd);
    };
  }
  if (card._rsMediaKey === key) return;
  const observer = getWsMediaObserver();
  if (observer && !card._rsMediaReadyToLoad) {
    if (!card._rsMediaObserved) {
      card._rsMediaObserved = true;
      observer.observe(card);
    }
    return;
  }
  card._rsMediaKey = key;

  const stage = card.querySelector<HTMLElement>('.rs-ws-media-stage');
  if (!stage) return;
  const kind = card.dataset.mediaKind || 'image';
  const fileName = card.dataset.mediaName || filePath.split('/').pop() || 'media';
  const alt = card.dataset.mediaAlt || fileName;
  const badgeEl = card.querySelector<HTMLElement>('.rs-ws-media-badge');
  const badgeLabel = card.dataset.mediaBadge || '';

  const mountImagePreview = (srcUrl: string): void => {
    stage.innerHTML = '';
    const img = document.createElement('img');
    img.className = 'rs-ws-media-img';
    img.src = srcUrl;
    img.alt = alt;
    img.loading = 'lazy';
    img.onload = () => {
      if (badgeEl && img.naturalWidth && img.naturalHeight) {
        badgeEl.textContent = `${img.naturalWidth}×${img.naturalHeight} · ${badgeLabel}`;
      }
    };
    img.onclick = () => {
      const dlTitle = `Download ${escapeHtml(fileName)}`;
      openViewerDialog({
        title: fileName,
        subtitle: filePath,
        actionsHtml:
          `<button type="button" class="outline secondary rs-icon-btn" id="rs-viewer-ws-media-dl" aria-label="${dlTitle}" title="${dlTitle}">${
            lucideSvg('download', 16)
          }</button>`,
        bodyHtml: `<div style="display:flex;justify-content:center;"><img src="${
          escapeHtml(srcUrl)
        }" alt="${
          escapeHtml(alt)
        }" style="max-width:100%;max-height:76vh;border-radius:0.5rem;"></div>`,
      });
      const viewerDl = $('rs-viewer-ws-media-dl');
      if (viewerDl) viewerDl.onclick = () => void downloadWorkspaceFile(filePath, cwd);
    };
    stage.appendChild(img);
  };

  const mountStreamMedia = (srcUrl: string, withErrorHandler: boolean): void => {
    stage.innerHTML = '';
    const isAudio = kind === 'audio';
    const mediaEl = document.createElement(isAudio ? 'audio' : 'video');
    mediaEl.className = isAudio ? 'rs-ws-media-audio' : 'rs-ws-media-video';
    mediaEl.controls = true;
    mediaEl.preload = 'metadata';
    if (!isAudio) (mediaEl as HTMLVideoElement).playsInline = true;
    mediaEl.src = srcUrl;
    if (withErrorHandler) {
      mediaEl.onerror = () => {
        if (!card.isConnected || card._rsMediaKey !== key) return;
        setStageMuted(stage, `Preview unavailable (${fileName})`);
      };
    }
    stage.appendChild(mediaEl);
  };

  if (kind === 'svg') {
    void fetchSanitizedWorkspaceSvgDataUrl(key, cwd, filePath).then((dataUrl) => {
      if (!card.isConnected || card._rsMediaKey !== key) return;
      if (!dataUrl) setStageMuted(stage, 'SVG preview unavailable — use download to inspect.');
      else mountImagePreview(dataUrl);
    });
    return;
  }
  if ((kind === 'audio' || kind === 'video') && getToken().length === 0) {
    // Cookie / Tailscale auth: stream directly from /workspace/raw for native HTTP Range scrubbing.
    mountStreamMedia(buildWorkspaceRawMediaUrl(cwd, filePath), true);
    return;
  }
  void fetchToolMediaBlobUrl(key, [[cwd, filePath]]).then((blobUrl) => {
    if (!card.isConnected || card._rsMediaKey !== key) return;
    if (kind === 'image') mountImagePreview(blobUrl);
    else mountStreamMedia(blobUrl, false);
  }).catch(() => {
    if (!card.isConnected || card._rsMediaKey !== key) return;
    setStageMuted(stage, `Preview unavailable (${fileName})`);
  });
}

export function hydrateWorkspaceMedia(root: Element | null | undefined): void {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (root.classList?.contains('rs-ws-media-card')) {
    hydrateWorkspaceMediaCard(root as WorkspaceMediaCardElement);
    return;
  }
  root
    .querySelectorAll<WorkspaceMediaCardElement>('.rs-ws-media-card')
    .forEach((card) => hydrateWorkspaceMediaCard(card));
}

export function patchWorkspaceMediaCardInPlace(
  curCard: WorkspaceMediaCardElement | null | undefined,
  nextCard: WorkspaceMediaCardElement | null | undefined,
): boolean {
  if (!curCard || !nextCard || curCard.dataset.mediaKey !== nextCard.dataset.mediaKey) return false;
  curCard._rsHtml = nextCard.outerHTML;
  hydrateWorkspaceMediaCard(curCard);
  return true;
}
