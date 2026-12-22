/**
 * Sandboxed Virtual Browser session & E2EE WebSocket controller.
 */
import * as api from '@rs/api';
import { $, getBasePrefix, getToken } from '@rs/dom';
import { isSecurePtyContext } from '@rs/pty_crypto';
import { showTransientNotice } from '@rs/state';
import {
  createVdisplayHandshake,
  type DisplayControlMode,
  finishVdisplayHandshake,
  validateSandboxUrl,
  VDISPLAY_PROTOCOL_VERSION,
  type VdisplayCipher,
  type VdisplayServerHello,
  videoFormatMime,
  type VirtualDisplayFrame,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_crypto';
import {
  bindCanvasInteraction,
  createVideoFrameCoalescer,
  dialogEl,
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
let sendChain: Promise<void> = Promise.resolve();
let connectEpoch = 0;
let dialogGen = 0;

function isDialogStillActive(expectedGen: number): boolean {
  return expectedGen === dialogGen && Boolean(dialogEl()?.open);
}

function isSessionSummary(val: unknown): val is VirtualDisplaySessionSummary {
  if (!val || typeof val !== 'object') return false;
  return (
    'id' in val && typeof val.id === 'string' &&
    'url' in val && typeof val.url === 'string' &&
    'control_mode' in val && typeof val.control_mode === 'string'
  );
}

function parseServerHello(raw: string): VdisplayServerHello | { type: 'error'; message: string } {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error('Malformed virtual display handshake JSON');
  }
  if (!parsed || typeof parsed !== 'object' || !('type' in parsed)) {
    throw new Error('Invalid virtual display handshake payload');
  }
  if (parsed.type === 'error') {
    const message = 'message' in parsed && typeof parsed.message === 'string'
      ? parsed.message
      : 'Handshake rejected';
    return { type: 'error', message };
  }
  if (
    parsed.type !== 'server_hello' ||
    !('v' in parsed) || parsed.v !== VDISPLAY_PROTOCOL_VERSION ||
    !('pub_key' in parsed) || typeof parsed.pub_key !== 'string' ||
    !('salt' in parsed) || typeof parsed.salt !== 'string' ||
    !('fingerprint' in parsed) || typeof parsed.fingerprint !== 'string' ||
    !('session' in parsed) || !isSessionSummary(parsed.session)
  ) {
    throw new Error('Invalid or unsupported virtual display server_hello');
  }
  return {
    type: 'server_hello',
    v: parsed.v,
    pub_key: parsed.pub_key,
    salt: parsed.salt,
    fingerprint: parsed.fingerprint,
    session: parsed.session,
  };
}

function disconnectStream(): void {
  connectEpoch += 1;
  sendChain = Promise.resolve();
  activeCoalescer?.clear();
  activeCoalescer = null;
  if (activeWs) {
    try {
      activeWs.close();
    } catch { /* ignore */ }
    activeWs = null;
  }
  if (activeCipher) {
    activeCipher.destroy();
    activeCipher = null;
  }
  activeSummary = null;
  updateModeUi(null);
  const fp = $('rs-vdisplay-fp');
  if (fp) fp.textContent = 'E2EE';
}

export function resetVdisplayForTest(): void {
  dialogGen += 1;
  disconnectStream();
  activeSummary = null;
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

async function attachToDisplay(displayId: string, expectedDialogGen = dialogGen): Promise<void> {
  disconnectStream();
  if (!isDialogStillActive(expectedDialogGen)) return;
  if (!isSecurePtyContext()) {
    setEmptyState(
      true,
      'Secure Context Required',
      'Virtual Browser E2EE requires HTTPS/WSS (Tailscale HTTPS) or local loopback.',
    );
    return;
  }
  const myEpoch = ++connectEpoch;
  setEmptyState(true, 'Connecting E2EE stream…', 'Establishing P-256 ECDH + AES-256-GCM viewport.');

  const kp = await createVdisplayHandshake();
  if (myEpoch !== connectEpoch || !isDialogStillActive(expectedDialogGen)) return;

  const ws = new WebSocket(buildVdisplayWsUrl());
  ws.binaryType = 'arraybuffer';
  activeWs = ws;
  let handshaken = false;
  let recvChain: Promise<void> = Promise.resolve();
  const isStreamCurrent = (): boolean =>
    myEpoch === connectEpoch && isDialogStillActive(expectedDialogGen);
  const frameCoalescer = createVideoFrameCoalescer(isStreamCurrent);
  activeCoalescer = frameCoalescer;

  ws.onopen = () => {
    if (myEpoch !== connectEpoch || !isDialogStillActive(expectedDialogGen)) return;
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
    if (myEpoch !== connectEpoch || !isDialogStillActive(expectedDialogGen)) return;
    if (!handshaken) {
      if (typeof ev.data !== 'string') {
        throw new Error('Unexpected binary frame before E2EE handshake completed');
      }
      const parsed = parseServerHello(ev.data);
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
      if (myEpoch !== connectEpoch || !isDialogStillActive(expectedDialogGen)) {
        cipher.destroy();
        return;
      }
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
        if (isDialogStillActive(expectedDialogGen)) {
          void refreshSessionsList(false, undefined, expectedDialogGen);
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
    connectEpoch += 1;
    sendChain = Promise.resolve();
    frameCoalescer.clear();
    if (activeCoalescer === frameCoalescer) activeCoalescer = null;
    activeWs = null;
    if (activeCipher) {
      activeCipher.destroy();
      activeCipher = null;
    }
    activeSummary = null;
    updateModeUi(null);
    const fp = $('rs-vdisplay-fp');
    if (fp) fp.textContent = 'E2EE';
    if (isDialogStillActive(expectedDialogGen)) {
      setEmptyState(true, 'Disconnected', 'Virtual Browser stream disconnected.');
    }
  };
}

async function refreshSessionsList(
  autoAttach: boolean,
  preferId?: string,
  expectedDialogGen = dialogGen,
): Promise<void> {
  try {
    const resp = await api.apiGet<DisplayListResponse>('/api/vdisplay/sessions');
    if (!isDialogStillActive(expectedDialogGen)) return;
    const sessions = resp.sessions ?? [];
    const target = preferId
      ? sessions.find((s) => s.id === preferId)
      : sessions[sessions.length - 1];
    populateSelector(sessions, target?.id);
    if (autoAttach && target) {
      await attachToDisplay(target.id, expectedDialogGen);
    } else if (!target) {
      activeSummary = null;
      updateModeUi(null);
      setEmptyState(
        true,
        resp.browser_available ? 'No Active Virtual Browser' : 'No Chromium Browser Found',
        resp.browser_available
          ? 'Launch an isolated headless sandbox browser. It never touches your real display, cookies, or input devices.'
          : 'Install Chrome, Chromium, Brave, or Edge on the host (or set REDSTART_BROWSER_BIN) to enable Virtual Browser.',
      );
    }
  } catch (err) {
    if (!isDialogStillActive(expectedDialogGen)) return;
    setEmptyState(
      true,
      'Unavailable',
      err instanceof Error ? err.message : 'Failed loading displays',
    );
  }
}

async function launchNewBrowser(initialUrl?: string): Promise<void> {
  const myDialogGen = dialogGen;
  if (!isDialogStillActive(myDialogGen)) return;
  setEmptyState(true, 'Launching sandboxed browser…', 'Starting isolated headless profile.');
  try {
    const created = await api.apiPost<VirtualDisplaySessionSummary>('/api/vdisplay/sessions', {
      url: initialUrl || 'about:blank',
      control_mode: 'human_control',
    });
    if (!isDialogStillActive(myDialogGen)) return;
    if (!created) throw new Error('Empty response creating virtual browser');
    await refreshSessionsList(false, created.id, myDialogGen);
    if (!isDialogStillActive(myDialogGen)) return;
    await attachToDisplay(created.id, myDialogGen);
  } catch (err) {
    if (!isDialogStillActive(myDialogGen)) return;
    setEmptyState(
      true,
      'Launch Failed',
      err instanceof Error ? err.message : 'Could not launch virtual browser',
    );
  }
}

export async function openVirtualBrowserDialog(preferDisplayId?: string): Promise<void> {
  const dlg = dialogEl();
  if (!dlg) return;
  const myDialogGen = ++dialogGen;
  if (!dlg.open) dlg.showModal();
  await refreshSessionsList(true, preferDisplayId, myDialogGen);
}

function sendControl(mode: DisplayControlMode): void {
  if (activeSummary) queueEncryptedFrame({ kind: 'control', mode });
}

export function handleVdisplayPhoneAction(
  params: Record<string, unknown>,
  showToast: ToastFn,
): boolean {
  if (params.action === 'vdisplay_changed') {
    if (dialogEl()?.open) void refreshSessionsList(!activeWs);
    return true;
  }
  if (params.action === 'notify' && typeof params.display_id === 'string' && params.display_id) {
    const displayId = params.display_id;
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
  const btn = $('rs-vdisplay-btn');
  if (btn) btn.onclick = () => void openVirtualBrowserDialog();

  const dlg = dialogEl();
  const closeBtn = $('rs-vdisplay-modal-close');
  if (closeBtn) closeBtn.onclick = () => dlg?.close();
  dlg?.addEventListener('close', () => {
    dialogGen += 1;
    disconnectStream();
  });

  const newBtn = $('rs-vdisplay-new-btn');
  if (newBtn) newBtn.onclick = () => void launchNewBrowser();
  const launchCta = $('rs-vdisplay-launch-cta');
  if (launchCta) launchCta.onclick = () => void launchNewBrowser();

  const sel = $<HTMLSelectElement>('rs-vdisplay-select');
  if (sel) sel.onchange = () => sel.value && void attachToDisplay(sel.value, dialogGen);

  const takeBtn = $('rs-vdisplay-take-btn');
  if (takeBtn) takeBtn.onclick = () => sendControl('human_control');
  const pauseBtn = $('rs-vdisplay-pause-btn');
  if (pauseBtn) pauseBtn.onclick = () => sendControl('paused');
  const handbackBtn = $('rs-vdisplay-handback-btn');
  if (handbackBtn) handbackBtn.onclick = () => sendControl('agent_autonomous');

  const killBtn = $('rs-vdisplay-kill-btn');
  if (killBtn) {
    killBtn.onclick = async () => {
      if (!activeSummary) return;
      const myDialogGen = dialogGen;
      const id = activeSummary.id;
      disconnectStream();
      try {
        await fetch(`${getBasePrefix()}/api/vdisplay/sessions/${encodeURIComponent(id)}`, {
          method: 'DELETE',
          headers: api.authHeaders(),
        });
      } catch { /* ignore */ }
      if (!isDialogStillActive(myDialogGen)) return;
      await refreshSessionsList(true, undefined, myDialogGen);
    };
  }

  for (
    const [id, direction] of [
      ['rs-vdisplay-back', 'back'],
      ['rs-vdisplay-fwd', 'forward'],
      ['rs-vdisplay-reload', 'reload'],
    ] as const
  ) {
    const el = $(id);
    if (el) {
      el.onclick = () =>
        queueEncryptedFrame({ kind: 'input', event: { kind: 'history', direction } });
    }
  }

  const urlForm = $<HTMLFormElement>('rs-vdisplay-url-form');
  if (urlForm) {
    urlForm.onsubmit = (ev: SubmitEvent) => {
      ev.preventDefault();
      const raw = $<HTMLInputElement>('rs-vdisplay-url')?.value.trim() ?? '';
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
    };
  }

  bindCanvasInteraction(() => activeSummary, queueEncryptedFrame);

  document.addEventListener('keydown', (ev) => {
    if (ev.altKey && !ev.ctrlKey && !ev.metaKey && ev.key.toLowerCase() === 'b') {
      ev.preventDefault();
      void openVirtualBrowserDialog();
    }
  });
}
