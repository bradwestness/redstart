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

export interface AvailableServerUpdate {
  latestVersion: string;
  currentVersion: string;
}

const BG_CHECK_DELAY_MS = 2_400;
let availableUpdateInfo: AvailableServerUpdate | null = null;
let bgCheckTimer: ReturnType<typeof setTimeout> | null = null;
let restartPollTimer: ReturnType<typeof setTimeout> | null = null;
let restartPollGen = 0;
let lastBgCheckedVersion = '';
let activeBgCheckToken = 0;
let nextBgCheckToken = 0;
let updateOpSeq = 0;

function clearBgCheckTimer(): void {
  if (bgCheckTimer !== null) {
    clearTimeout(bgCheckTimer);
    bgCheckTimer = null;
  }
}

function clearRestartPollTimer(): void {
  restartPollGen += 1;
  if (restartPollTimer !== null) {
    clearTimeout(restartPollTimer);
    restartPollTimer = null;
  }
}

export function getAvailableServerUpdate(): AvailableServerUpdate | null {
  if (
    !state.serverUpdateAvailable || state.serverUpdateBusy || !hasServerCapability('self_update')
  ) {
    return null;
  }
  return availableUpdateInfo;
}

export function setAvailableServerUpdateForTest(info: AvailableServerUpdate | null): void {
  availableUpdateInfo = info;
  state.serverUpdateAvailable = Boolean(info);
}

export function resetServerUpdateForTest(): void {
  clearBgCheckTimer();
  clearRestartPollTimer();
  availableUpdateInfo = null;
  lastBgCheckedVersion = '';
  activeBgCheckToken = 0;
  updateOpSeq += 1;
}

function resetStaleUpdateStatus(): void {
  clearBgCheckTimer();
  updateOpSeq += 1;
  state.serverUpdateAvailable = false;
  availableUpdateInfo = null;
  setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
  appHooks.syncActiveNudge();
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

export async function checkForServerUpdate(opts?: { force?: boolean }): Promise<void> {
  if (state.serverUpdateBusy) return;
  clearBgCheckTimer();
  updateOpSeq += 1;
  const startHadHandshake = Boolean(state.serverHandshake);
  const startVersion = currentHandshakeServerVersion();
  state.serverUpdateAvailable = false;
  availableUpdateInfo = null;
  appHooks.syncActiveNudge();
  setServerUpdateBusy(true, 'Checking GitHub Releases…');
  try {
    const query = opts?.force ? '?force=1' : '';
    const res = await fetch(`${getBasePrefix()}/api/server/update/check${query}`, {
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
      availableUpdateInfo = {
        latestVersion: latestVer,
        currentVersion: curVer || startVersion,
      };
      setServerUpdateBusy(false, `Update available: v${latestVer} (running v${curVer}).`);
      appHooks.evaluateNudgesSoon(600);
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

/** Silent cached release check used to power contextual server-update nudges without UI noise. */
export async function checkForServerUpdateInBackground(): Promise<void> {
  if (state.serverUpdateBusy || activeBgCheckToken !== 0 || !hasServerCapability('self_update')) {
    return;
  }
  const startVersion = currentHandshakeServerVersion();
  if (!startVersion || lastBgCheckedVersion === startVersion) return;
  const startOpSeq = updateOpSeq;
  const bgToken = ++nextBgCheckToken;
  lastBgCheckedVersion = startVersion;
  activeBgCheckToken = bgToken;
  try {
    const res = await fetch(`${getBasePrefix()}/api/server/update/check`, {
      headers: authHeaders(),
    });
    if (state.serverUpdateBusy || startOpSeq !== updateOpSeq) return;
    if (!res.ok) return;
    const data = await readJsonRecord(res);
    if (state.serverUpdateBusy || startOpSeq !== updateOpSeq) return;
    const curVer = strField(data, 'current_version').trim();
    const latestVer = strField(data, 'latest_version').trim();
    if (isServerUpdateHandshakeStale(true, startVersion, curVer)) return;
    if (
      data.eligible !== false && data.update_available && data.asset_available !== false &&
      latestVer
    ) {
      state.serverUpdateAvailable = true;
      availableUpdateInfo = {
        latestVersion: latestVer,
        currentVersion: curVer || startVersion,
      };
      setServerUpdateBusy(
        false,
        `Update available: v${latestVer} (running v${curVer || startVersion}).`,
      );
      appHooks.evaluateNudgesSoon(600);
    } else {
      state.serverUpdateAvailable = false;
      availableUpdateInfo = null;
      appHooks.syncActiveNudge();
    }
  } catch {
    // Silent background check: ignore transient network/offline failures.
  } finally {
    if (activeBgCheckToken === bgToken) activeBgCheckToken = 0;
  }
}

export function scheduleBackgroundServerUpdateCheck(delayMs = BG_CHECK_DELAY_MS): void {
  if (!hasServerCapability('self_update')) return;
  const curVer = currentHandshakeServerVersion();
  if (!curVer || lastBgCheckedVersion === curVer) return;
  if (bgCheckTimer !== null) clearTimeout(bgCheckTimer);
  bgCheckTimer = setTimeout(() => {
    bgCheckTimer = null;
    void checkForServerUpdateInBackground();
  }, delayMs);
}

export function waitForServerRestartAndReload(
  fromVersion: string,
  targetVersion: string,
  onStatus?: (msg: string) => void,
  onTimeout?: () => void,
): void {
  clearRestartPollTimer();
  const myGen = restartPollGen;
  let sawDown = false;
  let attempts = 0;
  const poll = async (): Promise<void> => {
    if (myGen !== restartPollGen) return;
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
      if (myGen !== restartPollGen) return;
      if (res.ok) {
        const body = await readJsonRecord(res);
        const serverVer = strField(body, 'server_version');
        const versionChanged = Boolean(
          (targetVersion && serverVer === targetVersion && targetVersion !== fromVersion) ||
            (fromVersion && serverVer && serverVer !== fromVersion),
        );
        if (sawDown || versionChanged) {
          clearRestartPollTimer();
          const msg = serverVer
            ? `Server is back online on v${serverVer} — reloading…`
            : 'Server is back online — reloading…';
          setServerUpdateBusy(true, msg);
          onStatus?.(msg);
          return globalThis.location.reload();
        }
      } else {
        sawDown = true;
      }
    } catch {
      sawDown = true;
    }
    if (myGen !== restartPollGen) return;
    if (attempts >= 45) {
      clearRestartPollTimer();
      state.serverUpdateAvailable = false;
      const timeoutMsg =
        'Server restart is taking longer than expected — reload this tab once online.';
      setServerUpdateBusy(false, timeoutMsg);
      onStatus?.(timeoutMsg);
      onTimeout?.();
      return;
    }
    restartPollTimer = setTimeout(() => void poll(), 750);
  };
  restartPollTimer = setTimeout(() => void poll(), 1200);
}

export async function triggerServerSelfUpdate(onStatus?: (msg: string) => void): Promise<void> {
  if (state.serverUpdateBusy) return;
  clearBgCheckTimer();
  updateOpSeq += 1;
  if (!hasServerCapability('self_update')) {
    state.serverUpdateAvailable = false;
    const msg = 'Self-update is not enabled on this host.';
    setServerUpdateBusy(false, msg);
    onStatus?.(msg);
    return;
  }
  const startVersion = currentHandshakeServerVersion();
  const expectedTarget = availableUpdateInfo?.latestVersion || '';
  availableUpdateInfo = null;
  appHooks.syncActiveNudge();
  const startMsg = 'Downloading & verifying latest redstart-server…';
  setServerUpdateBusy(true, startMsg);
  onStatus?.(startMsg);
  try {
    const res = await fetch(`${getBasePrefix()}/api/server/update`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: '{}',
    });
    const data = await readJsonRecord(res);
    if (!res.ok) {
      if (isServerUpdateHandshakeStale(true, startVersion)) return resetStaleUpdateStatus();
      const errMsg = strField(data, 'error') || `Server update failed (HTTP ${res.status}).`;
      setServerUpdateBusy(false, errMsg);
      onStatus?.(errMsg);
      return;
    }
    if (data.restarting) {
      const toVer = strField(data, 'to_version') || expectedTarget;
      const waitMsg = toVer
        ? `Updated to v${toVer} — waiting for server restart…`
        : 'Update installed — waiting for server restart…';
      setServerUpdateBusy(true, waitMsg);
      onStatus?.(waitMsg);
      waitForServerRestartAndReload(
        strField(data, 'from_version') || startVersion,
        toVer,
        onStatus,
      );
    } else {
      state.serverUpdateAvailable = false;
      const doneMsg = strField(data, 'message') || 'Server is already up to date.';
      setServerUpdateBusy(false, doneMsg);
      onStatus?.(doneMsg);
    }
  } catch (err) {
    if (isServerUpdateHandshakeStale(true, startVersion)) return resetStaleUpdateStatus();
    if (err instanceof TypeError || err instanceof SyntaxError) {
      const dropMsg = 'Connection closed during update — waiting for server restart…';
      setServerUpdateBusy(true, dropMsg);
      onStatus?.(dropMsg);
      waitForServerRestartAndReload(startVersion, expectedTarget, onStatus);
      return;
    }
    const errMsg = `Server update failed: ${getErrorMessage(err, 'network error')}`;
    setServerUpdateBusy(false, errMsg);
    onStatus?.(errMsg);
  }
}

export function syncServerSelfUpdateUi(): void {
  const enabled = hasServerCapability('self_update');
  const box = $('rs-server-update-box');
  const checkBtn = $<BoundButtonElement>('rs-server-update-check-btn');
  const applyBtn = $<BoundButtonElement>('rs-server-update-apply-btn');
  if (!enabled) {
    clearBgCheckTimer();
    updateOpSeq += 1;
    state.serverUpdateAvailable = false;
    availableUpdateInfo = null;
    appHooks.syncActiveNudge();
    if (box) box.hidden = true;
    if (applyBtn) applyBtn.hidden = true;
    const statusEl = $('rs-server-update-status');
    if (statusEl) statusEl.textContent = DEFAULT_SERVER_UPDATE_STATUS;
    return;
  }
  if (!state.serverUpdateAvailable) {
    availableUpdateInfo = null;
    appHooks.syncActiveNudge();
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
    checkBtn.addEventListener('click', () => void checkForServerUpdate({ force: true }));
  }
  if (applyBtn && !applyBtn._rsBound) {
    applyBtn._rsBound = true;
    applyBtn.addEventListener('click', () => void triggerServerSelfUpdate());
  }
}

appHooks.syncServerSelfUpdateUi = syncServerSelfUpdateUi;
appHooks.triggerServerSelfUpdate = triggerServerSelfUpdate;
appHooks.scheduleBackgroundServerUpdateCheck = scheduleBackgroundServerUpdateCheck;
