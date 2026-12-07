const WS_MEDIA_SVG_CACHE_MAX = 32;
const wsMediaSvgCache = new Map();
const wsMediaSvgInFlight = new Map();
let wsMediaObserver = null;

const WS_STANDALONE_MEDIA_RE = /^!\[([^\[\]]*)\]\((<[^>\r\n]+>|[^)\s]+)(?:\s+"[^"]*")?\)$/;
const WS_LINKED_MEDIA_RE = /^\[!\[([^\[\]]*)\]\((<[^>\r\n]+>|[^)\s]+)(?:\s+"[^"]*")?\)\]\((?:<[^>\r\n]+>|[^)\s]+)\)$/;

const WS_MEDIA_EXT_MIME = Object.assign(Object.create(null), {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  gif: 'image/gif',
  bmp: 'image/bmp',
  ico: 'image/x-icon',
  avif: 'image/avif',
  heic: 'image/heic',
  heif: 'image/heif',
  svg: 'image/svg+xml',
  mp3: 'audio/mpeg',
  wav: 'audio/wav',
  ogg: 'audio/ogg',
  opus: 'audio/ogg',
  m4a: 'audio/mp4',
  aac: 'audio/aac',
  flac: 'audio/flac',
  mp4: 'video/mp4',
  m4v: 'video/mp4',
  webm: 'video/webm',
  mov: 'video/quicktime',
});

function wsMediaMimeFromExt(rawPath) {
  const clean = String(rawPath || '').split('#')[0].split('?')[0].trim();
  const name = clean.split(/[\\/]/).pop() || '';
  const dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  const ext = name.slice(dot + 1).toLowerCase();
  return Object.hasOwn(WS_MEDIA_EXT_MIME, ext) ? WS_MEDIA_EXT_MIME[ext] : null;
}

function normalizeWsHomeAlias(p) {
  return String(p || '').replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
}

function resolveMarkdownWorkspaceMedia(rawUrl, sessionCwdOverride) {
  let u = String(rawUrl || '').trim();
  if (!u || /[\x00-\x1f]/.test(u)) return null;
  const isBracketed = u.startsWith('<') && u.endsWith('>') && u.length >= 2;
  if (isBracketed) u = u.slice(1, -1).trim();
  if (!u || (isBracketed ? /[\r\n<>]/.test(u) : /\s/.test(u))) return null;
  if (/^(?:https?:|mailto:|data:|javascript:|blob:|vbscript:)/i.test(u)) return null;

  let decoded = '';
  let isAbsolute = false;
  if (/^file:\/\/\//i.test(u)) {
    const rawPath = u.replace(/^file:\/\//i, '').split('#')[0].split('?')[0];
    try { decoded = decodeURIComponent(rawPath); } catch { decoded = rawPath; }
    isAbsolute = decoded.startsWith('/');
  } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(u)) {
    return null;
  } else {
    const rawPath = u.split('#')[0].split('?')[0];
    try { decoded = decodeURIComponent(rawPath); } catch { decoded = rawPath; }
    isAbsolute = decoded.startsWith('/');
  }
  if (!decoded || /[\x00-\x1f]/.test(decoded)) return null;

  const mimeType = wsMediaMimeFromExt(decoded);
  if (!mimeType) return null;

  const baseCwd = String(
    sessionCwdOverride != null
      ? sessionCwdOverride
      : (typeof state !== 'undefined' && state && state.cwd ? state.cwd : ''),
  ).trim();
  if (!baseCwd) return null;

  let fetchPath = '';
  if (isAbsolute) {
    const normAbs = typeof normalizePosixPath === 'function' ? normalizePosixPath(decoded) : decoded;
    if (!normAbs.startsWith('/') || normAbs.split('/').includes('..')) return null;
    const normCwd = normalizeWsHomeAlias(baseCwd);
    const normTarget = normalizeWsHomeAlias(normAbs);
    if (normCwd && normTarget.startsWith(`${normCwd}/`)) {
      fetchPath = normTarget.slice(normCwd.length + 1);
    } else {
      // Pass absolute path under session cwd so server-side containment enforces workspace boundary.
      fetchPath = normAbs;
    }
  } else {
    const normRel = typeof normalizePosixPath === 'function'
      ? normalizePosixPath(decoded)
      : decoded.replace(/^\.\//, '');
    if (!normRel || normRel === '.' || normRel.startsWith('..') || normRel.includes('/../')) {
      return null;
    }
    fetchPath = normRel;
  }

  const fileName = fetchPath.split('/').pop() || fetchPath;
  const ext = (fileName.split('.').pop() || '').toUpperCase();
  const badgeLabel = ext === 'JPEG' ? 'JPG' : (ext.length >= 2 && ext.length <= 5 ? ext : mimeType.split('/')[0].toUpperCase());
  let mediaKind = 'image';
  if (mimeType === 'image/svg+xml') mediaKind = 'svg';
  else if (mimeType.startsWith('audio/')) mediaKind = 'audio';
  else if (mimeType.startsWith('video/')) mediaKind = 'video';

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

function renderWorkspaceMediaCardHtml(alt, target, inline = false) {
  if (!target) return '';
  const tag = inline ? 'span' : 'div';
  const iconName = target.mediaKind === 'audio' ? 'music' : (target.mediaKind === 'video' ? 'film' : 'image');
  const iconHtml = typeof lucideSvg === 'function' ? lucideSvg(iconName, 14) : '';
  const dlIcon = typeof lucideSvg === 'function' ? lucideSvg('download', 13) : '';
  const caption = String(alt || '').trim();
  const titleText = caption || target.fileName;
  const encKey = typeof safeEncodeURIComponent === 'function'
    ? safeEncodeURIComponent(target.key)
    : encodeURIComponent(target.key);
  const encCwd = typeof safeEncodeURIComponent === 'function'
    ? safeEncodeURIComponent(target.fetchCwd)
    : encodeURIComponent(target.fetchCwd);
  const encPath = typeof safeEncodeURIComponent === 'function'
    ? safeEncodeURIComponent(target.fetchPath)
    : encodeURIComponent(target.fetchPath);
  return `<${tag} class="rs-ws-media-card" data-media-key="${encKey}" data-media-kind="${escapeHtml(target.mediaKind)}" data-media-cwd="${encCwd}" data-media-path="${encPath}" data-media-name="${escapeHtml(target.fileName)}" data-media-mime="${escapeHtml(target.mimeType)}" data-media-badge="${escapeHtml(target.badgeLabel)}" data-media-alt="${escapeHtml(caption)}">`
    + `<span class="rs-ws-media-hdr">`
    + `<span class="rs-ws-media-hdr-left">${iconHtml}<span class="rs-ws-media-title" title="${escapeHtml(target.fetchPath)}">${escapeHtml(titleText)}</span></span>`
    + `<span class="rs-ws-media-hdr-right"><span class="rs-ws-media-badge">${escapeHtml(target.badgeLabel)}</span>`
    + `<button type="button" class="rs-mini-icon-btn rs-ws-media-dl" aria-label="Download ${escapeHtml(target.fileName)}" title="Download ${escapeHtml(target.fileName)}">${dlIcon}</button>`
    + `</span></span>`
    + `<span class="rs-ws-media-stage"><span class="rs-muted" style="font-size:0.78rem;">Loading ${escapeHtml(target.fileName)}…</span></span>`
    + `</${tag}>`;
}

function tryRenderInlineWorkspaceMedia(alt, url) {
  const target = resolveMarkdownWorkspaceMedia(url);
  return target ? renderWorkspaceMediaCardHtml(alt, target, true) : '';
}

function tryRenderStandaloneWorkspaceMedia(trimmedLine) {
  const m = WS_STANDALONE_MEDIA_RE.exec(trimmedLine) || WS_LINKED_MEDIA_RE.exec(trimmedLine);
  if (!m) return null;
  const target = resolveMarkdownWorkspaceMedia(m[2]);
  if (!target) return null;
  return renderWorkspaceMediaCardHtml(m[1], target, false);
}

function isStandaloneWorkspaceMediaLine(line) {
  const t = String(line || '').trim();
  if (!t.startsWith('![') && !t.startsWith('[![')) return false;
  return Boolean(tryRenderStandaloneWorkspaceMedia(t));
}

function buildWorkspaceRawMediaUrl(cwd, filePath, sanitizeSvg = false) {
  const prefix = typeof basePrefix === 'string' ? basePrefix : '';
  return `${prefix}/workspace/raw?cwd=${encodeURIComponent(cwd)}&path=${encodeURIComponent(filePath)}${sanitizeSvg ? '&sanitize=1' : ''}`;
}

function fetchSanitizedWorkspaceSvgDataUrl(cacheKey, cwd, filePath) {
  const cached = wsMediaSvgCache.get(cacheKey);
  if (cached) {
    wsMediaSvgCache.delete(cacheKey);
    wsMediaSvgCache.set(cacheKey, cached);
    return Promise.resolve(cached);
  }
  if (wsMediaSvgInFlight.has(cacheKey)) return wsMediaSvgInFlight.get(cacheKey);
  const url = buildWorkspaceRawMediaUrl(cwd, filePath, true);
  const headers = typeof authHeaders === 'function' ? authHeaders() : {};
  headers.Accept = 'image/svg+xml';
  const doFetch = typeof fetchMediaWithRetry === 'function' ? fetchMediaWithRetry : fetch;
  const promise = doFetch(url, { headers }).then(async (res) => {
    if (!res.ok) return null;
    const ct = (res.headers.get('Content-Type') || '').toLowerCase();
    if (!ct.startsWith('image/svg+xml')) return null;
    const rawText = await res.text();
    if (!rawText || !rawText.includes('<svg')) return null;
    const enc = typeof safeEncodeURIComponent === 'function'
      ? safeEncodeURIComponent(rawText)
      : encodeURIComponent(rawText);
    const dataUrl = `data:image/svg+xml;charset=utf-8,${enc}`;
    while (wsMediaSvgCache.size >= WS_MEDIA_SVG_CACHE_MAX) {
      const oldest = wsMediaSvgCache.keys().next().value;
      wsMediaSvgCache.delete(oldest);
    }
    wsMediaSvgCache.set(cacheKey, dataUrl);
    return dataUrl;
  }).catch(() => null).finally(() => {
    wsMediaSvgInFlight.delete(cacheKey);
  });
  wsMediaSvgInFlight.set(cacheKey, promise);
  return promise;
}

function getWsMediaObserver() {
  if (typeof IntersectionObserver !== 'function') return null;
  if (!wsMediaObserver) {
    wsMediaObserver = new IntersectionObserver((entries) => {
      entries.forEach((entry) => {
        if (!entry.isIntersecting) return;
        const card = entry.target;
        wsMediaObserver.unobserve(card);
        card._rsMediaObserved = false;
        card._rsMediaReadyToLoad = true;
        hydrateWorkspaceMediaCard(card);
      });
    }, { rootMargin: '240px 0px' });
  }
  return wsMediaObserver;
}

function teardownMediaElements(root) {
  if (!root) return;
  const stop = (el) => {
    try { if (typeof el.pause === 'function') el.pause(); } catch {}
    try { if (typeof el.removeAttribute === 'function') el.removeAttribute('src'); } catch {}
    try { if (typeof el.load === 'function') el.load(); } catch {}
  };
  if (root.tagName === 'AUDIO' || root.tagName === 'VIDEO') stop(root);
  if (typeof root.querySelectorAll === 'function') {
    root.querySelectorAll('audio, video').forEach(stop);
    if (wsMediaObserver) {
      root.querySelectorAll('.rs-ws-media-card').forEach((card) => {
        if (card._rsMediaObserved) {
          try { wsMediaObserver.unobserve(card); } catch {}
          card._rsMediaObserved = false;
        }
      });
    }
  }
  if (wsMediaObserver && root._rsMediaObserved) {
    try { wsMediaObserver.unobserve(root); } catch {}
    root._rsMediaObserved = false;
  }
}

function replaceInnerHtmlPreservingMedia(el, nextInner) {
  if (!el) return;
  const preserved = new Map();
  if (typeof el.querySelectorAll === 'function') {
    el.querySelectorAll('.rs-ws-media-card').forEach((card) => {
      const k = card.dataset && card.dataset.mediaKey;
      if (k && card._rsMediaKey) {
        if (!preserved.has(k)) preserved.set(k, []);
        preserved.get(k).push(card);
      } else {
        teardownMediaElements(card);
      }
    });
  }
  el.innerHTML = nextInner;
  if (preserved.size > 0 && typeof el.querySelectorAll === 'function') {
    el.querySelectorAll('.rs-ws-media-card').forEach((nextCard) => {
      const k = nextCard.dataset && nextCard.dataset.mediaKey;
      const bucket = k ? preserved.get(k) : null;
      if (bucket && bucket.length > 0 && typeof nextCard.replaceWith === 'function') {
        const reuse = bucket.shift();
        nextCard.replaceWith(reuse);
        hydrateWorkspaceMediaCard(reuse);
      }
    });
    preserved.forEach((bucket) => bucket.forEach((unused) => teardownMediaElements(unused)));
  }
  hydrateWorkspaceMedia(el);
}

function hydrateWorkspaceMediaCard(card) {
  if (!card || !card.classList || !card.classList.contains('rs-ws-media-card')) return;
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

  const dlBtn = card.querySelector('.rs-ws-media-dl');
  if (dlBtn) {
    dlBtn.onclick = (ev) => {
      if (ev && typeof ev.stopPropagation === 'function') ev.stopPropagation();
      if (typeof downloadWorkspaceFile === 'function') {
        downloadWorkspaceFile(filePath, cwd);
      }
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

  const stage = card.querySelector('.rs-ws-media-stage');
  if (!stage) return;
  const kind = card.dataset.mediaKind || 'image';
  const fileName = card.dataset.mediaName || filePath.split('/').pop() || 'media';
  const alt = card.dataset.mediaAlt || fileName;
  const badgeEl = card.querySelector('.rs-ws-media-badge');
  const badgeLabel = card.dataset.mediaBadge || '';
  const hasBearerToken = typeof token === 'string' && token.length > 0;

  const mountImagePreview = (srcUrl) => {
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
      if (typeof openViewerDialog === 'function') {
        const dlBtnHtml = typeof viewerIconBtn === 'function'
          ? viewerIconBtn('rs-viewer-ws-media-dl', 'download', `Download ${escapeHtml(fileName)}`)
          : '';
        openViewerDialog({
          title: fileName,
          subtitle: filePath,
          actionsHtml: dlBtnHtml,
          bodyHtml: `<div style="display:flex;justify-content:center;"><img src="${escapeHtml(srcUrl)}" alt="${escapeHtml(alt)}" style="max-width:100%;max-height:76vh;border-radius:0.5rem;"></div>`,
        });
        const viewerDl = typeof $ === 'function' ? $('rs-viewer-ws-media-dl') : null;
        if (viewerDl) {
          viewerDl.onclick = () => {
            if (typeof downloadWorkspaceFile === 'function') downloadWorkspaceFile(filePath, cwd);
          };
        }
      }
    };
    stage.appendChild(img);
  };

  if (kind === 'svg') {
    fetchSanitizedWorkspaceSvgDataUrl(key, cwd, filePath).then((dataUrl) => {
      if (!card.isConnected || card._rsMediaKey !== key) return;
      if (!dataUrl) {
        stage.innerHTML = `<span class="rs-muted" style="font-size:0.78rem;">SVG preview unavailable — use download to inspect.</span>`;
        return;
      }
      mountImagePreview(dataUrl);
    });
    return;
  }

  if ((kind === 'audio' || kind === 'video') && !hasBearerToken) {
    // Cookie / Tailscale auth: stream directly from /workspace/raw for native HTTP Range scrubbing.
    stage.innerHTML = '';
    const mediaEl = document.createElement(kind === 'audio' ? 'audio' : 'video');
    mediaEl.className = kind === 'audio' ? 'rs-ws-media-audio' : 'rs-ws-media-video';
    mediaEl.controls = true;
    mediaEl.preload = 'metadata';
    if (kind === 'video') mediaEl.playsInline = true;
    mediaEl.src = buildWorkspaceRawMediaUrl(cwd, filePath, false);
    mediaEl.onerror = () => {
      if (!card.isConnected || card._rsMediaKey !== key) return;
      stage.innerHTML = `<span class="rs-muted" style="font-size:0.78rem;">Preview unavailable (${escapeHtml(fileName)})</span>`;
    };
    stage.appendChild(mediaEl);
    return;
  }

  if (typeof fetchToolMediaBlobUrl !== 'function') return;
  fetchToolMediaBlobUrl(key, [[cwd, filePath]]).then((blobUrl) => {
    if (!card.isConnected || card._rsMediaKey !== key) return;
    if (kind === 'image') {
      mountImagePreview(blobUrl);
    } else {
      stage.innerHTML = '';
      const mediaEl = document.createElement(kind === 'audio' ? 'audio' : 'video');
      mediaEl.className = kind === 'audio' ? 'rs-ws-media-audio' : 'rs-ws-media-video';
      mediaEl.controls = true;
      mediaEl.preload = 'metadata';
      if (kind === 'video') mediaEl.playsInline = true;
      mediaEl.src = blobUrl;
      stage.appendChild(mediaEl);
    }
  }).catch(() => {
    if (!card.isConnected || card._rsMediaKey !== key) return;
    stage.innerHTML = `<span class="rs-muted" style="font-size:0.78rem;">Preview unavailable (${escapeHtml(fileName)})</span>`;
  });
}

function hydrateWorkspaceMedia(root) {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (root.classList && root.classList.contains('rs-ws-media-card')) {
    hydrateWorkspaceMediaCard(root);
    return;
  }
  root.querySelectorAll('.rs-ws-media-card').forEach((card) => hydrateWorkspaceMediaCard(card));
}

function patchWorkspaceMediaCardInPlace(curCard, nextCard) {
  if (!curCard || !nextCard) return false;
  if (curCard.dataset.mediaKey !== nextCard.dataset.mediaKey) return false;
  curCard._rsHtml = nextCard.outerHTML;
  hydrateWorkspaceMediaCard(curCard);
  return true;
}
