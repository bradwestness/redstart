/** In-place redstart-server self-update check, apply, restart polling, and UI controls. */
import { authHeaders } from '@rs/api';
import { $, getBasePrefix, getErrorMessage, isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import { hasServerCapability } from '@rs/ws_handshake';

export const DEFAULT_SERVER_UPDATE_STATUS = 'In-place updates are enabled on this host.';

interface BoundButtonElement extends HTMLButtonElement {
  _rsBound?: boolean;
}

const strField = (obj: Record<string, unknown>, key: string): string => {
  const val = obj[key];
  return typeof val === 'string' ? val : '';
};

async function readJsonRecord(res: Response): Promise<Record<string, unknown>> {
  const raw: unknown = await res.json().catch(() => ({}));
  return isRecord(raw) ? raw : {};
}

function resetStaleUpdateStatus(): void {
  state.serverUpdateAvailable = false;
  setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
}

export function currentHandshakeServerVersion(): string {
  return state.serverHandshake?.serverVersion || '';
}

export function isServerUpdateHandshakeStale(
  startHadHandshake: boolean,
  startVersion: string,
  responseCurrentVersion = '',
): boolean {
  if (!hasServerCapability('self_update')) return true;
  const currentVersion = currentHandshakeServerVersion();
  if (startHadHandshake && currentVersion !== startVersion) return true;
  return Boolean(
    responseCurrentVersion && currentVersion && responseCurrentVersion !== currentVersion,
  );
}

export function setServerUpdateBusy(busy: boolean, message?: string): void {
  state.serverUpdateBusy = Boolean(busy);
  const statusEl = $('rs-server-update-status');
  const checkBtn = $<HTMLButtonElement>('rs-server-update-check-btn');
  const applyBtn = $<HTMLButtonElement>('rs-server-update-apply-btn');
  if (statusEl && typeof message === 'string') statusEl.textContent = message;
  if (checkBtn) checkBtn.disabled = state.serverUpdateBusy;
  if (applyBtn) {
    applyBtn.hidden = !state.serverUpdateAvailable || !hasServerCapability('self_update');
    applyBtn.disabled = state.serverUpdateBusy;
  }
}

export async function checkForServerUpdate(): Promise<void> {
  if (state.serverUpdateBusy) return;
  const startHadHandshake = Boolean(state.serverHandshake);
  const startVersion = currentHandshakeServerVersion();
  state.serverUpdateAvailable = false;
  setServerUpdateBusy(true, 'Checking GitHub Releases…');
  try {
    const res = await fetch(`${getBasePrefix()}/api/server/update/check`, {
      headers: authHeaders(),
    });
    const data = await readJsonRecord(res);
    const curVer = strField(data, 'current_version');
    const latestVer = strField(data, 'latest_version');
    const responseVersion = res.ok ? curVer.trim() : '';
    if (isServerUpdateHandshakeStale(startHadHandshake, startVersion, responseVersion)) {
      return resetStaleUpdateStatus();
    }
    if (!res.ok) {
      return setServerUpdateBusy(
        false,
        strField(data, 'error') || `Update check failed (HTTP ${res.status}).`,
      );
    }
    if (data.eligible === false) {
      const reason = strField(data, 'reason') || 'Self-update is not enabled on this host.';
      const msg = data.update_available && latestVer
        ? `Update available: v${latestVer} (running v${curVer}). ${reason}`
        : reason;
      return setServerUpdateBusy(false, msg);
    }
    if (data.update_available && data.asset_available !== false && latestVer) {
      state.serverUpdateAvailable = true;
      setServerUpdateBusy(false, `Update available: v${latestVer} (running v${curVer}).`);
    } else if (latestVer && data.asset_available === false) {
      setServerUpdateBusy(false, `Release v${latestVer} has no prebuilt binary for this host.`);
    } else if (latestVer) {
      setServerUpdateBusy(false, `Server is up to date (v${curVer}).`);
    } else {
      setServerUpdateBusy(false, 'No tagged server release found yet.');
    }
  } catch (err) {
    if (isServerUpdateHandshakeStale(startHadHandshake, startVersion)) {
      return resetStaleUpdateStatus();
    }
    setServerUpdateBusy(false, `Update check failed: ${getErrorMessage(err, 'network error')}`);
  }
}

export function waitForServerRestartAndReload(fromVersion: string, targetVersion: string): void {
  let sawDown = false;
  let attempts = 0;
  const poll = async (): Promise<void> => {
    attempts += 1;
    try {
      const sig = typeof AbortSignal !== 'undefined' && typeof AbortSignal.timeout === 'function'
        ? AbortSignal.timeout(4000)
        : undefined;
      const res = await fetch(`${getBasePrefix()}/healthz`, {
        headers: authHeaders(),
        cache: 'no-store',
        signal: sig,
      });
      if (res.ok) {
        const body = await readJsonRecord(res);
        const versionChanged = Boolean(
          targetVersion && body.server_version === targetVersion && targetVersion !== fromVersion,
        );
        if (sawDown || versionChanged) return globalThis.location.reload();
      } else {
        sawDown = true;
      }
    } catch {
      sawDown = true;
    }
    if (attempts >= 38) {
      state.serverUpdateAvailable = false;
      return setServerUpdateBusy(
        false,
        'Server restart is taking longer than expected — reload this tab once online.',
      );
    }
    setTimeout(() => void poll(), 750);
  };
  setTimeout(() => void poll(), 1500);
}

export async function triggerServerSelfUpdate(): Promise<void> {
  if (state.serverUpdateBusy) return;
  if (!hasServerCapability('self_update')) {
    state.serverUpdateAvailable = false;
    return setServerUpdateBusy(false, 'Self-update is not enabled on this host.');
  }
  const startVersion = currentHandshakeServerVersion();
  setServerUpdateBusy(true, 'Downloading & verifying latest redstart-server…');
  try {
    const res = await fetch(`${getBasePrefix()}/api/server/update`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: '{}',
    });
    const data = await readJsonRecord(res);
    if (!res.ok) {
      if (isServerUpdateHandshakeStale(true, startVersion)) return resetStaleUpdateStatus();
      return setServerUpdateBusy(
        false,
        strField(data, 'error') || `Server update failed (HTTP ${res.status}).`,
      );
    }
    if (data.restarting) {
      const toVer = strField(data, 'to_version');
      setServerUpdateBusy(true, `Updated to v${toVer} — waiting for server restart…`);
      waitForServerRestartAndReload(strField(data, 'from_version'), toVer);
    } else {
      state.serverUpdateAvailable = false;
      setServerUpdateBusy(false, strField(data, 'message') || 'Server is already up to date.');
    }
  } catch (err) {
    if (isServerUpdateHandshakeStale(true, startVersion)) return resetStaleUpdateStatus();
    setServerUpdateBusy(false, `Server update failed: ${getErrorMessage(err, 'network error')}`);
  }
}

export function syncServerSelfUpdateUi(): void {
  const enabled = hasServerCapability('self_update');
  const box = $('rs-server-update-box');
  const checkBtn = $<BoundButtonElement>('rs-server-update-check-btn');
  const applyBtn = $<BoundButtonElement>('rs-server-update-apply-btn');
  if (!enabled) {
    state.serverUpdateAvailable = false;
    if (box) box.hidden = true;
    if (applyBtn) applyBtn.hidden = true;
    const statusEl = $('rs-server-update-status');
    if (statusEl) statusEl.textContent = DEFAULT_SERVER_UPDATE_STATUS;
    return;
  }
  if (!box) return;
  box.hidden = false;
  if (applyBtn) {
    applyBtn.hidden = !state.serverUpdateAvailable;
    applyBtn.disabled = Boolean(state.serverUpdateBusy);
  }
  if (checkBtn) checkBtn.disabled = Boolean(state.serverUpdateBusy);
  if (checkBtn && !checkBtn._rsBound) {
    checkBtn._rsBound = true;
    checkBtn.addEventListener('click', () => void checkForServerUpdate());
  }
  if (applyBtn && !applyBtn._rsBound) {
    applyBtn._rsBound = true;
    applyBtn.addEventListener('click', () => void triggerServerSelfUpdate());
  }
}

appHooks.syncServerSelfUpdateUi = syncServerSelfUpdateUi;
