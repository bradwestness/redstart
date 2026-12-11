/** Fleet/Hosts rolling & per-host update dispatch with post-restart polling and UI refresh. */
import { apiGet, apiPost } from '@rs/api';
import { getErrorMessage } from '@rs/dom';
import { waitForServerRestartAndReload } from '@rs/server_update';
import { state } from '@rs/state';

const PEER_UPDATE_POLL_MS = 2_500;
const PEER_UPDATE_MAX_WAIT_MS = 90_000;

let peerUpdatePollTimer: ReturnType<typeof setTimeout> | null = null;
let peerUpdatePollGen = 0;

export interface FleetUpdateTriggerOptions {
  hostId: string;
  hostName: string;
  isSelfSingle: boolean;
  includeSelf: boolean;
  fromVersion: string;
  targetVersion: string;
  peerVersions?: Record<string, { fromVersion: string; targetVersion: string }>;
  onStatus: (msg: string) => void;
  onRefreshHosts: (checkUpdates?: boolean) => void;
  onSettled?: () => void;
}

interface FleetHealthPollHost {
  host_id: string;
  host_name: string;
  online: boolean;
  is_self?: boolean;
  server_version?: string | null;
  update_available?: boolean;
}

interface PeerUpdateTarget {
  hostId: string;
  hostName: string;
  fromVersion: string;
  targetVersion: string;
  sawDown: boolean;
}

export function stopPeerUpdatePoll(): void {
  peerUpdatePollGen += 1;
  if (peerUpdatePollTimer !== null) {
    clearTimeout(peerUpdatePollTimer);
    peerUpdatePollTimer = null;
  }
}

function isPeerSettled(h: FleetHealthPollHost, t: PeerUpdateTarget): boolean {
  if (!h.online) return false;
  const ver = h.server_version || '';
  if (t.targetVersion && ver === t.targetVersion && t.targetVersion !== t.fromVersion) return true;
  if (t.fromVersion && ver && ver !== t.fromVersion) return true;
  return t.sawDown && h.update_available === false;
}

function pollUpdatedPeers(
  targets: PeerUpdateTarget[],
  onStatus: (msg: string) => void,
  onRefreshHosts: (checkUpdates?: boolean) => void,
): void {
  stopPeerUpdatePoll();
  if (!targets.length) return;
  const myGen = peerUpdatePollGen;
  const deadline = Date.now() + PEER_UPDATE_MAX_WAIT_MS;
  const remaining = new Map(targets.map((t) => [t.hostId, t]));

  const tick = async (): Promise<void> => {
    if (myGen !== peerUpdatePollGen) return;
    if (Date.now() > deadline) {
      stopPeerUpdatePoll();
      const names = Array.from(remaining.values()).map((t) => t.hostName).join(', ');
      onStatus(`Update still in progress on ${names} — refresh Hosts shortly.`);
      onRefreshHosts(false);
      return;
    }
    try {
      const health = await apiGet<{ hosts?: FleetHealthPollHost[] }>('/api/fleet/health');
      if (myGen !== peerUpdatePollGen) return;
      for (const h of health?.hosts || []) {
        const target = remaining.get(h.host_id);
        if (!target) continue;
        if (!h.online) target.sawDown = true;
        else if (isPeerSettled(h, target)) remaining.delete(h.host_id);
      }
      if (remaining.size === 0) {
        stopPeerUpdatePoll();
        onStatus(`Updated ${targets.map((t) => t.hostName).join(', ')} — back online.`);
        onRefreshHosts();
        return;
      }
    } catch {
      // Keep polling until deadline.
    }
    if (myGen === peerUpdatePollGen) {
      peerUpdatePollTimer = setTimeout(() => void tick(), PEER_UPDATE_POLL_MS);
    }
  };
  peerUpdatePollTimer = setTimeout(() => void tick(), PEER_UPDATE_POLL_MS);
}

export async function triggerFleetHostUpdate(opts: FleetUpdateTriggerOptions): Promise<void> {
  const { hostId, hostName, isSelfSingle, includeSelf, fromVersion, targetVersion } = opts;
  const opGen = peerUpdatePollGen;
  opts.onStatus(
    hostName ? `Updating ${hostName}…` : 'Starting rolling update across outdated hosts…',
  );
  try {
    const payload: Record<string, unknown> = { include_self: includeSelf };
    if (hostId) payload.host_id = hostId;
    const res = await apiPost<{
      results?: Array<{
        host_id?: string;
        host_name?: string;
        ok?: boolean;
        status?: string;
        detail?: string;
      }>;
    }>('/api/fleet/update', payload);
    const results = Array.isArray(res?.results) ? res.results : [];
    const updating = results.filter((r) => r.status === 'updating');
    const selfHostId = state.serverHandshake?.hostId || '';
    const selfUpdating = isSelfSingle ? updating.length > 0 : (includeSelf &&
      updating.some((r) =>
        selfHostId ? r.host_id === selfHostId : r === results[results.length - 1]
      ));
    if (includeSelf && selfUpdating) {
      opts.onStatus(
        targetVersion
          ? `Updated to v${targetVersion} — waiting for server restart…`
          : 'Update installed — waiting for server restart…',
      );
      waitForServerRestartAndReload(fromVersion, targetVersion, opts.onStatus, opts.onSettled);
      return;
    }
    if (opGen !== peerUpdatePollGen) {
      opts.onSettled?.();
      return;
    }
    if (updating.length > 0) {
      const targets: PeerUpdateTarget[] = updating
        .filter((r): r is { host_id: string; host_name?: string } => Boolean(r.host_id))
        .map((r) => {
          const known = opts.peerVersions?.[r.host_id];
          return {
            hostId: r.host_id,
            hostName: r.host_name || hostName || r.host_id,
            fromVersion: r.host_id === hostId ? fromVersion : (known?.fromVersion || ''),
            targetVersion: r.host_id === hostId ? targetVersion : (known?.targetVersion || ''),
            sawDown: false,
          };
        });
      opts.onStatus(
        `Updating ${targets.map((t) => t.hostName).join(', ')} — waiting for restart…`,
      );
      pollUpdatedPeers(targets, opts.onStatus, opts.onRefreshHosts);
      return;
    }
    const hadFailure = results.some((r) => r.ok === false);
    const summary = results.length
      ? results
        .map((r) => `${r.host_name || r.host_id || 'host'}: ${r.detail || r.status || 'done'}`)
        .join(' · ')
      : 'No hosts needed updates.';
    opts.onStatus(summary);
    opts.onSettled?.();
    opts.onRefreshHosts(hadFailure);
  } catch (err) {
    if (includeSelf && (err instanceof TypeError || err instanceof SyntaxError)) {
      opts.onStatus('Connection closed during update — waiting for server restart…');
      waitForServerRestartAndReload(fromVersion, targetVersion, opts.onStatus, opts.onSettled);
      return;
    }
    if (opGen === peerUpdatePollGen) {
      opts.onStatus(`Update failed: ${getErrorMessage(err, 'network error')}`);
    }
    opts.onSettled?.();
    throw err;
  }
}
