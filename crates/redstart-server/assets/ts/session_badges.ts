/** Session drawer live-process indicators, relative timestamps, and revision/fork metadata. */
import { escapeHtml } from '@rs/dom';
import type { ActiveTurnInfo, SessionRecord } from '@rs/types';

export type SessionLiveState = 'active_turn' | 'live_local' | 'live_external' | 'idle';
export type SessionRole = 'main' | 'subagent' | 'fork' | 'revision';

export interface SessionCatalogPayload {
  catalog_rev?: number;
  sessions?: SessionMetaRecord[];
  active_turns?: ActiveTurnInfo[];
}

export interface SessionMetaRecord {
  session_id?: string;
  title?: string | null;
  cwd?: string | null;
  pinned?: boolean;
  archived?: boolean;
  updated_at?: number | null;
  session_role?: string | null;
  parent_session_id?: string | null;
  live_state?: string | null;
  message_count?: number | null;
  revision_count?: number | null;
}

/** Formats a Unix-epoch timestamp (seconds or milliseconds) into a compact relative age label. */
export function formatRelativeSessionAge(
  rawTs: string | number | null | undefined,
  nowMs: number = Date.now(),
): string {
  let ms = 0;
  if (typeof rawTs === 'number' && Number.isFinite(rawTs) && rawTs > 0) {
    ms = rawTs > 1_000_000_000_000 ? rawTs : rawTs * 1000;
  } else if (typeof rawTs === 'string' && rawTs.trim()) {
    const num = Number(rawTs.trim());
    if (Number.isFinite(num) && num > 0) {
      ms = num > 1_000_000_000_000 ? num : num * 1000;
    } else {
      const parsed = Date.parse(rawTs.trim());
      if (Number.isFinite(parsed) && parsed > 0) ms = parsed;
    }
  }
  if (ms <= 0) return '';
  const diffSecs = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (diffSecs < 60) return 'just now';
  if (diffSecs < 3600) return `${Math.floor(diffSecs / 60)}m ago`;
  if (diffSecs < 86400) return `${Math.floor(diffSecs / 3600)}h ago`;
  const days = Math.floor(diffSecs / 86400);
  if (days < 30) return `${days}d ago`;
  const months = Math.floor(days / 30);
  return months < 12 ? `${months}mo ago` : `${Math.floor(months / 12)}y ago`;
}

/** Formats optional folded-revision, fork, and relative recency tokens for the drawer subtitle. */
export function formatSessionSubmetaTokens(s: SessionRecord, nowMs: number = Date.now()): string[] {
  const parts: string[] = [];
  const age = formatRelativeSessionAge(s.updated_at ?? s.updatedAt, nowMs);
  if (age) parts.push(age);
  if (typeof s.revisionCount === 'number' && s.revisionCount > 0) {
    parts.push(`${s.revisionCount} rev`);
  } else if (s.sessionRole === 'fork') {
    parts.push('fork');
  }
  if (typeof s.messageCount === 'number' && s.messageCount > 0) {
    parts.push(`${s.messageCount} msgs`);
  }
  return parts;
}

/** Updates `.rs-session-live` and `.rs-session-submeta` inside a session drawer row. */
export function patchSessionLiveAndMetaUi(
  row: HTMLElement,
  s: SessionRecord,
  activeTurn: ActiveTurnInfo | undefined,
  nowMs: number = Date.now(),
): void {
  const liveEl = row.querySelector<HTMLElement>('.rs-session-live');
  if (liveEl) {
    if (activeTurn) {
      const label = activeTurn.label || 'Working…';
      const dot = liveEl.querySelector<HTMLElement>('.rs-live-dot');
      const textSpan = dot?.nextElementSibling as HTMLElement | null;
      if (dot && textSpan) {
        dot.classList.remove('is-live-ok');
        if (textSpan.textContent !== label) textSpan.textContent = label;
      } else {
        const liveHtml = `<span class="rs-live-dot" aria-hidden="true"></span><span>${
          escapeHtml(label)
        }</span>`;
        if (liveEl.innerHTML !== liveHtml) liveEl.innerHTML = liveHtml;
      }
      liveEl.classList.remove('is-live-ok');
      liveEl.hidden = false;
    } else if (s.liveState === 'live_local' || s.liveState === 'live_external') {
      const label = s.liveState === 'live_external' ? 'Live · CLI' : 'Live';
      const title = s.liveState === 'live_external'
        ? 'Session is currently held open by another local CLI/TUI process'
        : 'Session is currently open in Redstart';
      const liveHtml =
        `<span class="rs-live-dot is-live-ok" aria-hidden="true"></span><span>${label}</span>`;
      if (liveEl.innerHTML !== liveHtml) liveEl.innerHTML = liveHtml;
      if (liveEl.title !== title) liveEl.title = title;
      liveEl.classList.add('is-live-ok');
      liveEl.hidden = false;
    } else if (!liveEl.hidden) {
      liveEl.classList.remove('is-live-ok');
      liveEl.hidden = true;
    }
  }

  const subEl = row.querySelector<HTMLElement>('.rs-session-submeta');
  if (subEl) {
    const tokens = formatSessionSubmetaTokens(s, nowMs);
    if (tokens.length > 0) {
      const text = tokens.join(' · ');
      if (subEl.textContent !== text) subEl.textContent = text;
      subEl.hidden = false;
    } else if (!subEl.hidden) {
      subEl.hidden = true;
    }
  }
}

export function matchesLegacySessionFilter(
  s: SessionRecord,
  meta: { archived?: boolean; pinned?: boolean } | undefined,
  filter: string,
  hasActiveTurn: boolean,
): boolean {
  if (filter === 'live') {
    return !meta?.archived && (
      hasActiveTurn ||
      s.liveState === 'active_turn' ||
      s.liveState === 'live_local' ||
      s.liveState === 'live_external'
    );
  }
  if (filter === 'recent' || filter === 'all') return !meta?.archived;
  if (filter === 'pinned') return Boolean(meta?.pinned) && !meta?.archived;
  if (filter === 'archived') return Boolean(meta?.archived);
  return true;
}

export function legacySessionEmptyMessage(filter: string, hasQuery: boolean): string {
  if (hasQuery) {
    return filter === 'pinned' ? 'No matching pinned sessions.' : 'No matching sessions.';
  }
  if (filter === 'pinned') return 'No pinned sessions.';
  if (filter === 'archived') return 'No archived sessions.';
  return 'No sessions yet.';
}

export function selectLegacyRecentSessions(
  matched: readonly SessionRecord[],
  activeSessionId: string | null,
  activeTurns: ReadonlyMap<string, ActiveTurnInfo>,
  recencyScore: (s: SessionRecord) => number,
  recentLimit: number,
): SessionRecord[] {
  const isLive = (s: SessionRecord): boolean =>
    activeTurns.has(s.sessionId) || s.liveState === 'active_turn' ||
    s.liveState === 'live_local' || s.liveState === 'live_external';
  const liveItems = matched.filter(isLive);
  const nonLive = matched.filter((s) => !isLive(s)).sort((a, b) =>
    recencyScore(b) - recencyScore(a)
  );
  const capped = nonLive.slice(0, recentLimit);
  if (
    activeSessionId &&
    !liveItems.some((s) => s.sessionId === activeSessionId) &&
    !capped.some((s) => s.sessionId === activeSessionId)
  ) {
    const current = nonLive.find((s) => s.sessionId === activeSessionId);
    if (current) capped.push(current);
  }
  return [...liveItems, ...capped];
}
