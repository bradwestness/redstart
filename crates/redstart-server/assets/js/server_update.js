const DEFAULT_SERVER_UPDATE_STATUS = 'In-place updates are enabled on this host.';

function currentHandshakeServerVersion() {
  return (state.serverHandshake && state.serverHandshake.serverVersion) || '';
}

function isServerUpdateHandshakeStale(startHadHandshake, startVersion, responseCurrentVersion = '') {
  if (!hasServerCapability('self_update')) return true;
  const currentVersion = currentHandshakeServerVersion();
  if (startHadHandshake && currentVersion !== startVersion) return true;
  if (responseCurrentVersion && currentVersion && responseCurrentVersion !== currentVersion) return true;
  return false;
}

function setServerUpdateBusy(busy, message) {
  state.serverUpdateBusy = Boolean(busy);
  const statusEl = $('rs-server-update-status');
  const checkBtn = $('rs-server-update-check-btn');
  const applyBtn = $('rs-server-update-apply-btn');
  if (statusEl && typeof message === 'string') statusEl.textContent = message;
  if (checkBtn) checkBtn.disabled = state.serverUpdateBusy;
  if (applyBtn) {
    applyBtn.hidden = !state.serverUpdateAvailable || !hasServerCapability('self_update');
    applyBtn.disabled = state.serverUpdateBusy;
  }
}

async function checkForServerUpdate() {
  if (state.serverUpdateBusy) return;
  const startHadHandshake = Boolean(state.serverHandshake);
  const startVersion = currentHandshakeServerVersion();
  state.serverUpdateAvailable = false;
  setServerUpdateBusy(true, 'Checking GitHub Releases…');
  try {
    const res = await fetch(`${basePrefix}/api/server/update/check`, { headers: authHeaders() });
    const data = await res.json().catch(() => ({}));
    const responseVersion = res.ok && typeof data.current_version === 'string' ? data.current_version.trim() : '';
    if (isServerUpdateHandshakeStale(startHadHandshake, startVersion, responseVersion)) {
      state.serverUpdateAvailable = false;
      return setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
    }
    if (!res.ok) return setServerUpdateBusy(false, data.error || `Update check failed (HTTP ${res.status}).`);
    if (data.eligible === false) {
      const reason = data.reason || 'Self-update is not enabled on this host.';
      const msg = data.update_available && data.latest_version
        ? `Update available: v${data.latest_version} (running v${data.current_version}). ${reason}`
        : reason;
      return setServerUpdateBusy(false, msg);
    }
    if (data.update_available && data.asset_available !== false && data.latest_version) {
      state.serverUpdateAvailable = true;
      setServerUpdateBusy(false, `Update available: v${data.latest_version} (running v${data.current_version}).`);
    } else if (data.latest_version && data.asset_available === false) {
      setServerUpdateBusy(false, `Release v${data.latest_version} has no prebuilt binary for this host.`);
    } else if (data.latest_version) {
      setServerUpdateBusy(false, `Server is up to date (v${data.current_version}).`);
    } else {
      setServerUpdateBusy(false, 'No tagged server release found yet.');
    }
  } catch (err) {
    if (isServerUpdateHandshakeStale(startHadHandshake, startVersion)) {
      state.serverUpdateAvailable = false;
      return setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
    }
    setServerUpdateBusy(false, `Update check failed: ${err && err.message ? err.message : 'network error'}`);
  }
}

function waitForServerRestartAndReload(fromVersion, targetVersion) {
  let sawDown = false;
  let attempts = 0;
  const poll = async () => {
    attempts += 1;
    try {
      const sig = typeof AbortSignal !== 'undefined' && AbortSignal.timeout ? AbortSignal.timeout(4000) : undefined;
      const res = await fetch(`${basePrefix}/healthz`, { headers: authHeaders(), cache: 'no-store', signal: sig });
      if (res.ok) {
        const body = await res.json().catch(() => ({}));
        const versionChanged = Boolean(targetVersion && body.server_version === targetVersion && targetVersion !== fromVersion);
        if (sawDown || versionChanged) { window.location.reload(); return; }
      } else { sawDown = true; }
    } catch { sawDown = true; }
    if (attempts >= 38) {
      state.serverUpdateAvailable = false;
      setServerUpdateBusy(false, 'Server restart is taking longer than expected — reload this tab once online.');
      return;
    }
    setTimeout(poll, 750);
  };
  setTimeout(poll, 1500);
}

async function triggerServerSelfUpdate() {
  if (state.serverUpdateBusy) return;
  if (!hasServerCapability('self_update')) {
    state.serverUpdateAvailable = false;
    return setServerUpdateBusy(false, 'Self-update is not enabled on this host.');
  }
  const startVersion = currentHandshakeServerVersion();
  setServerUpdateBusy(true, 'Downloading & verifying latest redstart-server…');
  try {
    const res = await fetch(`${basePrefix}/api/server/update`, {
      method: 'POST', headers: { 'Content-Type': 'application/json', ...authHeaders() }, body: '{}',
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      if (isServerUpdateHandshakeStale(true, startVersion)) {
        state.serverUpdateAvailable = false;
        return setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
      }
      return setServerUpdateBusy(false, data.error || `Server update failed (HTTP ${res.status}).`);
    }
    if (data.restarting) {
      setServerUpdateBusy(true, `Updated to v${data.to_version || ''} — waiting for server restart…`);
      waitForServerRestartAndReload(data.from_version || '', data.to_version || '');
    } else {
      state.serverUpdateAvailable = false;
      setServerUpdateBusy(false, data.message || 'Server is already up to date.');
    }
  } catch (err) {
    if (isServerUpdateHandshakeStale(true, startVersion)) {
      state.serverUpdateAvailable = false;
      return setServerUpdateBusy(false, DEFAULT_SERVER_UPDATE_STATUS);
    }
    setServerUpdateBusy(false, `Server update failed: ${err && err.message ? err.message : 'network error'}`);
  }
}

function syncServerSelfUpdateUi() {
  const enabled = hasServerCapability('self_update');
  const box = $('rs-server-update-box');
  const checkBtn = $('rs-server-update-check-btn');
  const applyBtn = $('rs-server-update-apply-btn');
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
    checkBtn.addEventListener('click', () => checkForServerUpdate());
  }
  if (applyBtn && !applyBtn._rsBound) {
    applyBtn._rsBound = true;
    applyBtn.addEventListener('click', () => triggerServerSelfUpdate());
  }
}
