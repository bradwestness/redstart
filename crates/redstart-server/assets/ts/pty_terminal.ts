/**
 * Web UI Private Shell controller: lazy-loads vendored `xterm.js` + `addon-fit`, establishes an
 * end-to-end encrypted `/ws/pty` session, blocks unsafe OSC 52 clipboard reads, and handles
 * one-way human-confirmed `suggest_terminal_command` handoffs.
 */

import { $, getBasePrefix, getErrorMessage } from '@rs/dom';
import {
  clampPtyDimensions,
  createPtyHandshake,
  finishPtyHandshake,
  isSecurePtyContext,
  PtyCipher,
  type PtyHandshakeKeypair,
  sanitizeSuggestedCommand,
} from '@rs/pty_crypto';
import {
  buildPtyClientHello,
  chunkUtf8ForPty,
  closePtySocketGracefully,
  dispatchPtyPhoneBridgeAction,
  parsePtyServerHandshake,
  PtyReconnectController,
  type PtyToastBridge,
} from '@rs/pty_reconnect';
import {
  applySavedPtyPaneHeight,
  bindPrivateShellControls,
  ensureMountedXterm,
  ensureXtermLoaded,
  hidePtyCloseConfirm,
  type MountedXterm,
  renderPtySuggestionBar,
  setPtyDimsLabel,
  setPtyPaneMaximized,
  setPtyStatus,
  showPtyCloseConfirm,
  syncPtySuggestionButtons,
} from '@rs/pty_xterm';
import { state } from '@rs/state';

export interface OpenPrivateShellOptions {
  cwd?: string;
  suggestedCommand?: string;
  reason?: string;
}

let mounted: MountedXterm | null = null;
let ws: WebSocket | null = null;
let cipher: PtyCipher | null = null;
let connectEpoch = 0;
let sendChain: Promise<void> = Promise.resolve();
let recvChain: Promise<void> = Promise.resolve();
let activeCwd = '';
let pendingSuggestedCmd = '';
let activeForegroundProcess: string | null = null;
let lastCols = 0;
let lastRows = 0;
const ptyReconnect = new PtyReconnectController();

function syncPtyLiveButton(): void {
  const isLive = Boolean(ws && ws.readyState === WebSocket.OPEN && cipher);
  $('rs-pty-btn')?.classList.toggle('is-pty-live', isLive || ptyReconnect.isReconnecting());
}

function setForegroundProcess(proc: string | null): void {
  activeForegroundProcess = proc;
  if (!proc) hidePtyCloseConfirm();
  const el = $('rs-pty-status');
  if (el && el.dataset.state === 'connected') {
    el.textContent = proc ? `Connected · ${proc}` : 'Connected';
  }
}

function refitTerminal(): void {
  if (!mounted) return;
  mounted.fitAddon.fit();
  sendEncryptedResize(mounted.term.cols, mounted.term.rows);
}

function enqueueSend(fn: () => Promise<void>): void {
  sendChain = sendChain.then(fn).catch(() => {});
}

function sendEncryptedData(text: string): boolean {
  if (!ws || ws.readyState !== WebSocket.OPEN || !cipher) return false;
  const activeWs = ws;
  const activeCipher = cipher;
  for (const slice of chunkUtf8ForPty(text)) {
    enqueueSend(async () => {
      if (ws !== activeWs || activeWs.readyState !== WebSocket.OPEN) return;
      const wire = await activeCipher.sealFrame({ kind: 'data', bytes: slice });
      activeWs.send(wire);
    });
  }
  return true;
}

function sendEncryptedResize(cols: number, rows: number): void {
  const [c, r] = clampPtyDimensions(cols, rows);
  setPtyDimsLabel(c, r);
  if (!ws || ws.readyState !== WebSocket.OPEN || !cipher) return;
  if (c === lastCols && r === lastRows) return;
  lastCols = c;
  lastRows = r;
  const activeWs = ws;
  const activeCipher = cipher;
  enqueueSend(async () => {
    if (ws !== activeWs || activeWs.readyState !== WebSocket.OPEN) return;
    const wire = await activeCipher.sealFrame({ kind: 'resize', cols: c, rows: r });
    activeWs.send(wire);
  });
}

function teardownSocket(sendExplicitClose: boolean): void {
  ptyReconnect.clearHandshakeTimeout();
  connectEpoch += 1;
  const oldWs = ws;
  const oldCipher = cipher;
  const prevSend = sendChain;
  ws = null;
  cipher = null;
  sendChain = Promise.resolve();
  recvChain = Promise.resolve();
  lastCols = 0;
  lastRows = 0;
  closePtySocketGracefully(oldWs, oldCipher, prevSend, sendExplicitClose);
  syncPtySuggestionButtons(false);
  syncPtyLiveButton();
}

function teardownConnection(sendExplicitClose = false): void {
  ptyReconnect.clearCredentials();
  teardownSocket(sendExplicitClose);
  activeForegroundProcess = null;
  hidePtyCloseConfirm();
  syncPtyLiveButton();
}

function scheduleResumeAttempt(): void {
  const scheduled = ptyReconnect.scheduleNext(
    (attempt) => {
      setPtyStatus(`Reconnecting (attempt ${attempt})…`, 'connecting');
      void connectPty(activeCwd || state.cwd || '', { resume: true });
    },
    () => {
      setPtyStatus('Session expired — click Reconnect', 'error');
      activeForegroundProcess = null;
      hidePtyCloseConfirm();
      syncPtyLiveButton();
    },
  );
  if (scheduled !== null) {
    setPtyStatus(`Reconnecting (attempt ${scheduled})…`, 'connecting');
    syncPtyLiveButton();
  }
}

function setSuggestionBar(cmd?: string, reason?: string): void {
  const clean = cmd ? sanitizeSuggestedCommand(cmd) : null;
  pendingSuggestedCmd = clean ?? '';
  renderPtySuggestionBar(
    clean,
    clean && reason ? sanitizeSuggestedCommand(reason) : null,
    cipher !== null,
  );
}

async function connectPty(cwd: string, opts?: { resume?: boolean }): Promise<void> {
  const isResume = Boolean(opts?.resume && ptyReconnect.hasCredentials());
  if (isResume) {
    teardownSocket(false);
  } else {
    teardownConnection(true);
  }
  const myEpoch = ++connectEpoch;
  const pane = $('rs-pty-pane');
  const stage = $('rs-pty-stage');
  const insecure = $('rs-pty-insecure');
  const fpEl = $('rs-pty-fp');
  const cwdEl = $('rs-pty-cwd');
  if (!pane || !stage || !insecure) return;

  if (!isSecurePtyContext()) {
    stage.hidden = true;
    insecure.hidden = false;
    setSuggestionBar();
    setPtyStatus('HTTPS required', 'error');
    return;
  }
  insecure.hidden = true;
  stage.hidden = false;

  if (!isResume) {
    setPtyStatus('Loading terminal…', 'connecting');
  }
  try {
    await ensureXtermLoaded(pane);
  } catch (err) {
    if (myEpoch !== connectEpoch) return;
    if (isResume) scheduleResumeAttempt();
    else setPtyStatus(`Load error: ${getErrorMessage(err)}`, 'error');
    return;
  }
  if (myEpoch !== connectEpoch) return;

  mounted = ensureMountedXterm(mounted, stage, (d) => {
    sendEncryptedData(d);
  }, sendEncryptedResize);
  const xterm = mounted.term;
  if (!isResume) {
    xterm.reset();
    setPtyStatus('Handshaking E2EE…', 'connecting');
    if (fpEl) fpEl.textContent = 'E2EE';
  }

  let localKp: PtyHandshakeKeypair;
  try {
    localKp = await createPtyHandshake();
  } catch (err) {
    if (myEpoch !== connectEpoch) return;
    if (isResume) scheduleResumeAttempt();
    else setPtyStatus(`Keygen failed: ${getErrorMessage(err)}`, 'error');
    return;
  }
  if (myEpoch !== connectEpoch) return;

  const [cols, rows] = clampPtyDimensions(xterm.cols, xterm.rows);
  lastCols = cols;
  lastRows = rows;
  setPtyDimsLabel(cols, rows);

  const resumeCreds = isResume ? ptyReconnect.getCredentials() : null;
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  let socket: WebSocket;
  try {
    socket = new WebSocket(`${proto}//${location.host}${getBasePrefix()}/ws/pty`);
  } catch (err) {
    if (myEpoch !== connectEpoch) return;
    if (isResume) scheduleResumeAttempt();
    else setPtyStatus(`Connect error: ${getErrorMessage(err)}`, 'error');
    return;
  }
  socket.binaryType = 'arraybuffer';
  ws = socket;

  let handshakeReceived = false;
  let handshakeComplete = false;
  const decoder = new TextDecoder();

  const failConnection = (msg: string): void => {
    setPtyStatus(msg, 'error');
    teardownConnection(false);
  };

  ptyReconnect.armHandshakeTimeout(() => {
    if (ws !== socket || myEpoch !== connectEpoch || handshakeComplete) return;
    if (isResume) {
      teardownSocket(false);
      scheduleResumeAttempt();
    } else {
      failConnection('Handshake timed out');
    }
  });

  socket.onopen = () => {
    if (ws !== socket || myEpoch !== connectEpoch) return;
    socket.send(JSON.stringify(buildPtyClientHello(localKp, cols, rows, cwd, resumeCreds)));
  };

  socket.onmessage = (ev: MessageEvent) => {
    if (ws !== socket || myEpoch !== connectEpoch) return;
    if (typeof ev.data === 'string') {
      if (handshakeReceived || handshakeComplete) {
        failConnection('Protocol violation');
        return;
      }
      handshakeReceived = true;
      recvChain = recvChain.then(async () => {
        if (ws !== socket || myEpoch !== connectEpoch) return;
        const parsed = parsePtyServerHandshake(ev.data);
        if (parsed.kind === 'session_expired' || parsed.kind === 'invalid') {
          failConnection(parsed.message);
          return;
        }
        if (parsed.kind === 'error') {
          if (isResume) {
            teardownSocket(false);
            scheduleResumeAttempt();
          } else {
            failConnection(parsed.message);
          }
          return;
        }
        const sh = parsed.hello;
        const finished = await finishPtyHandshake(localKp, 'client', sh.pub_key, sh.salt);
        if (ws !== socket || myEpoch !== connectEpoch) {
          finished.cipher.destroy();
          return;
        }
        if (sh.fingerprint !== finished.fingerprint) {
          finished.cipher.destroy();
          failConnection('Fingerprint mismatch');
          return;
        }
        if (isResume && !sh.resumed) {
          xterm.reset();
        }
        ptyReconnect.clearHandshakeTimeout();
        cipher = finished.cipher;
        handshakeComplete = true;
        ptyReconnect.setGraceSecs(sh.grace_secs);
        ptyReconnect.onConnected();
        syncPtySuggestionButtons(true);
        if (fpEl) fpEl.textContent = `E2EE ${finished.fingerprint}`;
        if (cwdEl) {
          cwdEl.textContent = `${sh.shell} · ${sh.cwd || cwd} · Agent-blind · No history`;
        }
        setPtyStatus(
          activeForegroundProcess ? `Connected · ${activeForegroundProcess}` : 'Connected',
          'connected',
        );
        syncPtyLiveButton();
        if (!pane.hidden) {
          refitTerminal();
          xterm.focus();
        }
      }).catch((err) => {
        if (ws !== socket || myEpoch !== connectEpoch) return;
        failConnection(`E2EE failed: ${getErrorMessage(err)}`);
      });
      return;
    }

    if (ev.data instanceof ArrayBuffer) {
      const wire = new Uint8Array(ev.data);
      recvChain = recvChain.then(async () => {
        if (ws !== socket || !cipher || myEpoch !== connectEpoch) return;
        const frame = await cipher.openFrame(wire);
        if (ws !== socket || myEpoch !== connectEpoch) return;
        if (frame.kind === 'data') {
          xterm.write(decoder.decode(frame.bytes, { stream: true }));
        } else if (frame.kind === 'session_token') {
          ptyReconnect.setCredentials(frame.sessionId, frame.resumeToken);
          const activeWs = ws;
          const activeCipher = cipher;
          enqueueSend(async () => {
            if (ws !== activeWs || activeWs.readyState !== WebSocket.OPEN) return;
            const ack = await activeCipher.sealFrame({ kind: 'keepalive' });
            activeWs.send(ack);
          });
        } else if (frame.kind === 'activity') {
          setForegroundProcess(frame.process);
        } else if (frame.kind === 'exit') {
          ptyReconnect.clearCredentials();
          closePrivateShell();
        }
      }).catch((err) => {
        if (ws !== socket || myEpoch !== connectEpoch) return;
        failConnection(`Decrypt error: ${getErrorMessage(err)}`);
      });
    }
  };

  socket.onerror = () => {
    if (ws !== socket || myEpoch !== connectEpoch) return;
    if (!ptyReconnect.hasCredentials()) {
      setPtyStatus('Connection error', 'error');
    }
  };

  socket.onclose = () => {
    if (ws !== socket) return;
    void recvChain.finally(() => {
      if (ws !== socket) return;
      if (ptyReconnect.hasCredentials()) {
        teardownSocket(false);
        scheduleResumeAttempt();
        return;
      }
      teardownConnection(false);
      const statusEl = $('rs-pty-status');
      if (
        statusEl &&
        (statusEl.dataset.state === 'connected' || statusEl.dataset.state === 'connecting')
      ) {
        setPtyStatus('Disconnected', 'idle');
      }
    });
  };
}

export function hidePrivateShell(): void {
  hidePtyCloseConfirm();
  const pane = $('rs-pty-pane');
  if (pane) {
    setPtyPaneMaximized(pane, false);
    pane.hidden = true;
  }
}

export function requestClosePrivateShell(): void {
  const hasLiveOrDetached = Boolean(ws && ws.readyState === WebSocket.OPEN) ||
    ptyReconnect.hasCredentials();
  if (
    activeForegroundProcess &&
    hasLiveOrDetached &&
    showPtyCloseConfirm(activeForegroundProcess)
  ) {
    return;
  }
  closePrivateShell();
}

export function closePrivateShell(): void {
  teardownConnection(true);
  setSuggestionBar();
  mounted?.dispose();
  mounted = null;
  const pane = $('rs-pty-pane');
  if (pane) {
    setPtyPaneMaximized(pane, false);
    pane.hidden = true;
  }
}

export function openPrivateShell(opts?: OpenPrivateShellOptions): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  const cwd = (opts?.cwd || state.cwd || '').trim();
  activeCwd = cwd;
  setSuggestionBar(opts?.suggestedCommand, opts?.reason);
  if (pane.hidden) {
    applySavedPtyPaneHeight(pane);
    pane.hidden = false;
  }
  if (ptyReconnect.isReconnecting()) {
    ptyReconnect.triggerImmediate();
    refitTerminal();
    mounted?.term.focus();
  } else if (!ws || (ws.readyState !== WebSocket.OPEN && ws.readyState !== WebSocket.CONNECTING)) {
    void connectPty(activeCwd);
  } else {
    refitTerminal();
    mounted?.term.focus();
  }
}

export function bindPrivateShell(): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  bindPrivateShellControls(pane, {
    onOpen: () => openPrivateShell(),
    onHide: () => hidePrivateShell(),
    onRequestClose: () => requestClosePrivateShell(),
    onForceClose: () => closePrivateShell(),
    onClear: () => mounted?.term.clear(),
    onReconnect: () => {
      if (ptyReconnect.isReconnecting()) {
        if (!ptyReconnect.triggerImmediate()) {
          void connectPty(activeCwd || state.cwd || '', { resume: true });
        }
      } else {
        void connectPty(activeCwd || state.cwd || '');
      }
    },
    onSendSuggested: (suffix) => {
      if (!pendingSuggestedCmd || !sendEncryptedData(`${pendingSuggestedCmd}${suffix}`)) return;
      setSuggestionBar();
      mounted?.term.focus();
    },
    onDismissSuggested: () => setSuggestionBar(),
    onLayoutChanged: () => refitTerminal(),
    onFocusTerminal: () => mounted?.term.focus(),
    onWakeReconnect: () => {
      ptyReconnect.triggerImmediate();
    },
    hasRunningForegroundJob: () =>
      Boolean(
        activeForegroundProcess &&
          ((ws && ws.readyState === WebSocket.OPEN) || ptyReconnect.hasCredentials()),
      ),
  });
}

export type { PtyToastBridge };

export function handlePtyPhoneBridgeAction(
  params: Record<string, unknown>,
  showToast: PtyToastBridge,
): boolean {
  return dispatchPtyPhoneBridgeAction(params, showToast, (opts) => openPrivateShell(opts));
}
