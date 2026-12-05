// Dynamic browser tab title, status-badged favicon, and Web Notifications.

const TAB_STATUS_COLORS = {
  working: '#f59e0b',
  ready: '#22c55e',
  attention: '#ef4444',
};

const tabStatusState = {
  baseTitle: (typeof document !== 'undefined' && document.title) ? document.title : 'Redstart',
  baseFaviconHref: `${basePrefix}/favicon.ico`,
  baseFaviconImg: null,
  baseFaviconLoaded: false,
  faviconCache: new Map(),
  lastFaviconStatus: 'idle',
  lastDocTitle: '',
  readySessions: new Set(),
  needsInputSessions: new Set(),
  lastTurnNotifiedAt: new Map(),
  activeNotificationsBySession: new Map(),
};

function truncateTabText(raw, maxLen) {
  const s = String(raw || '').replace(/\s+/g, ' ').trim();
  if (!s) return '';
  return s.length > maxLen ? `${s.slice(0, Math.max(1, maxLen - 1)).trimEnd()}…` : s;
}

function getSessionDisplayTitle(sessionId) {
  if (sessionId) {
    const meta = (state.meta && state.meta[sessionId]) || null;
    if (meta && meta.title && String(meta.title).trim()) {
      return String(meta.title).trim();
    }
    const found = Array.isArray(state.sessions)
      ? state.sessions.find((s) => s.sessionId === sessionId)
      : null;
    if (found && found.title && String(found.title).trim()) {
      return String(found.title).trim();
    }
  }
  if (!sessionId || sessionId === state.sessionId) {
    const titleEl = typeof $ === 'function' ? $('rs-session-title') : null;
    const domTitle = titleEl ? String(titleEl.textContent || '').trim() : '';
    if (domTitle && domTitle !== 'Redstart') return domTitle;
  }
  return '';
}

function extractLatestReplySnippet(sessionId) {
  let items = null;
  if (sessionId && sessionId === state.sessionId) {
    items = state.items;
  } else if (sessionId && state.sessionCache && state.sessionCache.has(sessionId)) {
    const cached = state.sessionCache.get(sessionId);
    items = cached && cached.items;
  }
  if (Array.isArray(items)) {
    for (let i = items.length - 1; i >= 0; i--) {
      const it = items[i];
      if (!it) continue;
      if (it.type === 'user') break;
      if (it.type === 'agent' && it.body && String(it.body).trim()) {
        const cleaned = typeof sanitizeSpeechText === 'function'
          ? sanitizeSpeechText(it.body)
          : String(it.body).replace(/[`*_~#>]+/g, ' ').replace(/\s+/g, ' ').trim();
        if (cleaned) return truncateTabText(cleaned, 140);
      }
    }
  }
  return 'Agent is ready for your response.';
}

function getFaviconLinkEl() {
  if (typeof document === 'undefined') return null;
  let link = document.getElementById('rs-favicon') || document.querySelector('link[rel~="icon"]');
  if (!link && document.head) {
    link = document.createElement('link');
    link.id = 'rs-favicon';
    link.rel = 'icon';
    link.type = 'image/png';
    link.href = tabStatusState.baseFaviconHref;
    document.head.appendChild(link);
  }
  return link;
}

function ensureBaseFaviconLoaded() {
  if (tabStatusState.baseFaviconImg || typeof Image === 'undefined') return;
  const img = new Image();
  img.onload = () => {
    tabStatusState.baseFaviconLoaded = true;
    tabStatusState.faviconCache.clear();
    const cur = tabStatusState.lastFaviconStatus;
    tabStatusState.lastFaviconStatus = '';
    applyFaviconStatus(cur || 'idle');
  };
  img.src = tabStatusState.baseFaviconHref;
  tabStatusState.baseFaviconImg = img;
}

function renderBadgedFaviconDataUrl(status) {
  const color = TAB_STATUS_COLORS[status];
  if (!color || typeof document === 'undefined') return tabStatusState.baseFaviconHref;
  if (tabStatusState.faviconCache.has(status)) {
    return tabStatusState.faviconCache.get(status);
  }
  if (!tabStatusState.baseFaviconLoaded || !tabStatusState.baseFaviconImg) {
    ensureBaseFaviconLoaded();
    return null;
  }
  try {
    const size = 64;
    const canvas = document.createElement('canvas');
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;
    ctx.drawImage(tabStatusState.baseFaviconImg, 0, 0, size, size);
    const cx = 48;
    const cy = 48;
    ctx.beginPath();
    ctx.arc(cx, cy, 15.5, 0, Math.PI * 2);
    ctx.fillStyle = '#0d1117';
    ctx.fill();
    ctx.beginPath();
    ctx.arc(cx, cy, 11.5, 0, Math.PI * 2);
    ctx.fillStyle = color;
    ctx.fill();
    const url = canvas.toDataURL('image/png');
    tabStatusState.faviconCache.set(status, url);
    return url;
  } catch {
    return null;
  }
}

function applyFaviconStatus(status) {
  const nextStatus = TAB_STATUS_COLORS[status] ? status : 'idle';
  if (tabStatusState.lastFaviconStatus === nextStatus) return;
  const link = getFaviconLinkEl();
  if (!link) return;
  if (nextStatus === 'idle') {
    link.href = tabStatusState.baseFaviconHref;
    tabStatusState.lastFaviconStatus = 'idle';
    return;
  }
  const dataUrl = renderBadgedFaviconDataUrl(nextStatus);
  if (dataUrl) {
    link.href = dataUrl;
    tabStatusState.lastFaviconStatus = nextStatus;
  } else {
    tabStatusState.lastFaviconStatus = nextStatus;
  }
}

function hasPendingInputForSession(sid) {
  if (!sid) return false;
  if (tabStatusState.needsInputSessions.has(sid)) return true;
  const perms = state.pendingPermissions && state.pendingPermissions.get(sid);
  if (perms && perms.length > 0) return true;
  const elicits = state.pendingElicitations && state.pendingElicitations.get(sid);
  return Boolean(elicits && elicits.length > 0);
}

function findFirstSessionNeedingInput() {
  if (state.sessionId && hasPendingInputForSession(state.sessionId)) return state.sessionId;
  if (state.pendingPermissions) {
    for (const [sid, list] of state.pendingPermissions.entries()) {
      if (list && list.length > 0) return sid;
    }
  }
  if (state.pendingElicitations) {
    for (const [sid, list] of state.pendingElicitations.entries()) {
      if (list && list.length > 0) return sid;
    }
  }
  for (const sid of tabStatusState.needsInputSessions) {
    return sid;
  }
  return null;
}

function computeTabStatus() {
  const hidden = typeof document !== 'undefined' && Boolean(document.hidden);
  const curSid = state.sessionId || null;
  const curTitle = truncateTabText(getSessionDisplayTitle(curSid), 42);
  const activeForCur = curSid ? (state.activeTurns && state.activeTurns.get(curSid)) : null;
  const curActivity = truncateTabText(
    state.activityLabel || (activeForCur && activeForCur.label) || (state.isGenerating ? 'Working…' : ''),
    28,
  );

  // 1. Urgent: waiting for permission or user answer
  const curWaiting = hasPendingInputForSession(curSid) || curActivity === 'Waiting for input…';
  const anyWaitingSid = hidden ? findFirstSessionNeedingInput() : (curWaiting ? curSid : null);
  if (curWaiting || anyWaitingSid) {
    const targetSid = curWaiting ? curSid : anyWaitingSid;
    const targetTitle = truncateTabText(getSessionDisplayTitle(targetSid), 38);
    return {
      status: 'attention',
      title: targetTitle ? `Action needed · ${targetTitle} — Redstart` : 'Action needed — Redstart',
    };
  }

  // 2. Active turn on the current session
  if (curActivity) {
    return {
      status: 'working',
      title: curTitle ? `${curActivity} · ${curTitle} — Redstart` : `${curActivity} — Redstart`,
    };
  }

  // 3. Ready for user response (finished while tab was hidden or on another session)
  const readySid = (curSid && tabStatusState.readySessions.has(curSid))
    ? curSid
    : (hidden && tabStatusState.readySessions.size > 0
      ? tabStatusState.readySessions.values().next().value
      : null);
  if (readySid) {
    const targetTitle = truncateTabText(getSessionDisplayTitle(readySid), 38);
    return {
      status: 'ready',
      title: targetTitle ? `Ready · ${targetTitle} — Redstart` : 'Ready — Redstart',
    };
  }

  // 4. Hidden tab with a background session actively working
  if (hidden && state.activeTurns && state.activeTurns.size > 0) {
    const firstTurn = state.activeTurns.values().next().value;
    if (firstTurn) {
      const bgActivity = truncateTabText(firstTurn.label || 'Working…', 26);
      const bgTitle = truncateTabText(getSessionDisplayTitle(firstTurn.session_id), 36);
      return {
        status: 'working',
        title: bgTitle ? `${bgActivity} · ${bgTitle} — Redstart` : `${bgActivity} — Redstart`,
      };
    }
  }

  // 5. Idle
  return {
    status: 'idle',
    title: curTitle ? `${curTitle} — Redstart` : tabStatusState.baseTitle,
  };
}

function syncTabStatus() {
  if (typeof document === 'undefined') return;
  const { status, title } = computeTabStatus();
  if (title && title !== tabStatusState.lastDocTitle) {
    document.title = title;
    tabStatusState.lastDocTitle = title;
  }
  applyFaviconStatus(status);
}

function browserNotificationsEnabled() {
  return typeof prefs === 'undefined' || prefs.browserNotifications !== false;
}

function notifyBrowserAttention(title, body, sessionId = null, opts = {}) {
  if (opts && opts.kind === 'attention' && sessionId) {
    tabStatusState.needsInputSessions.add(sessionId);
    tabStatusState.readySessions.delete(sessionId);
  } else if (opts && opts.kind === 'ready' && sessionId) {
    if (document.hidden || (state.sessionId && sessionId !== state.sessionId)) {
      tabStatusState.readySessions.add(sessionId);
    }
  }
  syncTabStatus();

  const isOtherSession = Boolean(sessionId && state.sessionId && sessionId !== state.sessionId);
  const shouldDeliver = Boolean(opts && opts.force) || document.hidden || isOtherSession;
  if (
    browserNotificationsEnabled()
    && typeof window !== 'undefined'
    && 'Notification' in window
    && Notification.permission === 'granted'
    && shouldDeliver
  ) {
    try {
      const nOpts = {
        body: String(body || '').slice(0, 180),
        icon: tabStatusState.baseFaviconHref,
      };
      if (sessionId) nOpts.tag = `redstart-session-${sessionId}`;
      const n = new Notification(title, nOpts);
      n.onclick = () => {
        window.focus();
        if (sessionId) {
          const target = state.sessions.find((s) => s.sessionId === sessionId) || { sessionId };
          if (typeof selectSession === 'function') selectSession(target);
        }
        n.close();
      };
      if (sessionId) {
        const prev = tabStatusState.activeNotificationsBySession.get(sessionId);
        if (prev) { try { prev.close(); } catch {} }
        tabStatusState.activeNotificationsBySession.set(sessionId, n);
      }
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

function notifyTurnReady(sessionId, stopReason) {
  const normStop = String(stopReason || '').toLowerCase();
  if (normStop === 'cancelled' || normStop === 'canceled') {
    if (sessionId) tabStatusState.needsInputSessions.delete(sessionId);
    syncTabStatus();
    return;
  }
  const sid = sessionId || state.sessionId || null;
  if (sid) {
    tabStatusState.needsInputSessions.delete(sid);
    const now = Date.now();
    const prevAt = tabStatusState.lastTurnNotifiedAt.get(sid) || 0;
    if (now - prevAt < 2000) {
      syncTabStatus();
      return;
    }
    tabStatusState.lastTurnNotifiedAt.set(sid, now);
  }
  const sessionTitle = truncateTabText(getSessionDisplayTitle(sid), 48);
  const heading = sessionTitle ? `Ready · ${sessionTitle}` : 'Redstart · Ready for response';
  const snippet = extractLatestReplySnippet(sid);
  notifyBrowserAttention(heading, snippet, sid, { kind: 'ready' });
}

function markSessionActiveStart(sessionId) {
  if (!sessionId) return;
  tabStatusState.readySessions.delete(sessionId);
  tabStatusState.needsInputSessions.delete(sessionId);
  syncTabStatus();
}

function clearSessionNeedsInput(sessionId) {
  if (!sessionId) return;
  tabStatusState.needsInputSessions.delete(sessionId);
  syncTabStatus();
}

function clearSessionBrowserNotification(sessionId) {
  if (sessionId) {
    tabStatusState.readySessions.delete(sessionId);
    const n = tabStatusState.activeNotificationsBySession.get(sessionId);
    if (n) {
      tabStatusState.activeNotificationsBySession.delete(sessionId);
      try { n.close(); } catch {}
    }
  }
  syncTabStatus();
}

function getBrowserNotificationStatus() {
  if (typeof window === 'undefined' || !('Notification' in window)) return 'unsupported';
  return Notification.permission || 'default';
}

async function requestBrowserNotificationPermission() {
  if (typeof window === 'undefined' || !('Notification' in window)) return 'unsupported';
  try {
    const res = await Notification.requestPermission();
    return res;
  } catch {
    return Notification.permission || 'default';
  }
}

if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) {
      clearSessionBrowserNotification(state.sessionId);
    } else {
      syncTabStatus();
    }
  });
}
if (typeof window !== 'undefined') {
  window.addEventListener('focus', () => {
    clearSessionBrowserNotification(state.sessionId);
  });
}
