/** Fleet-wide topbar Needs Attention badge overlay and remote-item auto-scope helper. */
import { apiGet } from '@rs/api';
import { $, isRecord } from '@rs/dom';
import { setCrossAgentAttentionCounts } from '@rs/tab_status';

export interface FleetAttentionSummary {
  remoteTotal: number;
  remoteBlocking: number;
  remoteUnread: number;
  hostCount: number;
}

const EMPTY_FLEET_SUMMARY: FleetAttentionSummary = {
  remoteTotal: 0,
  remoteBlocking: 0,
  remoteUnread: 0,
  hostCount: 1,
};

let latestFleet: FleetAttentionSummary = { ...EMPTY_FLEET_SUMMARY };
let lastLocal: { total: number; blocking: number; unread: number } = {
  total: 0,
  blocking: 0,
  unread: 0,
};
let activeFetch: Promise<FleetAttentionSummary> | null = null;
let pendingForce = false;
let resetEpoch = 0;
let lastFetchAt = 0;

const MIN_REFRESH_GAP_MS = 2500;

export function parseFleetInboxSummary(raw: unknown): FleetAttentionSummary {
  if (!isRecord(raw)) return { ...EMPTY_FLEET_SUMMARY };
  const hostCount = typeof raw.host_count === 'number' && Number.isFinite(raw.host_count)
    ? Math.max(1, Math.floor(raw.host_count))
    : 1;
  const items = Array.isArray(raw.items) ? raw.items : [];
  const seen = new Set<string>();
  let remoteTotal = 0;
  let remoteBlocking = 0;
  let remoteUnread = 0;
  for (const entry of items) {
    if (!isRecord(entry) || entry.is_self === true) continue;
    const itemId = typeof entry.id === 'string' ? entry.id.trim() : '';
    if (itemId) {
      const hostId = typeof entry.host_id === 'string' ? entry.host_id.trim() : '';
      const dedupKey = `${hostId}\0${itemId}`;
      if (seen.has(dedupKey)) continue;
      seen.add(dedupKey);
    }
    remoteTotal += 1;
    const kind = typeof entry.kind === 'string' ? entry.kind : '';
    const waitKind = isRecord(entry.parked_wait) && typeof entry.parked_wait.wait_kind === 'string'
      ? entry.parked_wait.wait_kind
      : '';
    if (
      kind === 'permission' ||
      kind === 'elicitation' ||
      kind === 'interrupted_run' ||
      (kind === 'parked_wait' && waitKind === 'human')
    ) {
      remoteBlocking += 1;
    } else if (kind === 'unread_turn') {
      remoteUnread += 1;
    }
  }
  return { remoteTotal, remoteBlocking, remoteUnread, hostCount };
}

export function applyCombinedAttentionBadge(
  local: { total: number; blocking: number; unread: number } = lastLocal,
): void {
  lastLocal = { ...local };
  const total = local.total + latestFleet.remoteTotal;
  const blocking = local.blocking + latestFleet.remoteBlocking;
  const unread = local.unread + latestFleet.remoteUnread;
  setCrossAgentAttentionCounts({ blocking, unread });

  const badge = $('rs-inbox-badge');
  if (badge) {
    badge.hidden = total === 0;
    badge.textContent = total > 99 ? '99+' : (total > 0 ? String(total) : '');
    badge.classList.toggle('is-blocking', blocking > 0);
    badge.classList.toggle('is-unread', blocking === 0 && total > 0);
  }
  const btn = $('rs-inbox-btn');
  if (btn) {
    btn.classList.toggle('has-blocking', blocking > 0);
    btn.classList.toggle('has-unread', blocking === 0 && total > 0);
    if (total > 0 && latestFleet.remoteTotal > 0 && latestFleet.hostCount > 1) {
      btn.title = `Needs attention (${total} across ${latestFleet.hostCount} hosts)`;
    } else {
      btn.title = total > 0 ? `Needs attention (${total})` : 'Needs attention inbox';
    }
  }
}

export function hasRemoteOnlyAttention(): boolean {
  return lastLocal.total === 0 && latestFleet.remoteTotal > 0;
}

export function refreshFleetAttentionBadge(force = false): Promise<FleetAttentionSummary> {
  if (activeFetch) {
    if (force) pendingForce = true;
    return activeFetch;
  }
  const now = Date.now();
  if (!force && now - lastFetchAt < MIN_REFRESH_GAP_MS) {
    return Promise.resolve(latestFleet);
  }
  const myEpoch = resetEpoch;
  activeFetch = (async (): Promise<FleetAttentionSummary> => {
    try {
      do {
        pendingForce = false;
        try {
          const raw = await apiGet<unknown>('/api/fleet/inbox');
          if (myEpoch !== resetEpoch) return latestFleet;
          latestFleet = parseFleetInboxSummary(raw);
          lastFetchAt = Date.now();
          applyCombinedAttentionBadge(lastLocal);
        } catch {
          // Keep prior counts on transient network failure; do not advance lastFetchAt.
        }
      } while (pendingForce && myEpoch === resetEpoch);
    } finally {
      if (myEpoch === resetEpoch) {
        activeFetch = null;
        pendingForce = false;
      }
    }
    return latestFleet;
  })();
  return activeFetch;
}

export function resetFleetAttentionBadgeForTest(): void {
  resetEpoch += 1;
  latestFleet = { ...EMPTY_FLEET_SUMMARY };
  lastLocal = { total: 0, blocking: 0, unread: 0 };
  activeFetch = null;
  pendingForce = false;
  lastFetchAt = 0;
}
