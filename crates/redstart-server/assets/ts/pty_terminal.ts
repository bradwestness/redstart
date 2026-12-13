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
  PTY_PROTOCOL_VERSION,
  PtyCipher,
  type PtyClientHello,
  type PtyHandshakeKeypair,
  type PtyServerHello,
  sanitizeSuggestedCommand,
} from '@rs/pty_crypto';
import {
  applySavedPtyPaneHeight,
  bindPtyPaneResizer,
  ensureXtermLoaded,
  hidePtyCloseConfirm,
  type MountedXterm,
  mountXtermInstance,
  PTY_DARK_THEME,
  PTY_LIGHT_THEME,
  renderPtySuggestionBar,
  setPtyDimsLabel,
  setPtyPaneMaximized,
  setPtyStatus,
  showPtyCloseConfirm,
  syncPtySuggestionButtons,
  type XtermInstance,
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

function syncPtyLiveButton(): void {
  const isLive = Boolean(ws && ws.readyState === WebSocket.OPEN && cipher);
  $('rs-pty-btn')?.classList.toggle('is-pty-live', isLive);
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
  const bytes = new TextEncoder().encode(text);
  // Split large pastes into 32 KiB chunks under MAX_PTY_PLAINTEXT_BYTES.
  const CHUNK = 32 * 1024;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    const slice = bytes.slice(i, i + CHUNK);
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

function teardownConnection(): void {
  connectEpoch += 1;
  const oldWs = ws;
  ws = null;
  if (oldWs) {
    oldWs.onopen =
      oldWs.onmessage =
      oldWs.onerror =
      oldWs.onclose =
        null;
    try {
      oldWs.close();
    } catch {
      // ignore close errors
    }
  }
  if (cipher) {
    cipher.destroy();
    cipher = null;
  }
  activeForegroundProcess = null;
  hidePtyCloseConfirm();
  syncPtyLiveButton();
  syncPtySuggestionButtons(false);
  sendChain = Promise.resolve();
  recvChain = Promise.resolve();
  lastCols = 0;
  lastRows = 0;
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

function mountTerminal(stage: HTMLElement): XtermInstance {
  if (mounted) {
    mounted.term.options.theme = document.documentElement.dataset.theme === 'light'
      ? PTY_LIGHT_THEME
      : PTY_DARK_THEME;
    mounted.fitAddon.fit();
    return mounted.term;
  }
  mounted = mountXtermInstance(
    stage,
    (data) => {
      sendEncryptedData(data);
    },
    (cols, rows) => sendEncryptedResize(cols, rows),
  );
  setPtyDimsLabel(mounted.term.cols, mounted.term.rows);
  return mounted.term;
}

async function connectPty(cwd: string): Promise<void> {
  teardownConnection();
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

  setPtyStatus('Loading terminal…', 'connecting');
  try {
    await ensureXtermLoaded(pane);
  } catch (err) {
    if (myEpoch !== connectEpoch) return;
    setPtyStatus(`Load error: ${getErrorMessage(err)}`, 'error');
    return;
  }
  if (myEpoch !== connectEpoch) return;

  const xterm = mountTerminal(stage);
  xterm.reset();
  setPtyStatus('Handshaking E2EE…', 'connecting');
  if (fpEl) fpEl.textContent = 'E2EE';

  let localKp: PtyHandshakeKeypair;
  try {
    localKp = await createPtyHandshake();
  } catch (err) {
    if (myEpoch !== connectEpoch) return;
    setPtyStatus(`Keygen failed: ${getErrorMessage(err)}`, 'error');
    return;
  }
  if (myEpoch !== connectEpoch) return;

  const [cols, rows] = clampPtyDimensions(xterm.cols, xterm.rows);
  lastCols = cols;
  lastRows = rows;
  setPtyDimsLabel(cols, rows);

  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(`${proto}//${location.host}${getBasePrefix()}/ws/pty`);
  socket.binaryType = 'arraybuffer';
  ws = socket;

  let handshakeReceived = false;
  let handshakeComplete = false;
  const decoder = new TextDecoder();

  const failConnection = (msg: string): void => {
    setPtyStatus(msg, 'error');
    teardownConnection();
  };

  socket.onopen = () => {
    if (ws !== socket || myEpoch !== connectEpoch) return;
    const hello: PtyClientHello = {
      type: 'client_hello',
      v: PTY_PROTOCOL_VERSION,
      pub_key: localKp.pubKeyB64,
      salt: localKp.saltB64,
      cols,
      rows,
      ...(cwd ? { cwd } : {}),
    };
    socket.send(JSON.stringify(hello));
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
        const parsed = JSON.parse(ev.data) as Omit<Partial<PtyServerHello>, 'type'> & {
          type?: string;
          message?: string;
        };
        if (parsed.type === 'error') {
          failConnection(parsed.message || 'Handshake rejected');
          return;
        }
        if (
          parsed.type !== 'server_hello' ||
          parsed.v !== PTY_PROTOCOL_VERSION ||
          typeof parsed.pub_key !== 'string' ||
          typeof parsed.salt !== 'string'
        ) {
          failConnection('Invalid server_hello');
          return;
        }
        const finished = await finishPtyHandshake(localKp, 'client', parsed.pub_key, parsed.salt);
        if (ws !== socket || myEpoch !== connectEpoch) {
          finished.cipher.destroy();
          return;
        }
        if (
          typeof parsed.fingerprint !== 'string' ||
          parsed.fingerprint !== finished.fingerprint
        ) {
          finished.cipher.destroy();
          failConnection('Fingerprint mismatch');
          return;
        }
        cipher = finished.cipher;
        handshakeComplete = true;
        syncPtySuggestionButtons(true);
        if (fpEl) fpEl.textContent = `E2EE ${finished.fingerprint}`;
        if (cwdEl) {
          cwdEl.textContent = `${parsed.shell || 'shell'} · ${
            parsed.cwd || cwd
          } · Agent-blind · No history`;
        }
        setPtyStatus('Connected', 'connected');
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
        } else if (frame.kind === 'activity') {
          setForegroundProcess(frame.process);
        } else if (frame.kind === 'exit') {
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
    setPtyStatus('Connection error', 'error');
  };

  socket.onclose = () => {
    if (ws !== socket) return;
    void recvChain.finally(() => {
      if (ws !== socket) return;
      teardownConnection();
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
  if (
    activeForegroundProcess &&
    ws &&
    ws.readyState === WebSocket.OPEN &&
    showPtyCloseConfirm(activeForegroundProcess)
  ) {
    return;
  }
  closePrivateShell();
}

export function closePrivateShell(): void {
  teardownConnection();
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
  if (!ws || (ws.readyState !== WebSocket.OPEN && ws.readyState !== WebSocket.CONNECTING)) {
    void connectPty(activeCwd);
  } else {
    refitTerminal();
    mounted?.term.focus();
  }
}

export function bindPrivateShell(): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  syncPtySuggestionButtons(false);
  const resizer = $('rs-pty-resizer');
  if (resizer) bindPtyPaneResizer(pane, resizer, refitTerminal);
  pane.addEventListener('keydown', (ev) => {
    if (ev.ctrlKey && ev.shiftKey && ev.key.toLowerCase() === 'q') {
      ev.preventDefault();
      requestClosePrivateShell();
    } else if (ev.key === 'Escape') {
      const confirmBar = $('rs-pty-close-confirm');
      if (confirmBar && !confirmBar.hidden) {
        ev.preventDefault();
        hidePtyCloseConfirm();
        mounted?.term.focus();
      }
    }
  });
  globalThis.addEventListener('beforeunload', (ev: BeforeUnloadEvent) => {
    if (activeForegroundProcess && ws && ws.readyState === WebSocket.OPEN) {
      ev.preventDefault();
    }
  });
  $('rs-pty-btn')?.addEventListener('click', () => openPrivateShell());
  $('rs-pty-hide-btn')?.addEventListener('click', () => hidePrivateShell());
  $('rs-pty-close-btn')?.addEventListener('click', () => requestClosePrivateShell());
  $('rs-pty-close-keep-btn')?.addEventListener('click', () => {
    hidePtyCloseConfirm();
    mounted?.term.focus();
  });
  $('rs-pty-close-force-btn')?.addEventListener('click', () => closePrivateShell());
  $('rs-pty-max-btn')?.addEventListener('click', () => {
    const next = !pane.classList.contains('is-maximized');
    setPtyPaneMaximized(pane, next, () => {
      refitTerminal();
      mounted?.term.focus();
    });
  });
  $('rs-pty-clear-btn')?.addEventListener('click', () => {
    mounted?.term.clear();
    mounted?.term.focus();
  });
  $('rs-pty-reconnect-btn')?.addEventListener('click', () => {
    void connectPty(activeCwd || state.cwd || '');
  });
  const sendSuggested = (suffix: string): void => {
    if (!pendingSuggestedCmd || !sendEncryptedData(`${pendingSuggestedCmd}${suffix}`)) return;
    setSuggestionBar();
    mounted?.term.focus();
  };
  $('rs-pty-suggest-insert-btn')?.addEventListener('click', () => sendSuggested(''));
  $('rs-pty-suggest-run-btn')?.addEventListener('click', () => sendSuggested('\r'));
  $('rs-pty-suggest-dismiss-btn')?.addEventListener('click', () => {
    setSuggestionBar();
    mounted?.term.focus();
  });
}

export interface PtyToastBridge {
  (opts: {
    icon: string;
    title: string;
    preview: string;
    actionLabel: string;
    onAction: () => void;
  }): void;
}

export function handlePtyPhoneBridgeAction(
  params: Record<string, unknown>,
  showToast: PtyToastBridge,
): boolean {
  if (params.action !== 'suggest_terminal_command' || typeof params.command !== 'string') {
    return false;
  }
  const clean = sanitizeSuggestedCommand(params.command);
  if (!clean) return true;
  const reason = typeof params.reason === 'string' ? params.reason : undefined;
  const cwd = typeof params.cwd === 'string' ? params.cwd : undefined;
  showToast({
    icon: 'terminal',
    title: reason ? `Private Shell: ${reason.slice(0, 60)}` : 'Suggested Private Shell command',
    preview: clean.slice(0, 180),
    actionLabel: 'Review',
    onAction: () => openPrivateShell({ cwd, suggestedCommand: clean, reason }),
  });
  return true;
}
