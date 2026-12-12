/** Tool media resolution, bounded ObjectURL LRU cache, and inline preview rendering. */
import { authHeaders } from '@rs/api';
import { escapeHtml, getBasePrefix } from '@rs/dom';
import { parseSendFileCommandArgs } from '@rs/shared_media';

export interface ToolMediaBlobEntry {
  url: string;
  bytes: number;
  pendingMounts: number;
}

export interface ResolvedToolMediaTarget {
  fetchCwd: string;
  fetchPath: string;
  fileName: string;
  mimeType: string;
  isRenderableImage: boolean;
  badgeLabel: string;
  candidates: Array<[string, string]>;
}

export const TOOL_MEDIA_MAX_ENTRIES = 24;
export const TOOL_MEDIA_MAX_BYTES = 32 * 1024 * 1024;

export const toolMediaBlobCache = new Map<string, ToolMediaBlobEntry>();
const toolMediaInFlight = new Map<string, Promise<string>>();
let toolMediaCacheBytes = 0;
let toolMediaPagehideBound = false;

export function getToolMediaCacheBytes(): number {
  return toolMediaCacheBytes;
}

export function pinToolMediaEntryForMount(entry: ToolMediaBlobEntry | null | undefined): void {
  if (!entry) return;
  entry.pendingMounts = (entry.pendingMounts || 0) + 1;
  Promise.resolve()
    .then(() => Promise.resolve())
    .then(() => Promise.resolve())
    .then(() => {
      entry.pendingMounts = Math.max(0, (entry.pendingMounts || 1) - 1);
    });
}

export function isToolMediaUrlInDom(url: string): boolean {
  if (!url || typeof document === 'undefined') return false;
  const nodes = document.querySelectorAll<HTMLImageElement | HTMLAudioElement | HTMLVideoElement>(
    '.rs-tool-media-slot img, .rs-tool-media-slot audio, .rs-tool-media-slot video, .rs-ws-media-card img, .rs-ws-media-card audio, .rs-ws-media-card video, #rs-viewer-body img',
  );
  for (const el of nodes) {
    if (
      el.src === url || (typeof el.getAttribute === 'function' && el.getAttribute('src') === url)
    ) {
      return true;
    }
  }
  return false;
}

export function getToolMediaBlobUrl(cacheKey: string): string | null {
  const entry = toolMediaBlobCache.get(cacheKey);
  if (!entry) return null;
  toolMediaBlobCache.delete(cacheKey);
  toolMediaBlobCache.set(cacheKey, entry);
  pinToolMediaEntryForMount(entry);
  return entry.url;
}

export function putToolMediaBlob(cacheKey: string, blob: Blob): string {
  const url = URL.createObjectURL(blob);
  const bytes = Math.max(0, Number(blob.size) || 0);
  const prev = toolMediaBlobCache.get(cacheKey);
  if (prev) {
    toolMediaCacheBytes = Math.max(0, toolMediaCacheBytes - (prev.bytes || 0));
    if (prev.url) {
      try {
        URL.revokeObjectURL(prev.url);
      } catch {
        /* ignore revoke error */
      }
    }
    toolMediaBlobCache.delete(cacheKey);
  }
  while (
    toolMediaBlobCache.size >= TOOL_MEDIA_MAX_ENTRIES ||
    toolMediaCacheBytes + bytes > TOOL_MEDIA_MAX_BYTES
  ) {
    let victimKey: string | null = null;
    for (const [k, entry] of toolMediaBlobCache.entries()) {
      if (!(entry.pendingMounts > 0) && !isToolMediaUrlInDom(entry.url)) {
        victimKey = k;
        break;
      }
    }
    if (victimKey === null) break;
    const victim = toolMediaBlobCache.get(victimKey);
    if (victim) {
      toolMediaCacheBytes = Math.max(0, toolMediaCacheBytes - (victim.bytes || 0));
      if (victim.url) {
        try {
          URL.revokeObjectURL(victim.url);
        } catch {
          /* ignore revoke error */
        }
      }
    }
    toolMediaBlobCache.delete(victimKey);
  }
  const entry: ToolMediaBlobEntry = { url, bytes, pendingMounts: 0 };
  pinToolMediaEntryForMount(entry);
  toolMediaBlobCache.set(cacheKey, entry);
  toolMediaCacheBytes += bytes;
  return url;
}

export function clearToolMediaBlobCache(): void {
  for (const entry of toolMediaBlobCache.values()) {
    if (entry.url) {
      try {
        URL.revokeObjectURL(entry.url);
      } catch {
        /* ignore revoke error */
      }
    }
  }
  toolMediaBlobCache.clear();
  toolMediaCacheBytes = 0;
}

export function bindToolMediaPagehide(): void {
  if (toolMediaPagehideBound || typeof globalThis.addEventListener !== 'function') return;
  toolMediaPagehideBound = true;
  globalThis.addEventListener('pagehide', clearToolMediaBlobCache);
}

bindToolMediaPagehide();

export function normalizePosixPath(p: string | null | undefined): string {
  const norm = String(p || '').replace(/\\/g, '/');
  const isAbs = norm.startsWith('/');
  const stack: string[] = [];
  for (const seg of norm.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') {
      if (stack.length && stack[stack.length - 1] !== '..') stack.pop();
      else if (!isAbs) stack.push('..');
    } else {
      stack.push(seg);
    }
  }
  return (isAbs ? '/' : '') + stack.join('/');
}

const TOOL_MEDIA_EXT_MIME: ReadonlyMap<string, string> = new Map([
  ['png', 'image/png'],
  ['jpg', 'image/jpeg'],
  ['jpeg', 'image/jpeg'],
  ['webp', 'image/webp'],
  ['gif', 'image/gif'],
  ['bmp', 'image/bmp'],
  ['ico', 'image/x-icon'],
  ['avif', 'image/avif'],
  ['svg', 'image/svg+xml'],
  ['mp3', 'audio/mpeg'],
  ['wav', 'audio/wav'],
  ['ogg', 'audio/ogg'],
  ['m4a', 'audio/mp4'],
  ['flac', 'audio/flac'],
  ['mp4', 'video/mp4'],
  ['webm', 'video/webm'],
  ['mov', 'video/quicktime'],
  ['pdf', 'application/pdf'],
]);

export function mediaMimeFromExt(p: string | null | undefined): string | null {
  const name = String(p || '').split('/').pop() || '';
  const dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  const ext = name.slice(dot + 1).toLowerCase();
  return TOOL_MEDIA_EXT_MIME.get(ext) ?? null;
}

const NON_SEND_FILE_KINDS: Record<string, true> = {
  edit: true,
  write: true,
  delete: true,
  search: true,
  move: true,
};

export function resolveToolMediaTarget(
  title: string | null | undefined,
  kind: string | null | undefined,
  detail: string | null | undefined,
  sessionCwd: string | null | undefined,
): ResolvedToolMediaTarget | null {
  const detailStr = String(detail || '');
  const titleStr = String(title || '').trim();
  const kindLow = String(kind || '').toLowerCase();
  const binMatch = /showing binary file of type\s+([a-z0-9.+-]+\/[a-z0-9.+-]+)/i.exec(detailStr);
  const detailMime = binMatch?.[1] ? binMatch[1].toLowerCase() : null;
  const firstDetailLine = detailStr.split(/\r?\n/).find((l) => l.trim().length > 0) || '';
  const allowSendFile = !Object.prototype.hasOwnProperty.call(NON_SEND_FILE_KINDS, kindLow);
  const sendFileParsed = allowSendFile
    ? (parseSendFileCommandArgs(titleStr) ?? parseSendFileCommandArgs(firstDetailLine))
    : null;
  const isSendFile = Boolean(sendFileParsed) ||
    (allowSendFile && /(?:^|\s|\.)(?:mcp__redstart_server_)?send_file_to_phone\b/i.test(titleStr));
  const titlePath = isSendFile ? '' : titleStr
    .replace(/^(?:file|read|view|write|edit|open)\s+/i, '')
    .replace(/\s*\((?:lines?\s+\d+[^)]*)\)$|:\d+(?:-\d+)?$/i, '')
    .replace(/^["'`]+|["'`]+$/g, '')
    .trim();
  const detailLineMatch = /^\s*(?:path|file|filepath)\s*:\s*(.+?)\s*$/im.exec(detailStr);
  const detailPath = sendFileParsed?.path ||
    (detailLineMatch?.[1] ? detailLineMatch[1].replace(/^["'`]+|["'`]+$/g, '').trim() : '');
  const effectiveCwd = sendFileParsed?.cwd || sessionCwd;

  let rawPath = '';
  if (titlePath && mediaMimeFromExt(titlePath)) rawPath = titlePath;
  else if (detailPath && mediaMimeFromExt(detailPath)) rawPath = detailPath;
  else if (detailMime && titlePath && !/\s/.test(titlePath)) rawPath = titlePath;
  else if (detailMime && detailPath) rawPath = detailPath;
  else return null;

  const inferred = mediaMimeFromExt(rawPath);
  const isReadLike = isSendFile || kindLow === 'read' ||
    /^(?:file|read|view|open)\s+/i.test(titleStr);
  const mimeType =
    detailMime && (/^(?:image|audio|video)\//.test(detailMime) || detailMime === 'application/pdf')
      ? detailMime
      : (isReadLike && inferred ? inferred : null);
  if (!mimeType) return null;

  const cleanRaw = rawPath.replace(/\\/g, '/');
  let fetchCwd = '';
  let fetchPath = '';
  let fileName = '';
  const fallbacks: Array<[string, string]> = [];
  if (cleanRaw.startsWith('/')) {
    const norm = normalizePosixPath(cleanRaw);
    const slash = norm.lastIndexOf('/');
    if (slash < 0 || slash === norm.length - 1) return null;
    fetchCwd = slash === 0 ? '/' : norm.slice(0, slash);
    fetchPath = norm.slice(slash + 1);
    fileName = fetchPath;
  } else if (cleanRaw.split('/').includes('..')) {
    const baseCwd = String(effectiveCwd || '').trim();
    if (!baseCwd) return null;
    const norm = normalizePosixPath(`${baseCwd}/${cleanRaw}`);
    const slash = norm.lastIndexOf('/');
    if (slash < 0 || slash === norm.length - 1) return null;
    fetchCwd = slash === 0 ? '/' : norm.slice(0, slash);
    fetchPath = norm.slice(slash + 1);
    fileName = fetchPath;
    const parentBase = normalizePosixPath(`${baseCwd}/..`);
    if (parentBase !== baseCwd) {
      const altNorm = normalizePosixPath(`${parentBase}/${cleanRaw}`);
      const altSlash = altNorm.lastIndexOf('/');
      if (altSlash >= 0 && altSlash < altNorm.length - 1) {
        const altDir = altSlash === 0 ? '/' : altNorm.slice(0, altSlash);
        const altName = altNorm.slice(altSlash + 1);
        if (altDir !== fetchCwd || altName !== fetchPath) fallbacks.push([altDir, altName]);
      }
    }
  } else {
    const baseCwd = String(effectiveCwd || '').trim().replace(/\/+$/, '');
    if (!baseCwd) return null;
    const rel = normalizePosixPath(cleanRaw).replace(/^\/+/, '');
    if (!rel || rel === '.' || rel.startsWith('..')) return null;
    fetchCwd = baseCwd;
    fetchPath = rel;
    fileName = rel.split('/').pop() || rel;
    const cwdBase = baseCwd.split('/').pop() || '';
    if (cwdBase && rel.startsWith(`${cwdBase}/`)) {
      const stripped = rel.slice(cwdBase.length + 1);
      if (stripped) fallbacks.push([baseCwd, stripped]);
    }
    const parentIdx = baseCwd.lastIndexOf('/');
    if (parentIdx > 0) fallbacks.push([baseCwd.slice(0, parentIdx), rel]);
  }
  const ext = (fileName.split('.').pop() || '').toUpperCase();
  const mimePrefix = (mimeType.split('/')[0] ?? '').toUpperCase();
  const badgeLabel = ext === 'JPEG'
    ? 'JPG'
    : (ext.length >= 2 && ext.length <= 5 ? ext : mimePrefix);
  const isRenderableImage = mimeType.startsWith('image/') && mimeType !== 'image/svg+xml';
  return {
    fetchCwd,
    fetchPath,
    fileName,
    mimeType,
    isRenderableImage,
    badgeLabel,
    candidates: [[fetchCwd, fetchPath], ...fallbacks],
  };
}

export async function fetchMediaWithRetry(url: string, init?: RequestInit): Promise<Response> {
  const delays = [200, 500];
  for (let attempt = 0;; attempt++) {
    const res = await fetch(url, init);
    const delay = delays[attempt];
    if (res.status !== 503 || delay === undefined) return res;
    await new Promise<void>((resolve) => setTimeout(resolve, delay));
  }
}

export function fetchToolMediaBlobUrl(
  cacheKey: string,
  candidates: ReadonlyArray<readonly [string, string]>,
): Promise<string> {
  const cached = getToolMediaBlobUrl(cacheKey);
  if (cached) return Promise.resolve(cached);
  const existing = toolMediaInFlight.get(cacheKey);
  if (existing) return existing;
  const promise = (async () => {
    try {
      let blob: Blob | null = null;
      const prefix = getBasePrefix();
      for (const [candCwd, candPath] of candidates) {
        const res = await fetchMediaWithRetry(
          `${prefix}/workspace/raw?cwd=${encodeURIComponent(candCwd)}&path=${
            encodeURIComponent(candPath)
          }`,
          { headers: authHeaders() },
        );
        if (res.ok) {
          blob = await res.blob();
          break;
        }
      }
      if (!blob) throw new Error('Not found');
      return putToolMediaBlob(cacheKey, blob);
    } finally {
      toolMediaInFlight.delete(cacheKey);
    }
  })();
  toolMediaInFlight.set(cacheKey, promise);
  return promise;
}

export async function loadToolMediaPreview(
  slotEl: HTMLElement,
  target: ResolvedToolMediaTarget,
  fallbackDetail?: string,
): Promise<void> {
  const cacheKey = `${target.fetchCwd}/${target.fetchPath}`;
  const isMediaStream = target.isRenderableImage ||
    target.mimeType.startsWith('audio/') ||
    target.mimeType.startsWith('video/');
  if (!isMediaStream) {
    slotEl.innerHTML = `<div class="rs-muted rs-mono">${escapeHtml(target.fileName)} · ${
      escapeHtml(fallbackDetail || target.mimeType)
    }</div>`;
    return;
  }
  slotEl.innerHTML = `<div class="rs-muted">Loading ${escapeHtml(target.fileName)}…</div>`;
  try {
    const blobUrl = await fetchToolMediaBlobUrl(cacheKey, target.candidates);
    if (!slotEl.isConnected) return;
    slotEl.innerHTML = '';
    if (target.isRenderableImage) {
      const img = document.createElement('img');
      img.src = blobUrl;
      img.alt = target.fileName;
      img.style.cssText =
        'max-width:100%;max-height:320px;border-radius:6px;background:#0b0f17;display:block;cursor:zoom-in;object-fit:contain;';
      const meta = document.createElement('div');
      meta.className = 'rs-muted rs-mono';
      meta.style.cssText =
        'font-size:0.74rem;margin-top:0.3rem;display:flex;justify-content:space-between;gap:0.5rem;';
      meta.innerHTML = `<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
        escapeHtml(target.fileName)
      }</span><span>${escapeHtml(target.badgeLabel)}</span>`;
      img.onload = () => {
        const dims = img.naturalWidth && img.naturalHeight
          ? `${img.naturalWidth}×${img.naturalHeight} · `
          : '';
        if (meta.lastElementChild) {
          meta.lastElementChild.textContent = `${dims}${target.badgeLabel}`;
        }
      };
      img.onclick = () => {
        globalThis.open(blobUrl, '_blank', 'noopener');
      };
      slotEl.appendChild(img);
      slotEl.appendChild(meta);
    } else if (target.mimeType.startsWith('audio/')) {
      const audio = document.createElement('audio');
      audio.controls = true;
      audio.src = blobUrl;
      audio.style.width = '100%';
      slotEl.appendChild(audio);
    } else if (target.mimeType.startsWith('video/')) {
      const video = document.createElement('video');
      video.controls = true;
      video.src = blobUrl;
      video.style.cssText = 'max-width:100%;max-height:320px;border-radius:6px;';
      slotEl.appendChild(video);
    }
  } catch {
    if (!slotEl.isConnected) return;
    slotEl.innerHTML = `<div class="rs-muted">Preview unavailable (${
      escapeHtml(target.mimeType)
    })</div>`;
  }
}
