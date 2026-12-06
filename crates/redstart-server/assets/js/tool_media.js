const TOOL_MEDIA_MAX_ENTRIES = 24;
const TOOL_MEDIA_MAX_BYTES = 32 * 1024 * 1024;
const toolMediaBlobCache = new Map();
const toolMediaInFlight = new Map();
let toolMediaCacheBytes = 0;

function pinToolMediaEntryForMount(entry) {
  if (!entry) return;
  entry.pendingMounts = (entry.pendingMounts || 0) + 1;
  Promise.resolve()
    .then(() => Promise.resolve())
    .then(() => Promise.resolve())
    .then(() => {
      entry.pendingMounts = Math.max(0, (entry.pendingMounts || 1) - 1);
    });
}

function isToolMediaUrlInDom(url) {
  if (!url || typeof document === 'undefined') return false;
  const nodes = document.querySelectorAll('.rs-tool-media-slot img, .rs-tool-media-slot audio, .rs-tool-media-slot video, .rs-ws-media-card img, .rs-ws-media-card audio, .rs-ws-media-card video, #rs-viewer-body img');
  for (const el of nodes) {
    if (el.src === url || (typeof el.getAttribute === 'function' && el.getAttribute('src') === url)) {
      return true;
    }
  }
  return false;
}

function getToolMediaBlobUrl(cacheKey) {
  const entry = toolMediaBlobCache.get(cacheKey);
  if (!entry) return null;
  toolMediaBlobCache.delete(cacheKey);
  toolMediaBlobCache.set(cacheKey, entry);
  pinToolMediaEntryForMount(entry);
  return entry.url;
}

function putToolMediaBlob(cacheKey, blob) {
  const url = URL.createObjectURL(blob);
  const bytes = Math.max(0, Number(blob && blob.size) || 0);
  if (toolMediaBlobCache.has(cacheKey)) {
    const prev = toolMediaBlobCache.get(cacheKey);
    toolMediaCacheBytes = Math.max(0, toolMediaCacheBytes - (prev.bytes || 0));
    if (prev.url) {
      try { URL.revokeObjectURL(prev.url); } catch {}
    }
    toolMediaBlobCache.delete(cacheKey);
  }
  while (toolMediaBlobCache.size >= TOOL_MEDIA_MAX_ENTRIES || toolMediaCacheBytes + bytes > TOOL_MEDIA_MAX_BYTES) {
    let victimKey = null;
    for (const [k, entry] of toolMediaBlobCache.entries()) {
      if (!(entry.pendingMounts > 0) && !isToolMediaUrlInDom(entry.url)) {
        victimKey = k;
        break;
      }
    }
    if (victimKey === null) break;
    const victim = toolMediaBlobCache.get(victimKey);
    toolMediaCacheBytes = Math.max(0, toolMediaCacheBytes - (victim.bytes || 0));
    if (victim && victim.url) {
      try { URL.revokeObjectURL(victim.url); } catch {}
    }
    toolMediaBlobCache.delete(victimKey);
  }
  const entry = { url, bytes, pendingMounts: 0 };
  pinToolMediaEntryForMount(entry);
  toolMediaBlobCache.set(cacheKey, entry);
  toolMediaCacheBytes += bytes;
  return url;
}

function clearToolMediaBlobCache() {
  for (const entry of toolMediaBlobCache.values()) {
    if (entry && entry.url) {
      try { URL.revokeObjectURL(entry.url); } catch {}
    }
  }
  toolMediaBlobCache.clear();
  toolMediaCacheBytes = 0;
}

if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  window.addEventListener('pagehide', clearToolMediaBlobCache);
}

function normalizePosixPath(p) {
  const norm = String(p || '').replace(/\\/g, '/');
  const isAbs = norm.startsWith('/');
  const stack = [];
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

const TOOL_MEDIA_EXT_MIME = Object.assign(Object.create(null), {
  png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', webp: 'image/webp',
  gif: 'image/gif', bmp: 'image/bmp', ico: 'image/x-icon', avif: 'image/avif',
  svg: 'image/svg+xml', mp3: 'audio/mpeg', wav: 'audio/wav', ogg: 'audio/ogg',
  m4a: 'audio/mp4', flac: 'audio/flac', mp4: 'video/mp4', webm: 'video/webm',
  mov: 'video/quicktime', pdf: 'application/pdf',
});

function mediaMimeFromExt(p) {
  const name = String(p || '').split('/').pop() || '';
  const dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  const ext = name.slice(dot + 1).toLowerCase();
  return Object.hasOwn(TOOL_MEDIA_EXT_MIME, ext) ? TOOL_MEDIA_EXT_MIME[ext] : null;
}

function resolveToolMediaTarget(title, kind, detail, sessionCwd) {
  const binMatch = /showing binary file of type\s+([a-z0-9.+-]+\/[a-z0-9.+-]+)/i.exec(String(detail || ''));
  const detailMime = binMatch ? binMatch[1].toLowerCase() : null;
  const titlePath = String(title || '').trim()
    .replace(/^(?:file|read|view|write|edit|open)\s+/i, '')
    .replace(/\s*\((?:lines?\s+\d+[^)]*)\)$|:\d+(?:-\d+)?$/i, '')
    .replace(/^["'`]+|["'`]+$/g, '')
    .trim();
  const detailLineMatch = /^\s*(?:path|file|filepath)\s*:\s*(.+?)\s*$/im.exec(String(detail || ''));
  const detailPath = detailLineMatch ? detailLineMatch[1].replace(/^["'`]+|["'`]+$/g, '').trim() : '';

  let rawPath = '';
  if (mediaMimeFromExt(titlePath)) rawPath = titlePath;
  else if (detailPath && mediaMimeFromExt(detailPath)) rawPath = detailPath;
  else if (detailMime && titlePath && !/\s/.test(titlePath)) rawPath = titlePath;
  else if (detailMime && detailPath) rawPath = detailPath;
  else return null;

  const inferred = mediaMimeFromExt(rawPath);
  const isReadLike = String(kind || '').toLowerCase() === 'read' || /^(?:file|read|view|open)\s+/i.test(String(title || '').trim());
  const mimeType = (detailMime && (/^(?:image|audio|video)\//.test(detailMime) || detailMime === 'application/pdf'))
    ? detailMime
    : (isReadLike && inferred ? inferred : null);
  if (!mimeType) return null;

  const cleanRaw = rawPath.replace(/\\/g, '/');
  let fetchCwd = '';
  let fetchPath = '';
  let fileName = '';
  const fallbacks = [];
  if (cleanRaw.startsWith('/')) {
    const norm = normalizePosixPath(cleanRaw);
    const slash = norm.lastIndexOf('/');
    if (slash < 0 || slash === norm.length - 1) return null;
    fetchCwd = slash === 0 ? '/' : norm.slice(0, slash);
    fetchPath = norm.slice(slash + 1);
    fileName = fetchPath;
  } else if (cleanRaw.split('/').includes('..')) {
    const baseCwd = String(sessionCwd || '').trim();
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
    const baseCwd = String(sessionCwd || '').trim().replace(/\/+$/, '');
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
  const badgeLabel = ext === 'JPEG' ? 'JPG' : (ext.length >= 2 && ext.length <= 5 ? ext : mimeType.split('/')[0].toUpperCase());
  const isRenderableImage = mimeType.startsWith('image/') && mimeType !== 'image/svg+xml';
  return { fetchCwd, fetchPath, fileName, mimeType, isRenderableImage, badgeLabel, candidates: [[fetchCwd, fetchPath], ...fallbacks] };
}

async function fetchMediaWithRetry(url, init) {
  const delays = [200, 500];
  for (let attempt = 0; ; attempt++) {
    const res = await fetch(url, init);
    if (res.status !== 503 || attempt >= delays.length) return res;
    await new Promise((resolve) => setTimeout(resolve, delays[attempt]));
  }
}

async function fetchToolMediaBlobUrl(cacheKey, candidates) {
  const cached = getToolMediaBlobUrl(cacheKey);
  if (cached) return cached;
  if (toolMediaInFlight.has(cacheKey)) return toolMediaInFlight.get(cacheKey);
  const promise = (async () => {
    try {
      let blob = null;
      for (const [candCwd, candPath] of candidates) {
        const res = await fetchMediaWithRetry(`${basePrefix}/workspace/raw?cwd=${encodeURIComponent(candCwd)}&path=${encodeURIComponent(candPath)}`, {
          headers: authHeaders(),
        });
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

async function loadToolMediaPreview(slotEl, target, fallbackDetail) {
  const cacheKey = `${target.fetchCwd}/${target.fetchPath}`;
  const isMediaStream = target.isRenderableImage || target.mimeType.startsWith('audio/') || target.mimeType.startsWith('video/');
  if (!isMediaStream) {
    slotEl.innerHTML = `<div class="rs-muted rs-mono">${escapeHtml(target.fileName)} · ${escapeHtml(fallbackDetail || target.mimeType)}</div>`;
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
      img.style.cssText = 'max-width:100%;max-height:320px;border-radius:6px;background:#0b0f17;display:block;cursor:zoom-in;object-fit:contain;';
      const meta = document.createElement('div');
      meta.className = 'rs-muted rs-mono';
      meta.style.cssText = 'font-size:0.74rem;margin-top:0.3rem;display:flex;justify-content:space-between;gap:0.5rem;';
      meta.innerHTML = `<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(target.fileName)}</span><span>${escapeHtml(target.badgeLabel)}</span>`;
      img.onload = () => {
        const dims = img.naturalWidth && img.naturalHeight ? `${img.naturalWidth}×${img.naturalHeight} · ` : '';
        meta.lastElementChild.textContent = `${dims}${target.badgeLabel}`;
      };
      img.onclick = () => { window.open(blobUrl, '_blank', 'noopener'); };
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
    slotEl.innerHTML = `<div class="rs-muted">Preview unavailable (${escapeHtml(target.mimeType)})</div>`;
  }
}
