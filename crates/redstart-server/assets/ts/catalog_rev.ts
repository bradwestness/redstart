/** Monotonic server catalog revision tracking and `session_catalog_changed` push handling. */
import { isRecord } from '@rs/dom';
import type { SessionRecord } from '@rs/types';

export interface CatalogSessionDelta {
  session_id: string;
  title?: string | null;
  cwd?: string | null;
  updated_at?: number;
  pinned?: boolean;
  archived?: boolean;
  live_state?: string | null;
}

export interface CatalogChangedPush {
  rev: number;
  reason: string;
  agentId: string | null;
  hostId: string | null;
  sessionId: string | null;
  session: CatalogSessionDelta | null;
}

export interface CatalogPushDecision {
  stale: boolean;
  shouldRefreshCatalog: boolean;
  shouldSyncActiveTurns: boolean;
  shouldRefreshAttention: boolean;
}

export interface CatalogRevTrackerState {
  resetGen: number;
  appliedCatalogRev: number;
  appliedFleetCatalogRev: number;
  appliedSnapshotRev: number;
  appliedSnapshotSessionId: string | null;
  highestPushRev: number;
}

const tracker: CatalogRevTrackerState = {
  resetGen: 0,
  appliedCatalogRev: 0,
  appliedFleetCatalogRev: 0,
  appliedSnapshotRev: 0,
  appliedSnapshotSessionId: null,
  highestPushRev: 0,
};

const isResetGenCurrent = (expectedResetGen?: number): boolean =>
  expectedResetGen === undefined || expectedResetGen === tracker.resetGen;

/** Parses an optional server `catalog_rev` field (`0` when absent or invalid). */
export function parseCatalogRev(raw: unknown): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw <= 0) return 0;
  return Math.floor(raw);
}

/** Returns true unless `incomingRev` is strictly older than `appliedRev` (0 = legacy server). */
export function shouldAcceptCatalogRev(incomingRev: number, appliedRev: number): boolean {
  return incomingRev <= 0 || incomingRev >= appliedRev;
}

export function resetCatalogRevs(): void {
  tracker.resetGen += 1;
  tracker.appliedCatalogRev = 0;
  tracker.appliedFleetCatalogRev = 0;
  tracker.appliedSnapshotRev = 0;
  tracker.appliedSnapshotSessionId = null;
  tracker.highestPushRev = 0;
}

export function getCatalogRevResetGen(): number {
  return tracker.resetGen;
}

export function beginSnapshotSession(sessionId: string | null): void {
  tracker.appliedSnapshotSessionId = sessionId;
  tracker.appliedSnapshotRev = 0;
}

export function getCatalogRevSnapshot(): Readonly<CatalogRevTrackerState> {
  return { ...tracker };
}

export function acceptCatalogResponseRev(
  incomingRev: number,
  expectedResetGen?: number,
): boolean {
  if (!isResetGenCurrent(expectedResetGen)) return false;
  if (!shouldAcceptCatalogRev(incomingRev, tracker.appliedCatalogRev)) return false;
  if (incomingRev > tracker.appliedCatalogRev) tracker.appliedCatalogRev = incomingRev;
  return true;
}

export function acceptFleetResponseRev(
  incomingRev: number,
  expectedResetGen?: number,
): boolean {
  if (!isResetGenCurrent(expectedResetGen)) return false;
  if (!shouldAcceptCatalogRev(incomingRev, tracker.appliedFleetCatalogRev)) return false;
  if (incomingRev > tracker.appliedFleetCatalogRev) tracker.appliedFleetCatalogRev = incomingRev;
  return true;
}

export function acceptSnapshotResponseRev(
  sessionId: string,
  incomingRev: number,
  expectedResetGen?: number,
): boolean {
  if (!isResetGenCurrent(expectedResetGen)) return false;
  if (tracker.appliedSnapshotSessionId !== sessionId) {
    tracker.appliedSnapshotSessionId = sessionId;
    tracker.appliedSnapshotRev = 0;
  }
  if (!shouldAcceptCatalogRev(incomingRev, tracker.appliedSnapshotRev)) return false;
  if (incomingRev > tracker.appliedSnapshotRev) tracker.appliedSnapshotRev = incomingRev;
  return true;
}

const optTrimmed = (raw: unknown): string | null =>
  typeof raw === 'string' && raw.trim() ? raw.trim() : null;

function parseSessionDelta(raw: unknown): CatalogSessionDelta | null {
  if (!isRecord(raw)) return null;
  const sid = optTrimmed(raw.session_id);
  if (!sid) return null;
  const delta: CatalogSessionDelta = { session_id: sid };
  if (typeof raw.title === 'string' || raw.title === null) delta.title = raw.title;
  if (typeof raw.cwd === 'string' || raw.cwd === null) delta.cwd = raw.cwd;
  if (typeof raw.updated_at === 'number' && Number.isFinite(raw.updated_at)) {
    delta.updated_at = raw.updated_at;
  }
  if (typeof raw.pinned === 'boolean') delta.pinned = raw.pinned;
  if (typeof raw.archived === 'boolean') delta.archived = raw.archived;
  if (typeof raw.live_state === 'string' || raw.live_state === null) {
    delta.live_state = raw.live_state;
  }
  return delta;
}

/** Parses `redstart/phone_action` params for `action === 'session_catalog_changed'`. */
export function parseCatalogChangedPush(params: Record<string, unknown>): CatalogChangedPush {
  return {
    rev: parseCatalogRev(params.rev),
    reason: optTrimmed(params.reason) ?? 'unknown',
    agentId: optTrimmed(params.agentId),
    hostId: optTrimmed(params.hostId),
    sessionId: optTrimmed(params.sessionId),
    session: parseSessionDelta(params.session),
  };
}

/** Records a push revision and returns which refresh actions should run (dropping stale pushes). */
export function evaluateCatalogChangedPush(push: CatalogChangedPush): CatalogPushDecision {
  if (push.rev > 0 && push.rev <= tracker.highestPushRev) {
    return {
      stale: true,
      shouldRefreshCatalog: false,
      shouldSyncActiveTurns: false,
      shouldRefreshAttention: false,
    };
  }
  if (push.rev > tracker.highestPushRev) tracker.highestPushRev = push.rev;
  const shouldRefreshCatalog = push.rev === 0 ||
    push.rev > tracker.appliedCatalogRev ||
    push.rev > tracker.appliedFleetCatalogRev;
  const isTurnLifecycle = push.reason === 'turn_started' ||
    push.reason === 'turn_finished' ||
    push.reason === 'child_reset';
  return {
    stale: false,
    shouldRefreshCatalog,
    shouldSyncActiveTurns: isTurnLifecycle,
    shouldRefreshAttention: isTurnLifecycle,
  };
}

export interface CatalogPushCallbacks {
  activeAgentId: string | null;
  upsertLocalSession: (
    sessionId: string,
    patch: Partial<SessionRecord>,
    bumpRecency: boolean,
  ) => void;
  patchLocalMeta: (delta: CatalogSessionDelta) => void;
  refreshSessions: (forceUnified: boolean) => void;
  syncActiveTurns: () => void;
  refreshAttentionInbox: () => void;
}

/** Handles one `session_catalog_changed` WS push: drops stale revisions, applies optimistic deltas,
 * and triggers authoritative catalog/turn refreshes when newer than applied revisions. */
export function handleCatalogChangedPush(
  params: Record<string, unknown>,
  cb: CatalogPushCallbacks,
): CatalogPushDecision {
  const push = parseCatalogChangedPush(params);
  const decision = evaluateCatalogChangedPush(push);
  if (decision.stale) return decision;
  if (push.session && !push.hostId) {
    const matchesAgent = !push.agentId || push.agentId === cb.activeAgentId;
    if (push.reason === 'session_created' && matchesAgent) {
      cb.upsertLocalSession(
        push.session.session_id,
        {
          cwd: push.session.cwd ?? undefined,
          title: push.session.title ?? undefined,
          updated_at: push.session.updated_at,
          liveState: push.session.live_state ?? 'live_local',
        },
        true,
      );
    } else if (push.reason === 'meta_updated') {
      cb.patchLocalMeta(push.session);
    }
  }
  if (decision.shouldRefreshCatalog) cb.refreshSessions(true);
  if (decision.shouldSyncActiveTurns) cb.syncActiveTurns();
  if (decision.shouldRefreshAttention) cb.refreshAttentionInbox();
  return decision;
}
