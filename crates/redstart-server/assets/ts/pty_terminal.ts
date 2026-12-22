/**
 * Web UI Private Shell controller: lazy-loads vendored `xterm.js` + `addon-fit`, establishes an
 * end-to-end encrypted `/ws/pty` session, blocks unsafe OSC 52 clipboard reads, and handles
 * one-way human-confirmed `suggest_terminal_command` handoffs.
 */

import { $, getBasePrefix, getErrorMessage } from '@rs/dom';
import {
  clampPtyDimensions,
  createPtyHandshake,
  isSecurePtyContext,
  PtyCipher,
  type PtyFrame,
  type PtyHandshakeKeypair,
  sanitizeSuggestedCommand,
} from '@rs/pty_crypto';
import {
  bindPtySocketSession,
  buildPtyClientHello,
  chunkUtf8ForPty,
  closePtySocketGracefully,
  dispatchPtyPhoneBridgeAction,
  PtyReconnectController,
  type PtyToastBridge,
} from '@rs/pty_reconnect';
import { PtyTabsStore, type PtyTabStripCallbacks } from '@rs/pty_tabs';
import {
  applySavedPtyPaneHeight,
  bindPrivateShellControls,
  ensureMountedXterm,
  ensureXtermLoaded,
  hidePtyCloseConfirm,
  hidePtyPaneElement,
  type MountedXterm,
  renderPtySuggestionBar,
  setPtyDimsLabel,
  setPtyStatus,
  showPtyCloseConfirm,
  syncPtySuggestionButtons,
} from '@rs/pty_xterm';
import { state } from '@rs/state';
import { dismissMobileShellDrawers, requestHideVirtualBrowser } from '@rs/vdisplay_pane';

export interface OpenPrivateShellOptions {
  cwd?: string;
  suggestedCommand?: string;
  reason?: string;
  sessionId?: string;
}

let mounted: MountedXterm | null = null;
let ws: WebSocket | null = null;
let cipher: PtyCipher | null = null;
let connectEpoch = 0;
let sendChain: Promise<void> = Promise.resolve();
let activeCwd = '';
let pendingSuggestedCmd = '';
let activeForegroundProcess: string | null = null;
let lastCols = 0;
let lastRows = 0;
const ptyReconnect = new PtyReconnectController();
const tabStore = new PtyTabsStore();

const isSocketOpen = (): boolean => Boolean(ws && ws.readyState === WebSocket.OPEN);
const hasEncryptedLink = (): boolean => Boolean(isSocketOpen() && cipher);
const hasLiveSession = (): boolean => isSocketOpen() || ptyReconnect.hasCredentials();
const effectiveCwd = (): string => activeCwd || state.cwd || '';

function beginTabOp(sendClose = false): { myEpoch: number; isCurrent: () => boolean } {
  teardownConnection(sendClose);
  const myEpoch = connectEpoch;
  return { myEpoch, isCurrent: () => myEpoch === connectEpoch };
}

const tabCallbacks: PtyTabStripCallbacks = {
  onSelect: (sessionId) => void selectHostTab(sessionId),
  onNewTab: () => {
    const { myEpoch } = beginTabOp(false);
    tabStore.clearActive(tabCallbacks);
    void connectPty(effectiveCwd(), { persistent: true, expectedEpoch: myEpoch });
  },
  onRename: (sessionId, currentLabel) =>
    void tabStore.rename(sessionId, currentLabel, tabCallbacks),
  onClose: (sessionId) => {
    if (sessionId === tabStore.activeSessionId) requestClosePrivateShell();
    else void tabStore.deleteInactive(sessionId, tabCallbacks);
  },
};

async function attachWithHandoff(
  sessionId: string,
  resumeToken: string,
  expectedEpoch: number,
): Promise<void> {
  if (expectedEpoch !== connectEpoch) return;
  ptyReconnect.clearCredentials();
  ptyReconnect.setCredentials(sessionId, resumeToken);
  await connectPty(effectiveCwd(), {
    resume: true,
    resetScreen: true,
    persistent: true,
    expectedEpoch,
  });
}

async function selectHostTab(sessionId: string): Promise<void> {
  if (sessionId === tabStore.activeSessionId && isSocketOpen()) {
    refitTerminal();
    mounted?.term.focus();
    return;
  }
  const { myEpoch, isCurrent } = beginTabOp(false);
  const res = await tabStore.attachExistingTab(
    sessionId,
    (sid, tok) => attachWithHandoff(sid, tok, myEpoch),
    isCurrent,
  );
  if (res === 'failed' && isCurrent()) await tabStore.refresh(tabCallbacks);
}

function syncPtyLiveButton(): void {
  $('rs-pty-btn')?.classList.toggle(
    'is-pty-live',
    hasEncryptedLink() || ptyReconnect.isReconnecting(),
  );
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

function sendEncryptedFrame(frame: PtyFrame): boolean {
  if (!hasEncryptedLink() || !ws || !cipher) return false;
  const activeWs = ws;
  const activeCipher = cipher;
  sendChain = sendChain.then(async () => {
    if (ws !== activeWs || activeWs.readyState !== WebSocket.OPEN) return;
    activeWs.send(await activeCipher.sealFrame(frame));
  }).catch(() => {});
  return true;
}

function sendEncryptedData(text: string): boolean {
  if (!hasEncryptedLink()) return false;
  for (const slice of chunkUtf8ForPty(text)) {
    sendEncryptedFrame({ kind: 'data', bytes: slice });
  }
  return true;
}

function sendEncryptedResize(cols: number, rows: number): void {
  const [c, r] = clampPtyDimensions(cols, rows);
  setPtyDimsLabel(c, r);
  if (!hasEncryptedLink() || (c === lastCols && r === lastRows)) return;
  lastCols = c;
  lastRows = r;
  sendEncryptedFrame({ kind: 'resize', cols: c, rows: r });
}

function teardownSocket(sendExplicitClose: boolean): void {
  ptyReconnect.clearHandshakeTimeout();
  ptyReconnect.cancelPendingTimer();
  connectEpoch += 1;
  const oldWs = ws;
  const oldCipher = cipher;
  const prevSend = sendChain;
  ws = null;
  cipher = null;
  sendChain = Promise.resolve();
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
      void connectPty(effectiveCwd(), { resume: true });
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

async function connectPty(
  cwd: string,
  opts?: { resume?: boolean; resetScreen?: boolean; persistent?: boolean; expectedEpoch?: number },
): Promise<void> {
  if (opts?.expectedEpoch !== undefined && opts.expectedEpoch !== connectEpoch) return;
  const isResume = Boolean(opts?.resume && ptyReconnect.hasCredentials());
  const persistent = opts?.persistent ?? true;
  if (isResume) teardownSocket(false);
  else teardownConnection(false);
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

  const failOrRetry = (prefix: string, err: unknown): void => {
    if (myEpoch !== connectEpoch) return;
    if (isResume) scheduleResumeAttempt();
    else setPtyStatus(`${prefix}: ${getErrorMessage(err)}`, 'error');
  };

  if (!isResume) setPtyStatus('Loading terminal…', 'connecting');
  try {
    await ensureXtermLoaded(pane);
  } catch (err) {
    failOrRetry('Load error', err);
    return;
  }
  if (myEpoch !== connectEpoch) return;

  mounted = ensureMountedXterm(mounted, stage, (d) => {
    sendEncryptedData(d);
  }, sendEncryptedResize);
  const xterm = mounted.term;
  if (!isResume || opts?.resetScreen) {
    xterm.reset();
    setPtyStatus('Handshaking E2EE…', 'connecting');
    if (fpEl) fpEl.textContent = 'E2EE';
  }

  let localKp: PtyHandshakeKeypair;
  try {
    localKp = await createPtyHandshake();
  } catch (err) {
    failOrRetry('Keygen failed', err);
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
    failOrRetry('Connect error', err);
    return;
  }
  socket.binaryType = 'arraybuffer';
  ws = socket;

  let handshakeComplete = false;
  const decoder = new TextDecoder();
  const isCurrent = (): boolean => ws === socket && myEpoch === connectEpoch;

  const failConnection = (msg: string): void => {
    setPtyStatus(msg, 'error');
    teardownConnection(false);
  };

  ptyReconnect.armHandshakeTimeout(() => {
    if (!isCurrent() || handshakeComplete) return;
    if (isResume) {
      teardownSocket(false);
      scheduleResumeAttempt();
    } else {
      failConnection('Handshake timed out');
    }
  });

  const hello = buildPtyClientHello(localKp, cols, rows, cwd, resumeCreds, { persistent });
  bindPtySocketSession(socket, hello, localKp, {
    isCurrent,
    isResume: () => isResume,
    getCipher: () => cipher,
    onHandshakeComplete: (sh, nextCipher, fingerprint) => {
      if (isResume && !sh.resumed) xterm.reset();
      ptyReconnect.clearHandshakeTimeout();
      cipher = nextCipher;
      handshakeComplete = true;
      ptyReconnect.setGraceSecs(sh.grace_secs);
      ptyReconnect.onConnected();
      syncPtySuggestionButtons(true);
      if (fpEl) fpEl.textContent = `E2EE ${fingerprint}`;
      if (cwdEl) {
        cwdEl.textContent = `${sh.shell} · ${sh.cwd || cwd} · Agent-blind · No history`;
      }
      setPtyStatus(
        activeForegroundProcess ? `Connected · ${activeForegroundProcess}` : 'Connected',
        'connected',
      );
      tabStore.onAttached(sh.session_id ?? null, tabCallbacks);
      syncPtyLiveButton();
      if (!pane.hidden) {
        refitTerminal();
        xterm.focus();
      }
    },
    onFrame: (frame) => {
      if (frame.kind === 'data') {
        xterm.write(decoder.decode(frame.bytes, { stream: true }));
      } else if (frame.kind === 'session_token') {
        ptyReconnect.setCredentials(frame.sessionId, frame.resumeToken);
        sendEncryptedFrame({ kind: 'keepalive' });
      } else if (frame.kind === 'activity') {
        setForegroundProcess(frame.process);
      } else if (frame.kind === 'program_status') {
        tabStore.onProgramStatus(frame.status, frame.detail, tabCallbacks);
      } else if (frame.kind === 'exit') {
        ptyReconnect.clearCredentials();
        closePrivateShell();
      }
    },
    onRetryableError: () => {
      teardownSocket(false);
      scheduleResumeAttempt();
    },
    onFatalError: failConnection,
    onSocketError: () => {
      if (!ptyReconnect.hasCredentials()) setPtyStatus('Connection error', 'error');
    },
    onSocketClosed: () => {
      if (ptyReconnect.hasCredentials()) {
        teardownSocket(false);
        scheduleResumeAttempt();
        return;
      }
      teardownConnection(false);
      const st = $('rs-pty-status')?.dataset.state;
      if (st === 'connected' || st === 'connecting') setPtyStatus('Disconnected', 'idle');
    },
  });
}

export function hidePrivateShell(): void {
  hidePtyCloseConfirm();
  if (!ws && !ptyReconnect.isReconnecting()) {
    connectEpoch += 1;
  } else if (ws && ws.readyState === WebSocket.CONNECTING && !ptyReconnect.isReconnecting()) {
    teardownSocket(false);
  }
  hidePtyPaneElement();
}

export function requestClosePrivateShell(): void {
  if (activeForegroundProcess && hasLiveSession() && showPtyCloseConfirm(activeForegroundProcess)) {
    return;
  }
  closePrivateShell();
}

export function closePrivateShell(): void {
  const closingId = tabStore.activeSessionId;
  const { isCurrent } = beginTabOp(true);
  tabStore.clearActive(tabCallbacks);
  setSuggestionBar();
  void tabStore.closeAndSelectNext(
    closingId,
    tabCallbacks,
    isCurrent,
    (nextId) => void selectHostTab(nextId),
    () => {
      mounted?.dispose();
      mounted = null;
      hidePtyPaneElement();
    },
  );
}

export function openPrivateShell(opts?: OpenPrivateShellOptions): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  dismissMobileShellDrawers();
  requestHideVirtualBrowser();
  activeCwd = (opts?.cwd || state.cwd || '').trim();
  setSuggestionBar(opts?.suggestedCommand, opts?.reason);
  if (pane.hidden) {
    applySavedPtyPaneHeight(pane);
    pane.hidden = false;
  }
  if (opts?.sessionId) {
    void selectHostTab(opts.sessionId);
    return;
  }
  if (ptyReconnect.isReconnecting()) {
    ptyReconnect.triggerImmediate();
    refitTerminal();
    mounted?.term.focus();
  } else if (!ws || (ws.readyState !== WebSocket.OPEN && ws.readyState !== WebSocket.CONNECTING)) {
    const { myEpoch, isCurrent } = beginTabOp(false);
    void tabStore.openFirstOrCreate(
      tabCallbacks,
      (sid, tok) => attachWithHandoff(sid, tok, myEpoch),
      () => connectPty(activeCwd, { persistent: true, expectedEpoch: myEpoch }),
      isCurrent,
    );
  } else {
    void tabStore.refresh(tabCallbacks);
    refitTerminal();
    mounted?.term.focus();
  }
}

export function bindPrivateShell(): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  if (isSecurePtyContext()) void tabStore.refresh(tabCallbacks);
  bindPrivateShellControls(pane, {
    onOpen: () => openPrivateShell(),
    onHide: () => hidePrivateShell(),
    onRequestClose: () => requestClosePrivateShell(),
    onForceClose: () => closePrivateShell(),
    onClear: () => mounted?.term.clear(),
    onReconnect: () => {
      if (ptyReconnect.isReconnecting()) {
        if (!ptyReconnect.triggerImmediate()) {
          void connectPty(effectiveCwd(), { resume: true, persistent: true });
        }
      } else {
        teardownConnection(true);
        void connectPty(effectiveCwd(), { persistent: true });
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
    onWakeReconnect: () => ptyReconnect.triggerImmediate(),
    hasRunningForegroundJob: () => Boolean(activeForegroundProcess && hasLiveSession()),
  });
}

export type { PtyToastBridge };

export function handlePtyPhoneBridgeAction(
  params: Record<string, unknown>,
  showToast: PtyToastBridge,
): boolean {
  return dispatchPtyPhoneBridgeAction(
    params,
    showToast,
    (o) => openPrivateShell(o),
    () => void tabStore.refresh(tabCallbacks),
  );
}
