/** Interactive permission / elicitation resolution tracking and session scoping. */
import { $ } from '@rs/dom';
import { dispatchSessionAction } from '@rs/session_store';
import { appHooks, state } from '@rs/state';
import type { PendingInteractiveIdSnapshot, TimelineItem } from '@rs/types';

export function snapshotPendingInteractiveIds(
  sid: string | null | undefined,
): PendingInteractiveIdSnapshot {
  const perms = (sid ? state.pendingPermissions.get(sid) : undefined) ?? [];
  const elicits = (sid ? state.pendingElicitations.get(sid) : undefined) ?? [];
  return {
    perms: new Set(perms.map((p) => p.requestId)),
    elicits: new Set(elicits.map((e) => e.requestId)),
  };
}

/**
 * Drops a restored text-only draft if its content already matches one of the most recent sent user
 * turns in the hydrated session timeline (preventing stale drafts from reappearing after reconnect).
 */
export function pruneAlreadySentDraft(
  sessionId: string | null | undefined,
  items: readonly TimelineItem[],
  recentUserTurns = 5,
): boolean {
  if (!sessionId || !items.length) return false;
  const recentUsers: string[] = [];
  for (let i = items.length - 1; i >= 0 && recentUsers.length < recentUserTurns; i--) {
    const it = items[i];
    if (it && it.type === 'user' && typeof it.body === 'string') {
      const t = it.body.trim();
      if (t) recentUsers.push(t);
    }
  }
  if (!recentUsers.length) return false;
  let pruned = false;
  const saved = state.drafts.get(sessionId);
  if (
    saved && !saved.images.length && !saved.files.length &&
    saved.text.trim() && recentUsers.includes(saved.text.trim())
  ) {
    state.drafts.delete(sessionId);
    pruned = true;
  }
  if (state.sessionId === sessionId && !state.pendingImages.length && !state.pendingFiles.length) {
    const input = $<HTMLTextAreaElement>('rs-prompt-input');
    const cur = input?.value.trim() ?? '';
    if (cur && recentUsers.includes(cur)) {
      if (input) input.value = '';
      state.drafts.delete(sessionId);
      appHooks.syncComposerActionButton();
      pruned = true;
    }
  }
  return pruned;
}

export function unresolvedInteractiveKeys(
  items: readonly TimelineItem[] | null | undefined,
): Set<string> {
  const keys = new Set<string>();
  for (const it of items ?? []) {
    if (!it) continue;
    if (it.type === 'permission' && !it.resolved && it.requestId != null) {
      keys.add(`p:${it.requestId}`);
    } else if (it.type === 'elicitation' && !it.resolved && it.requestId != null) {
      keys.add(`e:${it.requestId}`);
    } else if (it.type === 'auth_required' && !it.resolved) {
      keys.add(`a:${it.id || ''}`);
    }
  }
  return keys;
}

export function hasDroppedUnresolvedInteractive(
  current: readonly TimelineItem[] | null | undefined,
  next: readonly TimelineItem[] | null | undefined,
): boolean {
  const curKeys = unresolvedInteractiveKeys(current);
  if (!curKeys.size) return false;
  const nxtKeys = unresolvedInteractiveKeys(next);
  for (const k of curKeys) {
    if (!nxtKeys.has(k)) return true;
  }
  return false;
}

export function markInteractiveResolved(
  sid: string | null | undefined,
  kind: string,
  id: string | number | null | undefined,
): void {
  if (!sid || id == null) return;
  const key = `${sid}:${kind}:${String(id)}`;
  state.resolvedInteractiveIds.delete(key);
  state.resolvedInteractiveIds.add(key);
  while (state.resolvedInteractiveIds.size > 512) {
    const oldest = state.resolvedInteractiveIds.values().next().value;
    if (oldest !== undefined) state.resolvedInteractiveIds.delete(oldest);
    else break;
  }
}

export function isInteractiveResolved(
  sid: string | null | undefined,
  kind: string,
  id: string | number | null | undefined,
): boolean {
  if (!sid || id == null) return false;
  return state.resolvedInteractiveIds.has(`${sid}:${kind}:${String(id)}`);
}

export function unmarkInteractiveResolved(
  sid: string | null | undefined,
  kind: string,
  id: string | number | null | undefined,
): void {
  if (!sid || id == null) return;
  state.resolvedInteractiveIds.delete(`${sid}:${kind}:${String(id)}`);
}

export function filterResolvedInteractiveItems(
  items: readonly TimelineItem[] | null | undefined,
  sid: string | null | undefined,
): TimelineItem[] {
  if (!Array.isArray(items) || !items.length) return [];
  if (!sid) return items.slice();
  return items.filter((it) => {
    if (it.type === 'permission' && !it.resolved) {
      return !isInteractiveResolved(sid, 'p', it.requestId);
    }
    if (it.type === 'elicitation' && !it.resolved) {
      if (isInteractiveResolved(sid, 'e', it.requestId)) return false;
      if (it.elicitationId && isInteractiveResolved(sid, 'eid', it.elicitationId)) return false;
    }
    return true;
  });
}

export function filterPrunedInteractiveItems(
  items: readonly TimelineItem[] | null | undefined,
  pruned: PendingInteractiveIdSnapshot | null | undefined,
  sid: string | null = null,
): TimelineItem[] {
  let out = Array.isArray(items) ? items.slice() : [];
  if (pruned && (pruned.perms.size || pruned.elicits.size)) {
    out = out.filter((it) => {
      if (it.type === 'permission' && !it.resolved && pruned.perms.has(it.requestId)) return false;
      if (it.type === 'elicitation' && !it.resolved && pruned.elicits.has(it.requestId)) {
        return false;
      }
      return true;
    });
  }
  return sid ? filterResolvedInteractiveItems(out, sid) : out;
}

export function markInteractiveItemsResolvedForSession(
  sid: string | null | undefined,
  matcher: (it: TimelineItem) => boolean,
  resolvedLabel: string,
  onMatch: ((it: TimelineItem) => void) | null = null,
): boolean {
  const markList = (list: TimelineItem[] | null | undefined): boolean => {
    if (!Array.isArray(list)) return false;
    let changed = false;
    for (const it of list) {
      if (it.type !== 'permission' && it.type !== 'elicitation' && it.type !== 'auth_required') {
        continue;
      }
      if (it.resolved) continue;
      if (
        sid &&
        (it.type === 'permission' || it.type === 'elicitation') &&
        it.sessionId &&
        it.sessionId !== sid
      ) {
        continue;
      }
      if (matcher(it)) {
        if (onMatch) onMatch(it);
        it.resolved = resolvedLabel;
        changed = true;
      }
    }
    return changed;
  };
  let changed = false;
  if (!sid || sid === state.sessionId) {
    const itemsChanged = markList(state.items);
    const replayChanged = Boolean(state.isReplaying && markList(state.replayBuffer));
    changed = itemsChanged || replayChanged;
  }
  const bg = sid ? state.sessionCache.get(sid) : undefined;
  if (bg) markList(bg.items);
  return changed;
}

export function resumeWaitingActivityIfIdle(sid: string | null | undefined): void {
  const targetSid = sid || state.sessionId;
  if (!targetSid) return;
  const hasPending = Boolean(
    (state.pendingPermissions.get(targetSid)?.length ?? 0) > 0 ||
      (state.pendingElicitations.get(targetSid)?.length ?? 0) > 0,
  );
  if (hasPending) return;
  const active = state.activeTurns.get(targetSid);
  if (active && active.label === 'Waiting for input…') {
    appHooks.setSessionActiveTurn(targetSid, 'Working…', active.agent_id || state.activeAgentId);
  }
  if (targetSid === state.sessionId && state.activityLabel === 'Waiting for input…') {
    appHooks.setLiveActivity('Working…');
  }
}

export function cancelPendingInteractiveForSession(sid: string | null | undefined): boolean {
  if (!sid) return false;
  let changed = false;
  const markList = (list: TimelineItem[] | null | undefined): void => {
    if (!Array.isArray(list)) return;
    for (const it of list) {
      if (it.type === 'permission' && !it.resolved && (!it.sessionId || it.sessionId === sid)) {
        it.resolved = 'Cancelled';
        markInteractiveResolved(sid, 'p', it.requestId);
        changed = true;
      } else if (
        it.type === 'elicitation' &&
        !it.resolved &&
        (!it.sessionId || it.sessionId === sid)
      ) {
        it.resolved = 'Cancelled';
        markInteractiveResolved(sid, 'e', it.requestId);
        if (it.elicitationId) markInteractiveResolved(sid, 'eid', it.elicitationId);
        changed = true;
      }
    }
  };
  const perms = state.pendingPermissions.get(sid);
  if (Array.isArray(perms) && perms.length) {
    for (const p of perms) markInteractiveResolved(sid, 'p', p.requestId);
    state.pendingPermissions.delete(sid);
    changed = true;
  }
  const elicits = state.pendingElicitations.get(sid);
  if (Array.isArray(elicits) && elicits.length) {
    for (const e of elicits) {
      markInteractiveResolved(sid, 'e', e.requestId);
      if (e.elicitationId) markInteractiveResolved(sid, 'eid', e.elicitationId);
    }
    state.pendingElicitations.delete(sid);
    changed = true;
  }
  if (sid === state.sessionId) {
    markList(state.items);
    if (state.isReplaying) markList(state.replayBuffer);
  }
  const bg = state.sessionCache.get(sid);
  if (bg) markList(bg.items);
  appHooks.clearSessionNeedsInput(sid);
  if (changed && sid === state.sessionId) {
    dispatchSessionAction({ type: 'ws_live_event' });
    appHooks.syncComposerActionButton();
    appHooks.syncTabStatus();
    if (!state.isReplaying) appHooks.renderTimeline();
  }
  return changed;
}
