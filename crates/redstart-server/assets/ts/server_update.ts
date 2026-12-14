/** In-place redstart-server self-update check, apply, restart polling, and UI controls. */
import { authHeaders } from '@rs/api';
import { $, getBasePrefix, getErrorMessage, isRecord } from '@rs/dom';
import {
  type AvailableServerUpdate,
  dispatchPanelAction,
  getPanelStoreState,
  PANEL_EFFECT_SLOTS,
  panelEffects,
} from '@rs/panel_store';
import { appHooks, state } from '@rs/state';
import { hasServerCapability } from '@rs/ws_handshake';

export type { AvailableServerUpdate };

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

const BG_CHECK_DELAY_MS = 2_400;
let bgCheckTimer: ReturnType<typeof setTimeout> | null = null;
let restartPollTimer: ReturnType<typeof setTimeout> | null = null;

function clearBgCheckTimer(): void {
  if (bgCheckTimer !== null) {
    clearTimeout(bgCheckTimer);
    bgCheckTimer = null;
  }
}

function clearRestartPollTimer(): void {
  dispatchPanelAction({ type: 'server_update_restart_bumped' });
  panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_RESTART);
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
  return getPanelStoreState().serverUpdate.availableUpdateInfo;
}

export function setAvailableServerUpdateForTest(info: AvailableServerUpdate | null): void {
  dispatchPanelAction({ type: 'server_update_available_set', info });
  state.serverUpdateAvailable = Boolean(info);
}

export function resetServerUpdateForTest(): void {
  clearBgCheckTimer();
  clearRestartPollTimer();
  panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG);
  dispatchPanelAction({ type: 'server_update_reset' });
}

function resetStaleUpdateStatus(): void {
  clearBgCheckTimer();
  panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG);
  state.serverUpdateAvailable = false;
  dispatchPanelAction({ type: 'server_update_available_set', info: null });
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
  panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG);
  const startHadHandshake = Boolean(state.serverHandshake);
  const startVersion = currentHandshakeServerVersion();
  state.serverUpdateAvailable = false;
  dispatchPanelAction({ type: 'server_update_available_set', info: null });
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
      dispatchPanelAction({
        type: 'server_update_available_set',
        info: {
          latestVersion: latestVer,
          currentVersion: curVer || startVersion,
        },
      });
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
  if (
    state.serverUpdateBusy ||
    panelEffects.isInFlight(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG) ||
    !hasServerCapability('self_update')
  ) {
    return;
  }
  const startVersion = currentHandshakeServerVersion();
  if (!startVersion || getPanelStoreState().serverUpdate.lastBgCheckedVersion === startVersion) {
    return;
  }
  dispatchPanelAction({ type: 'server_update_bg_checked_set', version: startVersion });
  await panelEffects.runLatest(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG, async (ctx) => {
    try {
      const res = await fetch(`${getBasePrefix()}/api/server/update/check`, {
        headers: authHeaders(),
        signal: ctx.signal,
      });
      if (!ctx.isCurrent() || state.serverUpdateBusy) return;
      if (!res.ok) return;
      const data = await readJsonRecord(res);
      if (!ctx.isCurrent() || state.serverUpdateBusy) return;
      const curVer = strField(data, 'current_version').trim();
      const latestVer = strField(data, 'latest_version').trim();
      if (isServerUpdateHandshakeStale(true, startVersion, curVer)) return;
      if (
        data.eligible !== false && data.update_available && data.asset_available !== false &&
        latestVer
      ) {
        state.serverUpdateAvailable = true;
        dispatchPanelAction({
          type: 'server_update_available_set',
          info: {
            latestVersion: latestVer,
            currentVersion: curVer || startVersion,
          },
        });
        setServerUpdateBusy(
          false,
          `Update available: v${latestVer} (running v${curVer || startVersion}).`,
        );
        appHooks.evaluateNudgesSoon(600);
      } else {
        state.serverUpdateAvailable = false;
        dispatchPanelAction({ type: 'server_update_available_set', info: null });
        appHooks.syncActiveNudge();
      }
    } catch {
      // Silent background check: ignore transient network/offline/abort failures.
    }
  });
}

export function scheduleBackgroundServerUpdateCheck(delayMs = BG_CHECK_DELAY_MS): void {
  if (!hasServerCapability('self_update')) return;
  const curVer = currentHandshakeServerVersion();
  if (!curVer || getPanelStoreState().serverUpdate.lastBgCheckedVersion === curVer) return;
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
  const myGen = getPanelStoreState().serverUpdate.restartPollGen;
  let sawDown = false;
  let attempts = 0;
  const poll = async (): Promise<void> => {
    if (myGen !== getPanelStoreState().serverUpdate.restartPollGen) return;
    attempts += 1;
    let reloaded = false;
    await panelEffects.runLatest(PANEL_EFFECT_SLOTS.SERVER_UPDATE_RESTART, async (ctx) => {
      let localCtrl: AbortController | null = null;
      let timeoutId: ReturnType<typeof setTimeout> | null = null;
      const forwardAbort = (): void => localCtrl?.abort();
      try {
        let sig: AbortSignal = ctx.signal;
        const hasTimeout = typeof AbortSignal !== 'undefined' &&
          typeof AbortSignal.timeout === 'function';
        if (hasTimeout && typeof AbortSignal.any === 'function') {
          sig = AbortSignal.any([ctx.signal, AbortSignal.timeout(4000)]);
        } else if (hasTimeout && typeof AbortController !== 'undefined') {
          localCtrl = new AbortController();
          if (ctx.signal.aborted) localCtrl.abort();
          else ctx.signal.addEventListener('abort', forwardAbort, { once: true });
          timeoutId = setTimeout(() => localCtrl?.abort(), 4000);
          sig = localCtrl.signal;
        }
        const res = await fetch(`${getBasePrefix()}/healthz`, {
          headers: authHeaders(),
          cache: 'no-store',
          signal: sig,
        });
        if (!ctx.isCurrent() || myGen !== getPanelStoreState().serverUpdate.restartPollGen) return;
        if (res.ok) {
          const body = await readJsonRecord(res);
          if (!ctx.isCurrent() || myGen !== getPanelStoreState().serverUpdate.restartPollGen) {
            return;
          }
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
            reloaded = true;
            globalThis.location.reload();
          }
        } else {
          sawDown = true;
        }
      } catch {
        if (ctx.isCurrent()) sawDown = true;
      } finally {
        if (timeoutId !== null) clearTimeout(timeoutId);
        if (localCtrl) ctx.signal.removeEventListener('abort', forwardAbort);
      }
    });
    if (reloaded || myGen !== getPanelStoreState().serverUpdate.restartPollGen) return;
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
  panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG);
  if (!hasServerCapability('self_update')) {
    state.serverUpdateAvailable = false;
    const msg = 'Self-update is not enabled on this host.';
    setServerUpdateBusy(false, msg);
    onStatus?.(msg);
    return;
  }
  const startVersion = currentHandshakeServerVersion();
  const expectedTarget = getPanelStoreState().serverUpdate.availableUpdateInfo?.latestVersion || '';
  dispatchPanelAction({ type: 'server_update_available_set', info: null });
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
    panelEffects.cancel(PANEL_EFFECT_SLOTS.SERVER_UPDATE_BG);
    state.serverUpdateAvailable = false;
    dispatchPanelAction({ type: 'server_update_available_set', info: null });
    appHooks.syncActiveNudge();
    if (box) box.hidden = true;
    if (applyBtn) applyBtn.hidden = true;
    const statusEl = $('rs-server-update-status');
    if (statusEl) statusEl.textContent = DEFAULT_SERVER_UPDATE_STATUS;
    return;
  }
  if (!state.serverUpdateAvailable) {
    dispatchPanelAction({ type: 'server_update_available_set', info: null });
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
