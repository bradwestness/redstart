/**
 * Sandboxed Virtual Browser bottom-pane / full-screen E2EE WebSocket controller
 * (behaves consistently with Private Shell `#rs-pty-pane`).
 */
import * as api from '@rs/api';
import { $, getBasePrefix, getToken } from '@rs/dom';
import { isSecurePtyContext } from '@rs/pty_crypto';
import { hidePrivateShell } from '@rs/pty_terminal';
import { showTransientNotice } from '@rs/state';
import {
  createVdisplayHandshake,
  type DisplayControlMode,
  finishVdisplayHandshake,
  parseVdisplayServerHello,
  validateSandboxUrl,
  VDISPLAY_PROTOCOL_VERSION,
  type VdisplayCipher,
  videoFormatMime,
  type VirtualDisplayFrame,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_crypto';
import {
  applySavedVdisplayPaneHeight,
  bindVdisplayControls,
  bindVdisplayShortcut,
  dismissMobileShellDrawers,
  fitVdisplayCanvasToStage,
  hideVdisplayPaneElement,
  isVdisplayPaneVisible,
  paneEl,
  registerHideVirtualBrowser,
  resetVdisplayPaneForTest,
  syncVdisplayLiveButton,
} from '@rs/vdisplay_pane';
import {
  bindCanvasInteraction,
  clearReticle,
  createVideoFrameCoalescer,
  populateSelector,
  setEmptyState,
  showReticle,
  updateModeUi,
  type VideoFrameCoalescer,
} from '@rs/vdisplay_view';

interface DisplayListResponse {
  computer_use_enabled: boolean;
  browser_available: boolean;
  sessions: VirtualDisplaySessionSummary[];
}

interface ToastFn {
  (opts: {
    icon: string;
    title: string;
    preview?: string;
    actionLabel: string;
    onAction: () => void | Promise<void>;
  }): void;
}

let activeWs: WebSocket | null = null;
let activeCipher: VdisplayCipher | null = null;
let activeSummary: VirtualDisplaySessionSummary | null = null;
let activeCoalescer: VideoFrameCoalescer | null = null;
let knownHostSessionCount = 0;
let hostCountSeq = 0;
let sendChain: Promise<void> = Promise.resolve();
let connectEpoch = 0;
let sessionGen = 0;
let sessionActive = false;
let launchInFlight = false;

const isSessionStillActive = (expectedGen: number): boolean =>
  expectedGen === sessionGen && sessionActive;
const hasOpenStream = (): boolean => Boolean(activeWs && activeWs.readyState === WebSocket.OPEN);
const hasActiveOrPendingStream = (): boolean =>
  Boolean(
    activeWs &&
      (activeWs.readyState === WebSocket.OPEN || activeWs.readyState === WebSocket.CONNECTING),
  );

function updateLiveIndicator(): void {
  syncVdisplayLiveButton(hasActiveOrPendingStream() || knownHostSessionCount > 0);
}

function applyHostSessionCount(seq: number, count: number): void {
  if (seq !== hostCountSeq) return;
  knownHostSessionCount = count;
  updateLiveIndicator();
}

function clearStreamRefs(): void {
  connectEpoch += 1;
  sendChain = Promise.resolve();
  activeCoalescer?.clear();
  activeCoalescer = null;
  clearReticle();
  activeWs = null;
  if (activeCipher) {
    activeCipher.destroy();
    activeCipher = null;
  }
  activeSummary = null;
  updateModeUi(null);
  const fp = $('rs-vdisplay-fp');
  if (fp) fp.textContent = 'E2EE';
  updateLiveIndicator();
}

function disconnectStream(): void {
  const prevWs = activeWs;
  clearStreamRefs();
  if (prevWs) {
    try {
      prevWs.close();
    } catch { /* ignore */ }
  }
}

export function resetVdisplayForTest(): void {
  sessionGen += 1;
  hostCountSeq += 1;
  sessionActive = false;
  launchInFlight = false;
  knownHostSessionCount = 0;
  disconnectStream();
  hideVdisplayPaneElement();
  resetVdisplayPaneForTest();
}

export function hideVirtualBrowserPane(): void {
  if (!hasOpenStream()) {
    sessionGen += 1;
    sessionActive = false;
    disconnectStream();
  }
  hideVdisplayPaneElement();
  updateLiveIndicator();
}

export function closeVirtualBrowser(): void {
  sessionGen += 1;
  sessionActive = false;
  disconnectStream();
  hideVdisplayPaneElement();
}

function queueEncryptedFrame(frame: VirtualDisplayFrame): void {
  const ws = activeWs;
  const cipher = activeCipher;
  if (!ws || !cipher || ws.readyState !== WebSocket.OPEN) return;
  sendChain = sendChain
    .then(async () => {
      if (ws !== activeWs || cipher !== activeCipher || ws.readyState !== WebSocket.OPEN) return;
      ws.send(await cipher.sealFrame(frame));
    })
    .catch(() => {/* connection closed */});
}

function buildVdisplayWsUrl(): string {
  const proto = globalThis.location.protocol === 'https:' ? 'wss:' : 'ws:';
  const url = new URL(`${proto}//${globalThis.location.host}${getBasePrefix()}/ws/vdisplay`);
  const tok = getToken();
  if (tok) url.searchParams.set('token', tok);
  return url.toString();
}

function showInsecureContextState(): void {
  setEmptyState(
    true,
    'Secure Context Required',
    'Virtual Browser E2EE requires HTTPS/WSS (Tailscale HTTPS) or local loopback.',
    false,
  );
}

async function attachToDisplay(displayId: string, expectedSessionGen = sessionGen): Promise<void> {
  disconnectStream();
  if (!isSessionStillActive(expectedSessionGen)) return;
  if (!isSecurePtyContext()) return showInsecureContextState();
  const myEpoch = ++connectEpoch;
  setEmptyState(true, 'Connecting E2EE stream…', 'Establishing P-256 ECDH + AES-256-GCM viewport.');

  let kp: Awaited<ReturnType<typeof createVdisplayHandshake>>;
  let ws: WebSocket;
  try {
    kp = await createVdisplayHandshake();
    if (myEpoch !== connectEpoch || !isSessionStillActive(expectedSessionGen)) return;
    ws = new WebSocket(buildVdisplayWsUrl());
  } catch (err) {
    if (myEpoch !== connectEpoch || !isSessionStillActive(expectedSessionGen)) return;
    const msg = err instanceof Error ? err.message : 'Could not connect E2EE stream';
    setEmptyState(true, 'Connection failed', msg);
    showTransientNotice(`Virtual Browser: ${msg}`);
    return;
  }

  ws.binaryType = 'arraybuffer';
  activeWs = ws;
  updateLiveIndicator();
  let handshaken = false;
  let recvChain: Promise<void> = Promise.resolve();
  const isStreamCurrent = (): boolean =>
    myEpoch === connectEpoch && isSessionStillActive(expectedSessionGen);
  const frameCoalescer = createVideoFrameCoalescer(isStreamCurrent);
  activeCoalescer = frameCoalescer;

  ws.onopen = () => {
    if (!isStreamCurrent()) return;
    updateLiveIndicator();
    ws.send(JSON.stringify({
      type: 'client_hello',
      v: VDISPLAY_PROTOCOL_VERSION,
      pub_key: kp.pubKeyB64,
      salt: kp.saltB64,
      display_id: displayId,
      max_fps: 8,
      quality: 72,
    }));
  };

  const handleInboundMessage = async (ev: MessageEvent): Promise<void> => {
    if (!isStreamCurrent()) return;
    if (!handshaken) {
      if (typeof ev.data !== 'string') {
        throw new Error('Unexpected binary frame before E2EE handshake completed');
      }
      const parsed = parseVdisplayServerHello(ev.data);
      if (parsed.type === 'error') {
        showTransientNotice(`Virtual Browser: ${parsed.message}`);
        disconnectStream();
        setEmptyState(true, 'Connection failed', parsed.message);
        return;
      }
      const { cipher, fingerprint } = await finishVdisplayHandshake(
        kp,
        'client',
        parsed.pub_key,
        parsed.salt,
      );
      if (!isStreamCurrent()) return cipher.destroy();
      if (fingerprint !== parsed.fingerprint) {
        cipher.destroy();
        disconnectStream();
        setEmptyState(true, 'Security error', 'E2EE fingerprint mismatch.');
        return;
      }
      activeCipher = cipher;
      activeSummary = parsed.session;
      handshaken = true;
      const fpEl = $('rs-vdisplay-fp');
      if (fpEl) fpEl.textContent = `E2EE ${fingerprint}`;
      updateModeUi(activeSummary);
      updateLiveIndicator();
      return;
    }

    if (activeCipher && ev.data instanceof ArrayBuffer) {
      const frame = await activeCipher.openFrame(new Uint8Array(ev.data));
      if (!isStreamCurrent()) return;
      if (frame.kind === 'video_frame') {
        frameCoalescer.enqueue({
          width: frame.width,
          height: frame.height,
          mime: videoFormatMime(frame.format),
          seq: frame.seq,
          payload: frame.payload,
        });
      } else if (frame.kind === 'state') {
        activeSummary = frame.summary;
        updateModeUi(activeSummary);
      } else if (frame.kind === 'reticle') {
        showReticle(frame.reticle, activeSummary);
      } else if (frame.kind === 'error') {
        showTransientNotice(frame.message);
      } else if (frame.kind === 'closed') {
        disconnectStream();
        setEmptyState(true, 'Browser Closed', frame.reason);
        if (isSessionStillActive(expectedSessionGen)) {
          void refreshSessionsList(false, undefined, expectedSessionGen);
        }
      }
    }
  };

  ws.onmessage = (ev: MessageEvent) => {
    recvChain = recvChain
      .then(() => handleInboundMessage(ev))
      .catch((err: unknown) => {
        if (myEpoch !== connectEpoch) return;
        const msg = err instanceof Error ? err.message : 'Virtual Display stream error';
        disconnectStream();
        setEmptyState(true, 'Stream Error', msg);
        showTransientNotice(`Virtual Browser: ${msg}`);
      });
  };

  ws.onclose = () => {
    if (myEpoch !== connectEpoch) return;
    frameCoalescer.clear();
    clearStreamRefs();
    if (isSessionStillActive(expectedSessionGen)) {
      if (!isVdisplayPaneVisible()) sessionActive = false;
      else setEmptyState(true, 'Disconnected', 'Virtual Browser stream disconnected.');
    }
  };
}

async function probeHostSessionsForBadge(): Promise<void> {
  const mySeq = ++hostCountSeq;
  try {
    const resp = await api.apiGet<DisplayListResponse>('/api/vdisplay/sessions');
    applyHostSessionCount(mySeq, resp.sessions?.length ?? 0);
  } catch { /* ignore background probe errors */ }
}

async function refreshSessionsList(
  autoAttach: boolean,
  preferId?: string,
  expectedSessionGen = sessionGen,
): Promise<void> {
  const mySeq = ++hostCountSeq;
  try {
    const resp = await api.apiGet<DisplayListResponse>('/api/vdisplay/sessions');
    const sessions = resp.sessions ?? [];
    applyHostSessionCount(mySeq, sessions.length);
    if (!isSessionStillActive(expectedSessionGen)) return;
    const target = preferId
      ? sessions.find((s) => s.id === preferId)
      : sessions[sessions.length - 1];
    populateSelector(sessions, target?.id);
    if (autoAttach && target) {
      await attachToDisplay(target.id, expectedSessionGen);
    } else if (!target) {
      activeSummary = null;
      updateModeUi(null);
      setEmptyState(
        true,
        resp.browser_available ? 'No Active Virtual Browser' : 'No Chromium Browser Found',
        resp.browser_available
          ? 'Launch an isolated headless sandbox browser. It never touches your real display, cookies, or input devices.'
          : 'Install Chrome, Chromium, Brave, or Edge on the host (or set REDSTART_BROWSER_BIN) to enable Virtual Browser.',
        resp.browser_available,
      );
    }
  } catch (err) {
    if (!isSessionStillActive(expectedSessionGen)) return;
    setEmptyState(
      true,
      'Unavailable',
      err instanceof Error ? err.message : 'Failed loading displays',
    );
  }
}

async function launchNewBrowser(initialUrl?: string): Promise<void> {
  if (!isSecurePtyContext()) return showInsecureContextState();
  if (launchInFlight) return;
  const mySessionGen = ++sessionGen;
  sessionActive = true;
  launchInFlight = true;
  setEmptyState(true, 'Launching sandboxed browser…', 'Starting isolated headless profile.');
  try {
    const created = await api.apiPost<VirtualDisplaySessionSummary>('/api/vdisplay/sessions', {
      url: initialUrl || 'about:blank',
      control_mode: 'human_control',
    });
    if (!isSessionStillActive(mySessionGen)) return;
    if (!created) throw new Error('Empty response creating virtual browser');
    await refreshSessionsList(false, created.id, mySessionGen);
    if (!isSessionStillActive(mySessionGen)) return;
    await attachToDisplay(created.id, mySessionGen);
  } catch (err) {
    if (!isSessionStillActive(mySessionGen)) return;
    setEmptyState(
      true,
      'Launch Failed',
      err instanceof Error ? err.message : 'Could not launch virtual browser',
    );
  } finally {
    launchInFlight = false;
  }
}

export async function openVirtualBrowserDialog(preferDisplayId?: string): Promise<void> {
  const pane = paneEl();
  if (!pane) return;
  dismissMobileShellDrawers();
  hidePrivateShell();
  const wasActive = sessionActive;
  sessionActive = true;
  if (pane.hidden) {
    applySavedVdisplayPaneHeight(pane);
    pane.hidden = false;
  }
  fitVdisplayCanvasToStage();
  if (!isSecurePtyContext()) {
    disconnectStream();
    return showInsecureContextState();
  }
  if (
    wasActive && hasActiveOrPendingStream() &&
    (!preferDisplayId || activeSummary?.id === preferDisplayId)
  ) {
    return;
  }
  const mySessionGen = ++sessionGen;
  await refreshSessionsList(true, preferDisplayId, mySessionGen);
}

function sendControl(mode: DisplayControlMode): void {
  if (activeSummary) queueEncryptedFrame({ kind: 'control', mode });
}

export function handleVdisplayPhoneAction(
  params: Record<string, unknown>,
  showToast: ToastFn,
): boolean {
  if (params.action === 'vdisplay_changed') {
    if (sessionActive) {
      void refreshSessionsList(isVdisplayPaneVisible() && !activeWs, activeSummary?.id);
    } else {
      void probeHostSessionsForBadge();
    }
    return true;
  }
  if (params.action === 'notify' && typeof params.display_id === 'string' && params.display_id) {
    const displayId = params.display_id;
    void probeHostSessionsForBadge();
    showToast({
      icon: 'eye',
      title: typeof params.title === 'string' ? params.title : 'Virtual Browser Needs You',
      preview: typeof params.body === 'string' ? params.body : undefined,
      actionLabel: 'Take Over',
      onAction: () => openVirtualBrowserDialog(displayId),
    });
    return true;
  }
  return false;
}

export function bindVirtualDisplay(): void {
  registerHideVirtualBrowser(hideVirtualBrowserPane);
  bindVdisplayControls(paneEl(), {
    onOpen: () => void openVirtualBrowserDialog(),
    onHide: () => hideVirtualBrowserPane(),
    onClose: () => closeVirtualBrowser(),
    onNew: () => void launchNewBrowser(),
    onSelect: (id) => {
      const mySessionGen = ++sessionGen;
      void attachToDisplay(id, mySessionGen);
    },
    onControl: (mode) => sendControl(mode),
    onKill: () => {
      if (!activeSummary) return;
      const mySessionGen = ++sessionGen;
      const id = activeSummary.id;
      disconnectStream();
      void fetch(`${getBasePrefix()}/api/vdisplay/sessions/${encodeURIComponent(id)}`, {
        method: 'DELETE',
        headers: api.authHeaders(),
      }).catch(() => {/* ignore */}).finally(() => {
        if (isSessionStillActive(mySessionGen)) {
          void refreshSessionsList(isVdisplayPaneVisible(), undefined, mySessionGen);
        } else {
          void probeHostSessionsForBadge();
        }
      });
    },
    onHistory: (direction) =>
      queueEncryptedFrame({ kind: 'input', event: { kind: 'history', direction } }),
    onSubmitUrl: (raw) => {
      const withScheme = /^https?:\/\//i.test(raw) || raw.toLowerCase() === 'about:blank'
        ? raw
        : `https://${raw}`;
      const safe = validateSandboxUrl(withScheme);
      if (!safe) {
        showTransientNotice('Only http://, https://, and about:blank URLs are allowed.');
        return;
      }
      if (!activeSummary) return void launchNewBrowser(safe);
      if (activeSummary.control_mode !== 'human_control') sendControl('human_control');
      queueEncryptedFrame({ kind: 'input', event: { kind: 'navigate', url: safe } });
    },
  });

  bindCanvasInteraction(() => activeSummary, queueEncryptedFrame);
  bindVdisplayShortcut(() => {
    if (isVdisplayPaneVisible()) hideVirtualBrowserPane();
    else void openVirtualBrowserDialog();
  });
  if (isSecurePtyContext()) void probeHostSessionsForBadge();
}
