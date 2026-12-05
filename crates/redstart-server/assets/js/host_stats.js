let hostPollTimer = null;
let hostPollIntervalActiveMs = 0;
let hostPollInFlight = false;
let hostPollFallbackTimer = null;
let hostRequestSeq = 0;

function currentHostWindow() {
  if (!state.hostWindow) {
    try {
      const saved = localStorage.getItem('rs_host_window');
      if (saved === '3m' || saved === '15m' || saved === '1h' || saved === '24h') {
        state.hostWindow = saved;
      }
    } catch {}
    if (!state.hostWindow) state.hostWindow = '3m';
  }
  return state.hostWindow;
}

function hostPollIntervalMs(win) {
  if (win === '15m') return 10000;
  if (win === '1h') return 15000;
  if (win === '24h') return 30000;
  return 3000;
}

function currentHostTheme() {
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

function expectedHostSig() {
  return `host:${state.cwd}:${currentHostTheme()}:${currentHostWindow()}`;
}

function isHostPanelVisible() {
  if (document.hidden || state.inspectorTab !== 'host') return false;
  if (!shell) return false;
  return window.innerWidth <= 1024
    ? shell.classList.contains('show-mobile-inspector')
    : !shell.classList.contains('hide-inspector');
}

function abortActiveHostXhr(panel) {
  if (!panel) return;
  if (window.htmx) {
    window.htmx.trigger(panel, 'htmx:abort');
  }
  const internal = panel['htmx-internal-data'];
  if (internal && internal.xhr && internal.xhr.readyState !== 4) {
    try { internal.xhr.abort(); } catch {}
  }
}

function abortInFlightHostPoll() {
  const hostPanel = $('rs-inspector-panel-host');
  const hadInFlight = hostPollInFlight;
  hostRequestSeq += 1;
  hostPollInFlight = false;
  clearTimeout(hostPollFallbackTimer);
  state.inspectorPanelSigs.host = '';
  if (hadInFlight || hostPanel) {
    abortActiveHostXhr(hostPanel);
  }
}

function syncHostLivePolling(skipImmediateRefresh = false) {
  if (isHostPanelVisible()) {
    const wasStopped = !hostPollTimer;
    const desiredMs = hostPollIntervalMs(currentHostWindow());
    if (!hostPollTimer || hostPollIntervalActiveMs !== desiredMs) {
      if (hostPollTimer) clearInterval(hostPollTimer);
      hostPollIntervalActiveMs = desiredMs;
      hostPollTimer = setInterval(() => {
        if (!isHostPanelVisible()) {
          syncHostLivePolling();
          return;
        }
        if (!hostPollInFlight) loadHtmxPanel('host');
      }, desiredMs);
    }
    if (!skipImmediateRefresh && wasStopped) {
      loadHtmxPanel('host', true);
    }
  } else {
    if (hostPollTimer) {
      clearInterval(hostPollTimer);
      hostPollTimer = null;
      hostPollIntervalActiveMs = 0;
    }
    abortInFlightHostPoll();
  }
}

function refreshHostPanelForTheme() {
  state.inspectorPanelSigs.host = '';
  if (isHostPanelVisible()) {
    loadHtmxPanel('host', true);
  }
}

function selectHostWindow(nextWin) {
  if (nextWin !== '3m' && nextWin !== '15m' && nextWin !== '1h' && nextWin !== '24h') return;
  state.hostWindow = nextWin;
  try { localStorage.setItem('rs_host_window', nextWin); } catch {}
  syncHostLivePolling(true);
  loadHtmxPanel('host', true);
}

function bindHostPanelEvents(body) {
  body.addEventListener('htmx:beforeRequest', (ev) => {
    if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-host' && ev.detail.xhr) {
      ev.detail.xhr._rsHostSeq = hostRequestSeq;
    }
  });
  body.addEventListener('htmx:beforeSwap', (ev) => {
    if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-host') {
      if (ev.detail.xhr && ev.detail.xhr._rsHostSeq !== hostRequestSeq) {
        ev.detail.shouldSwap = false;
      }
    }
  });
  body.addEventListener('htmx:afterSwap', (ev) => {
    if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-host') {
      if (!ev.detail.xhr || ev.detail.xhr._rsHostSeq === hostRequestSeq) {
        hostPollInFlight = false;
        clearTimeout(hostPollFallbackTimer);
        state.inspectorPanelSigs.host = expectedHostSig();
      }
    }
  });
  const clearHostError = (ev) => {
    if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-host') {
      if (!ev.detail.xhr || ev.detail.xhr._rsHostSeq === hostRequestSeq) {
        hostPollInFlight = false;
        clearTimeout(hostPollFallbackTimer);
        state.inspectorPanelSigs.host = '';
      }
    }
  };
  for (const evt of ['htmx:sendError', 'htmx:responseError', 'htmx:timeout', 'htmx:sendAbort']) {
    body.addEventListener(evt, clearHostError);
  }
  body.addEventListener('htmx:afterRequest', (ev) => {
    if (ev.detail && ev.detail.target && ev.detail.target.id === 'rs-inspector-panel-host') {
      if (!ev.detail.xhr || ev.detail.xhr._rsHostSeq === hostRequestSeq) {
        hostPollInFlight = false;
        clearTimeout(hostPollFallbackTimer);
      }
    }
  });
}

function requestHostPanel(panel, force = false) {
  if (!panel || !window.htmx) return;
  if (!force && hostPollInFlight) return;
  panel.setAttribute('hx-sync', 'this:replace');
  hostRequestSeq += 1;
  const reqSeq = hostRequestSeq;
  abortActiveHostXhr(panel);
  const cwdParam = encodeURIComponent(state.cwd);
  const theme = currentHostTheme();
  const win = currentHostWindow();
  const url = `${basePrefix}/partials/host?cwd=${cwdParam}&theme=${encodeURIComponent(theme)}&window=${encodeURIComponent(win)}`;
  hostPollInFlight = true;
  clearTimeout(hostPollFallbackTimer);
  hostPollFallbackTimer = setTimeout(() => {
    if (reqSeq === hostRequestSeq) {
      hostPollInFlight = false;
      state.inspectorPanelSigs.host = '';
      abortActiveHostXhr(panel);
    }
  }, 10000);
  const req = window.htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') {
    req.catch(() => {
      if (reqSeq === hostRequestSeq) state.inspectorPanelSigs.host = '';
    }).finally(() => {
      if (reqSeq === hostRequestSeq) {
        hostPollInFlight = false;
        clearTimeout(hostPollFallbackTimer);
      }
    });
  }
}

document.addEventListener('visibilitychange', () => {
  syncHostLivePolling();
  if (isHostPanelVisible() && !hostPollInFlight) {
    loadHtmxPanel('host', true);
  }
});
