/** Dynamic browser tab title, status-badged favicon, and Web Notifications. */
import { $, getBasePrefix } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import type { SessionRecord, TimelineItem } from '@rs/types';

export type ActiveTabStatus = 'working' | 'ready' | 'attention';
export type TabStatusKind = ActiveTabStatus | 'idle';

export interface TabStatusSnapshot {
  status: TabStatusKind;
  title: string;
}

export interface BrowserAttentionOptions {
  kind?: 'attention' | 'ready';
  force?: boolean;
  agentId?: string | null;
}

export interface TabStatusState {
  baseTitle: string;
  baseFaviconHref: string;
  baseFaviconImg: HTMLImageElement | null;
  baseFaviconLoaded: boolean;
  faviconCache: Map<ActiveTabStatus, string>;
  lastFaviconStatus: TabStatusKind | '';
  lastDocTitle: string;
  readySessions: Set<string>;
  needsInputSessions: Set<string>;
  crossAgentBlockingCount: number;
  crossAgentUnreadCount: number;
  lastTurnNotifiedAt: Map<string, number>;
  activeNotificationsBySession: Map<string, Notification>;
}

export const TAB_STATUS_COLORS: Readonly<Record<ActiveTabStatus, string>> = {
  working: '#f59e0b',
  ready: '#22c55e',
  attention: '#ef4444',
};

function createInitialTabStatusState(): TabStatusState {
  return {
    baseTitle: typeof document !== 'undefined' && document.title ? document.title : 'Redstart',
    baseFaviconHref: `${getBasePrefix()}/favicon.ico`,
    baseFaviconImg: null,
    baseFaviconLoaded: false,
    faviconCache: new Map(),
    lastFaviconStatus: 'idle',
    lastDocTitle: '',
    readySessions: new Set(),
    needsInputSessions: new Set(),
    crossAgentBlockingCount: 0,
    crossAgentUnreadCount: 0,
    lastTurnNotifiedAt: new Map(),
    activeNotificationsBySession: new Map(),
  };
}

export const tabStatusState: TabStatusState = createInitialTabStatusState();

export function resetTabStatusForTest(): void {
  Object.assign(tabStatusState, createInitialTabStatusState());
}

function isActiveTabStatus(status: string): status is ActiveTabStatus {
  return status === 'working' || status === 'ready' || status === 'attention';
}

function isLinkElementLike(el: Element | null): el is HTMLLinkElement {
  return Boolean(el && 'href' in el);
}

function getNotificationCtor(): typeof Notification | null {
  if (!('Notification' in globalThis)) return null;
  const ctor = globalThis.Notification;
  return typeof ctor === 'function' ? ctor : null;
}

function cleanReplySnippetText(raw: string): string {
  return String(raw || '')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/https?:\/\/\S+/g, ' ')
    .replace(/`([^`]{1,48})`/g, '$1')
    .replace(/`[^`]+`/g, ' ')
    .replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '')
    .replace(/[*_~]+/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

export function truncateTabText(raw: unknown, maxLen: number): string {
  const s = String(raw || '').replace(/\s+/g, ' ').trim();
  if (!s) return '';
  return s.length > maxLen ? `${s.slice(0, Math.max(1, maxLen - 1)).trimEnd()}…` : s;
}

function closeNotificationQuietly(n: Notification | undefined): void {
  if (!n) return;
  try {
    n.close();
  } catch {
    /* ignore close failure */
  }
}

function formatTabTitle(prefix: string, title: string): string {
  return title ? `${prefix} · ${title} — Redstart` : `${prefix} — Redstart`;
}

export function getSessionDisplayTitle(sessionId: string | null | undefined): string {
  if (sessionId) {
    const metaTitle = String(state.meta[sessionId]?.title || '').trim();
    if (metaTitle) return metaTitle;
    const found = state.sessions.find((s) => s.sessionId === sessionId);
    const sessionTitle = String(found?.title || '').trim();
    if (sessionTitle) return sessionTitle;
  }
  if (!sessionId || sessionId === state.sessionId) {
    const domTitle = String($('rs-session-title')?.textContent || '').trim();
    if (domTitle && domTitle !== 'Redstart' && domTitle !== 'Loading…') return domTitle;
  }
  return '';
}

export function extractLatestReplySnippet(sessionId: string | null | undefined): string {
  let items: readonly TimelineItem[] | null = null;
  if (sessionId && sessionId === state.sessionId) {
    items = state.items;
  } else if (sessionId && state.sessionCache.has(sessionId)) {
    const cached = state.sessionCache.get(sessionId);
    items = cached ? cached.items : null;
  }
  if (Array.isArray(items)) {
    for (let i = items.length - 1; i >= 0; i -= 1) {
      const it = items[i];
      if (!it) continue;
      if (it.type === 'user') break;
      if (it.type === 'agent' && it.body && String(it.body).trim()) {
        const cleaned = cleanReplySnippetText(it.body);
        if (cleaned) return truncateTabText(cleaned, 140);
      }
    }
  }
  return 'Agent is ready for your response.';
}

function getFaviconLinkEl(): HTMLLinkElement | null {
  if (typeof document === 'undefined') return null;
  const byId = document.getElementById('rs-favicon');
  if (isLinkElementLike(byId)) return byId;
  const existing = document.querySelector<HTMLLinkElement>('link[rel~="icon"]');
  if (existing) return existing;
  if (document.head) {
    const link = document.createElement('link');
    link.id = 'rs-favicon';
    link.rel = 'icon';
    link.type = 'image/png';
    link.href = tabStatusState.baseFaviconHref;
    document.head.appendChild(link);
    return link;
  }
  return null;
}

function ensureBaseFaviconLoaded(): void {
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

function renderBadgedFaviconDataUrl(status: ActiveTabStatus): string | null {
  const color = TAB_STATUS_COLORS[status];
  if (typeof document === 'undefined') return tabStatusState.baseFaviconHref;
  const cached = tabStatusState.faviconCache.get(status);
  if (cached !== undefined) return cached;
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

function applyFaviconStatus(status: string): void {
  const nextStatus: TabStatusKind = isActiveTabStatus(status) ? status : 'idle';
  if (tabStatusState.lastFaviconStatus === nextStatus) return;
  const link = getFaviconLinkEl();
  if (!link) return;
  if (nextStatus === 'idle') {
    link.href = tabStatusState.baseFaviconHref;
    tabStatusState.lastFaviconStatus = 'idle';
    return;
  }
  const dataUrl = renderBadgedFaviconDataUrl(nextStatus);
  if (dataUrl) link.href = dataUrl;
  tabStatusState.lastFaviconStatus = nextStatus;
}

export function hasPendingInputForSession(sid: string | null | undefined): boolean {
  if (!sid) return false;
  if (tabStatusState.needsInputSessions.has(sid)) return true;
  const perms = state.pendingPermissions.get(sid);
  if (perms && perms.length > 0) return true;
  const elicits = state.pendingElicitations.get(sid);
  return Boolean(elicits && elicits.length > 0);
}

export function findFirstSessionNeedingInput(): string | null {
  if (state.sessionId && hasPendingInputForSession(state.sessionId)) return state.sessionId;
  for (const [sid, list] of state.pendingPermissions.entries()) {
    if (list && list.length > 0) return sid;
  }
  for (const [sid, list] of state.pendingElicitations.entries()) {
    if (list && list.length > 0) return sid;
  }
  for (const sid of tabStatusState.needsInputSessions) {
    return sid;
  }
  return null;
}

export function clearLocalAgentTabStatus(): void {
  tabStatusState.readySessions.clear();
  tabStatusState.needsInputSessions.clear();
}

export function setCrossAgentAttentionCounts(
  counts: { blocking: number; unread: number },
): void {
  tabStatusState.crossAgentBlockingCount = Math.max(0, Math.floor(counts.blocking || 0));
  tabStatusState.crossAgentUnreadCount = Math.max(0, Math.floor(counts.unread || 0));
  if (tabStatusState.crossAgentUnreadCount === 0) tabStatusState.readySessions.clear();
  if (tabStatusState.crossAgentBlockingCount === 0) tabStatusState.needsInputSessions.clear();
  syncTabStatus();
}

export function computeTabStatus(): TabStatusSnapshot {
  const hidden = typeof document !== 'undefined' && Boolean(document.hidden);
  const curSid = state.sessionId || null;
  const curTitle = truncateTabText(getSessionDisplayTitle(curSid), 42);
  const activeForCur = curSid ? (state.activeTurns.get(curSid) ?? null) : null;
  const curActivity = truncateTabText(
    state.activityLabel ||
      (activeForCur && activeForCur.label) ||
      (state.isGenerating ? 'Working…' : ''),
    28,
  );

  // 1. Urgent: waiting for permission or user answer
  const curWaiting = hasPendingInputForSession(curSid) || curActivity === 'Waiting for input…';
  const anyWaitingSid = hidden ? findFirstSessionNeedingInput() : (curWaiting ? curSid : null);
  if (curWaiting || anyWaitingSid) {
    const targetTitle = truncateTabText(
      getSessionDisplayTitle(curWaiting ? curSid : anyWaitingSid),
      38,
    );
    return { status: 'attention', title: formatTabTitle('Action needed', targetTitle) };
  }
  if (tabStatusState.crossAgentBlockingCount > 0) {
    const n = tabStatusState.crossAgentBlockingCount;
    return {
      status: 'attention',
      title: formatTabTitle(n > 1 ? `${n} actions needed` : 'Action needed', curTitle),
    };
  }

  // 2. Active turn on the current session
  if (curActivity) {
    return { status: 'working', title: formatTabTitle(curActivity, curTitle) };
  }

  // 3. Ready for user response (finished while tab was hidden or on another session)
  const readySid = curSid && tabStatusState.readySessions.has(curSid)
    ? curSid
    : (hidden ? (tabStatusState.readySessions.values().next().value ?? null) : null);
  if (readySid) {
    const targetTitle = truncateTabText(getSessionDisplayTitle(readySid), 38);
    return { status: 'ready', title: formatTabTitle('Ready', targetTitle) };
  }
  if (hidden && tabStatusState.crossAgentUnreadCount > 0) {
    const n = tabStatusState.crossAgentUnreadCount;
    return {
      status: 'ready',
      title: formatTabTitle(n > 1 ? `${n} ready` : 'Ready', curTitle),
    };
  }

  // 4. Hidden tab with a background session actively working
  if (hidden && state.activeTurns.size > 0) {
    const firstTurn = state.activeTurns.values().next().value;
    if (firstTurn) {
      const bgActivity = truncateTabText(firstTurn.label || 'Working…', 26);
      const bgTitle = truncateTabText(getSessionDisplayTitle(firstTurn.session_id), 36);
      return { status: 'working', title: formatTabTitle(bgActivity, bgTitle) };
    }
  }

  // 5. Idle
  return { status: 'idle', title: curTitle ? `${curTitle} — Redstart` : tabStatusState.baseTitle };
}

export function syncTabStatus(): void {
  if (typeof document === 'undefined') return;
  const { status, title } = computeTabStatus();
  if (title && title !== tabStatusState.lastDocTitle) {
    document.title = title;
    tabStatusState.lastDocTitle = title;
  }
  applyFaviconStatus(status);
}

export function notifyBrowserAttention(
  title: string,
  body: string,
  sessionId: string | null = null,
  opts: BrowserAttentionOptions = {},
): boolean {
  const isHidden = typeof document !== 'undefined' && Boolean(document.hidden);
  if (opts.kind === 'attention' && sessionId) {
    tabStatusState.needsInputSessions.add(sessionId);
    tabStatusState.readySessions.delete(sessionId);
  } else if (opts.kind === 'ready' && sessionId) {
    if (isHidden || (state.sessionId && sessionId !== state.sessionId)) {
      tabStatusState.readySessions.add(sessionId);
    }
  }
  syncTabStatus();

  const isOtherSession = Boolean(sessionId && state.sessionId && sessionId !== state.sessionId);
  const shouldDeliver = Boolean(opts.force) || isHidden || isOtherSession;
  const NotificationCtor = getNotificationCtor();
  if (
    appHooks.isBrowserNotificationsEnabled() &&
    NotificationCtor &&
    NotificationCtor.permission === 'granted' &&
    shouldDeliver
  ) {
    try {
      const nOpts: NotificationOptions = {
        body: String(body || '').slice(0, 180),
        icon: tabStatusState.baseFaviconHref,
      };
      if (sessionId) nOpts.tag = `redstart-session-${sessionId}`;
      const n = new NotificationCtor(title, nOpts);
      n.onclick = () => {
        if (typeof globalThis.focus === 'function') globalThis.focus();
        if (sessionId) {
          const target: SessionRecord = state.sessions.find((s) => s.sessionId === sessionId) ??
            { sessionId };
          if (opts.agentId) void appHooks.jumpToAgentSession(opts.agentId, target);
          else void appHooks.selectSession(target);
        }
        n.close();
      };
      if (sessionId) {
        closeNotificationQuietly(tabStatusState.activeNotificationsBySession.get(sessionId));
        tabStatusState.activeNotificationsBySession.set(sessionId, n);
      }
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

export function notifyTurnReady(
  sessionId: string | null | undefined,
  stopReason?: string | null,
): void {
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
    const prevAt = tabStatusState.lastTurnNotifiedAt.get(sid) ?? 0;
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

export function markSessionActiveStart(sessionId: string | null | undefined): void {
  if (!sessionId) return;
  tabStatusState.readySessions.delete(sessionId);
  tabStatusState.needsInputSessions.delete(sessionId);
  syncTabStatus();
}

export function clearSessionNeedsInput(sessionId: string | null | undefined): void {
  if (!sessionId) return;
  tabStatusState.needsInputSessions.delete(sessionId);
  syncTabStatus();
}

export function clearSessionBrowserNotification(sessionId: string | null | undefined): void {
  if (sessionId) {
    tabStatusState.readySessions.delete(sessionId);
    const n = tabStatusState.activeNotificationsBySession.get(sessionId);
    if (n) {
      tabStatusState.activeNotificationsBySession.delete(sessionId);
      closeNotificationQuietly(n);
    }
  }
  syncTabStatus();
}

export function getBrowserNotificationStatus(): NotificationPermission | 'unsupported' {
  const NotificationCtor = getNotificationCtor();
  if (!NotificationCtor) return 'unsupported';
  return NotificationCtor.permission || 'default';
}

export async function requestBrowserNotificationPermission(): Promise<
  NotificationPermission | 'unsupported'
> {
  const NotificationCtor = getNotificationCtor();
  if (!NotificationCtor) return 'unsupported';
  try {
    return await NotificationCtor.requestPermission();
  } catch {
    return NotificationCtor.permission || 'default';
  }
}

const boundTabDocuments = new WeakSet<Document>();
const boundTabTargets = new WeakSet<object>();

export function bindTabStatusEvents(): void {
  if (
    typeof document !== 'undefined' &&
    typeof document.addEventListener === 'function' &&
    !boundTabDocuments.has(document)
  ) {
    boundTabDocuments.add(document);
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) {
        clearSessionBrowserNotification(state.sessionId);
      } else {
        syncTabStatus();
      }
    });
  }
  if (
    typeof globalThis.addEventListener === 'function' &&
    !boundTabTargets.has(globalThis)
  ) {
    boundTabTargets.add(globalThis);
    globalThis.addEventListener('focus', () => {
      clearSessionBrowserNotification(state.sessionId);
    });
  }
}

appHooks.syncTabStatus = syncTabStatus;
appHooks.clearSessionNeedsInput = clearSessionNeedsInput;
