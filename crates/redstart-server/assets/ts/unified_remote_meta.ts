/** Per-session serialized remote metadata mutations with optimistic patching and rollback. */
import { apiPost } from '@rs/api';
import { getErrorMessage } from '@rs/dom';
import { KeyedFifoQueue } from '@rs/effect_slots';
import type { SessionMetaRecord } from '@rs/types';
import type { FleetSessionsPayload } from '@rs/unified_menu_logic';

export interface RemoteMetaPatch {
  pinned?: boolean;
  archived?: boolean;
}

export interface RemoteMetaSeqState {
  latestSeq: number;
  pinnedSeq: number;
  archivedSeq: number;
}

interface RemoteMetaKeyState extends RemoteMetaSeqState {
  confirmedPinned?: boolean;
  confirmedArchived?: boolean;
  pendingPinned?: boolean;
  pendingArchived?: boolean;
}

export interface RemoteMetaQueueHost {
  getPayload: () => FleetSessionsPayload | null;
  setPayload: (next: FleetSessionsPayload) => void;
  invalidatePendingRefresh: () => void;
  renderSessions: () => void;
  refreshForce: () => void;
  showNotice: (msg: string, durationMs: number) => void;
}

export function patchUnifiedSessionMeta(
  payload: FleetSessionsPayload,
  hostId: string,
  sessionId: string,
  patch: RemoteMetaPatch,
): FleetSessionsPayload {
  return {
    ...payload,
    sessions: payload.sessions.map((item) =>
      !item.is_self && item.host_id === hostId && item.session_id === sessionId
        ? {
          ...item,
          pinned: patch.pinned !== undefined ? patch.pinned : item.pinned,
          archived: patch.archived !== undefined ? patch.archived : item.archived,
        }
        : item
    ),
  };
}

export function resolveRemoteMetaSuccessPatch(
  res: { pinned?: unknown; archived?: unknown },
  patch: RemoteMetaPatch,
  seq: number,
  seqState: RemoteMetaSeqState,
): RemoteMetaPatch {
  const applied: RemoteMetaPatch = {};
  if (
    seq >= seqState.pinnedSeq &&
    (patch.pinned !== undefined || seq === seqState.latestSeq) &&
    typeof res.pinned === 'boolean'
  ) {
    applied.pinned = res.pinned;
  }
  if (
    seq >= seqState.archivedSeq &&
    (patch.archived !== undefined || seq === seqState.latestSeq) &&
    typeof res.archived === 'boolean'
  ) {
    applied.archived = res.archived;
  }
  return applied;
}

export function resolveRemoteMetaRollbackPatch(
  patch: RemoteMetaPatch,
  prev: { pinned?: boolean; archived?: boolean } | undefined,
  seq: number,
  seqState: RemoteMetaSeqState,
): RemoteMetaPatch {
  const rollback: RemoteMetaPatch = {};
  if (patch.pinned !== undefined && seqState.pinnedSeq === seq && prev?.pinned !== undefined) {
    rollback.pinned = prev.pinned;
  }
  if (
    patch.archived !== undefined && seqState.archivedSeq === seq && prev?.archived !== undefined
  ) {
    rollback.archived = prev.archived;
  }
  return rollback;
}

export class RemoteSessionMetaQueue {
  private readonly queue = new KeyedFifoQueue();
  private readonly states = new Map<string, RemoteMetaKeyState>();

  reset(): void {
    this.queue.reset();
    this.states.clear();
  }

  applyPendingOverrides(payload: FleetSessionsPayload): FleetSessionsPayload {
    if (this.states.size === 0) return payload;
    let changed = false;
    const sessions = payload.sessions.map((item) => {
      if (item.is_self) return item;
      const entry = this.states.get(`${item.host_id.trim()}\0${item.session_id.trim()}`);
      if (!entry) return item;
      const nextPinned = entry.pendingPinned !== undefined ? entry.pendingPinned : item.pinned;
      const nextArchived = entry.pendingArchived !== undefined
        ? entry.pendingArchived
        : item.archived;
      if (nextPinned === item.pinned && nextArchived === item.archived) return item;
      changed = true;
      return { ...item, pinned: nextPinned, archived: nextArchived };
    });
    return changed ? { ...payload, sessions } : payload;
  }

  private applyPatch(
    host: RemoteMetaQueueHost,
    hostId: string,
    sessionId: string,
    patch: RemoteMetaPatch,
  ): void {
    const payload = host.getPayload();
    if (!payload || (patch.pinned === undefined && patch.archived === undefined)) return;
    host.setPayload(patchUnifiedSessionMeta(payload, hostId, sessionId, patch));
    host.renderSessions();
  }

  async update(
    host: RemoteMetaQueueHost,
    hostId: string,
    sessionId: string,
    patch: RemoteMetaPatch,
  ): Promise<boolean> {
    const cleanHost = hostId.trim();
    const cleanSid = sessionId.trim();
    if (!cleanHost || !cleanSid || (patch.pinned === undefined && patch.archived === undefined)) {
      return false;
    }
    const key = `${cleanHost}\0${cleanSid}`;
    let entry = this.states.get(key);
    if (!entry) {
      const existing = host.getPayload()?.sessions.find(
        (item) => !item.is_self && item.host_id === cleanHost && item.session_id === cleanSid,
      );
      entry = {
        latestSeq: 0,
        pinnedSeq: 0,
        archivedSeq: 0,
        confirmedPinned: existing?.pinned,
        confirmedArchived: existing?.archived,
      };
      this.states.set(key, entry);
    }
    const seq = entry.latestSeq + 1;
    entry.latestSeq = seq;
    if (patch.pinned !== undefined) {
      entry.pinnedSeq = seq;
      entry.pendingPinned = patch.pinned;
    }
    if (patch.archived !== undefined) {
      entry.archivedSeq = seq;
      entry.pendingArchived = patch.archived;
    }

    host.invalidatePendingRefresh();
    if (host.getPayload()) {
      this.applyPatch(host, cleanHost, cleanSid, patch);
    }

    const activeEntry = entry;
    return await this.queue.enqueue(
      key,
      async (ctx): Promise<boolean> => {
        let shouldRefresh = false;
        try {
          const res = await apiPost<SessionMetaRecord>('/api/fleet/sessions/meta', {
            host_id: cleanHost,
            session_id: cleanSid,
            ...patch,
          });
          if (!ctx.isCurrent()) return false;
          if (res) {
            if (typeof res.pinned === 'boolean') activeEntry.confirmedPinned = res.pinned;
            else if (patch.pinned !== undefined) activeEntry.confirmedPinned = patch.pinned;
            if (typeof res.archived === 'boolean') activeEntry.confirmedArchived = res.archived;
            else if (patch.archived !== undefined) activeEntry.confirmedArchived = patch.archived;
            const successPatch = resolveRemoteMetaSuccessPatch(res, patch, seq, activeEntry);
            if (successPatch.pinned !== undefined) activeEntry.pendingPinned = successPatch.pinned;
            if (successPatch.archived !== undefined) {
              activeEntry.pendingArchived = successPatch.archived;
            }
            if (activeEntry.latestSeq === seq) host.invalidatePendingRefresh();
            this.applyPatch(host, cleanHost, cleanSid, successPatch);
          } else {
            if (patch.pinned !== undefined) activeEntry.confirmedPinned = patch.pinned;
            if (patch.archived !== undefined) activeEntry.confirmedArchived = patch.archived;
            if (activeEntry.latestSeq === seq) host.invalidatePendingRefresh();
          }
          shouldRefresh = activeEntry.latestSeq === seq;
          return true;
        } catch (err) {
          if (ctx.isCurrent()) {
            const rollbackPatch = resolveRemoteMetaRollbackPatch(
              patch,
              { pinned: activeEntry.confirmedPinned, archived: activeEntry.confirmedArchived },
              seq,
              activeEntry,
            );
            if (patch.pinned !== undefined && activeEntry.pinnedSeq === seq) {
              activeEntry.pendingPinned = undefined;
            }
            if (patch.archived !== undefined && activeEntry.archivedSeq === seq) {
              activeEntry.pendingArchived = undefined;
            }
            if (activeEntry.latestSeq === seq) host.invalidatePendingRefresh();
            this.applyPatch(host, cleanHost, cleanSid, rollbackPatch);
            host.showNotice(
              `Could not update remote session: ${getErrorMessage(err, 'peer unavailable')}`,
              4500,
            );
            shouldRefresh = activeEntry.latestSeq === seq;
          }
          return false;
        } finally {
          if (
            ctx.isCurrent() && this.states.get(key) === activeEntry &&
            activeEntry.latestSeq === seq
          ) {
            this.states.delete(key);
          }
          if (shouldRefresh && ctx.isCurrent() && this.states.size === 0) {
            host.refreshForce();
          }
        }
      },
      () => false,
    );
  }
}
