/// <reference lib="deno.ns" />
import { assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';
import {
  createVdisplayHandshake,
  finishVdisplayHandshake,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_crypto';
import {
  bindVirtualDisplay,
  closeVirtualBrowser,
  handleVdisplayPhoneAction,
  hideVirtualBrowserPane,
  openVirtualBrowserDialog,
  resetVdisplayForTest,
} from '@rs/vdisplay';
import { isVdisplayMaximized, isVdisplayPaneVisible } from '@rs/vdisplay_pane';
import { showReticle } from '@rs/vdisplay_view';

interface FakeSocket {
  readyState: number;
  binaryType: string;
  onopen: (() => void) | null;
  onmessage: ((ev: MessageEvent) => void) | null;
  onclose: (() => void) | null;
  sent: unknown[];
  closed: boolean;
  send(data: unknown): void;
  close(): void;
}

const SAMPLE_SUMMARY: VirtualDisplaySessionSummary = {
  id: 'vd-pane-1',
  backend: 'mock-cdp',
  url: 'https://example.com',
  title: 'Example',
  width: 1280,
  height: 800,
  control_mode: 'human_control',
  computer_use_enabled: true,
  viewer_count: 1,
  created_at_ms: 1,
  last_activity_ms: 2,
};

function buildPaneDom() {
  const main = makeMockEl('main');
  main.classList.add('rs-main');
  main.clientHeight = 900;

  const pane = makeMockEl('section', 'rs-vdisplay-pane');
  pane.classList.add('rs-vdisplay-pane');
  pane.hidden = true;
  const props = new Map<string, string>();
  pane.style = {
    setProperty: (k: string, v: string) => void props.set(k, v),
    removeProperty: (k: string) => void props.delete(k),
  } as unknown as Record<string, string>;
  pane.getBoundingClientRect = () => ({
    left: 0,
    top: 480,
    right: 1200,
    bottom: 900,
    width: 1200,
    height: 420,
  });
  main.appendChild(pane);

  const resizer = makeMockEl('div', 'rs-vdisplay-resizer');
  const btn = makeMockEl('button', 'rs-vdisplay-btn');
  const hideBtn = makeMockEl('button', 'rs-vdisplay-hide-btn');
  const maxBtn = makeMockEl('button', 'rs-vdisplay-max-btn');
  const iconMax = makeMockEl('span');
  iconMax.classList.add('rs-vdisplay-icon-max');
  const iconMin = makeMockEl('span');
  iconMin.classList.add('rs-vdisplay-icon-min');
  iconMin.hidden = true;
  maxBtn.appendChild(iconMax);
  maxBtn.appendChild(iconMin);
  const closeBtn = makeMockEl('button', 'rs-vdisplay-close-btn');
  const stage = makeMockEl('div', 'rs-vdisplay-stage');
  stage.getBoundingClientRect = () => ({
    left: 0,
    top: 0,
    right: 1200,
    bottom: 280,
    width: 1200,
    height: 280,
  });
  const canvas = makeMockEl('canvas', 'rs-vdisplay-canvas');
  canvas.getContext = () => ({ drawImage: () => {} });
  canvas.getBoundingClientRect = () => ({
    left: 376,
    top: 0,
    right: 824,
    bottom: 280,
    width: 448,
    height: 280,
  });

  const byId: Record<string, ReturnType<typeof makeMockEl>> = {
    'rs-vdisplay-pane': pane,
    'rs-vdisplay-resizer': resizer,
    'rs-vdisplay-btn': btn,
    'rs-vdisplay-hide-btn': hideBtn,
    'rs-vdisplay-max-btn': maxBtn,
    'rs-vdisplay-close-btn': closeBtn,
    'rs-vdisplay-stage': stage,
    'rs-vdisplay-canvas': canvas,
  };
  for (
    const id of [
      'rs-vdisplay-fp',
      'rs-vdisplay-empty',
      'rs-vdisplay-empty-title',
      'rs-vdisplay-empty-msg',
      'rs-vdisplay-mode-pill',
      'rs-vdisplay-take-btn',
      'rs-vdisplay-pause-btn',
      'rs-vdisplay-handback-btn',
      'rs-vdisplay-kill-btn',
      'rs-vdisplay-takeover-banner',
      'rs-vdisplay-url',
      'rs-vdisplay-dims',
      'rs-vdisplay-select',
      'rs-vdisplay-reticle',
      'rs-vdisplay-reticle-label',
      'rs-vdisplay-new-btn',
    ]
  ) {
    byId[id] = makeMockEl('div', id);
  }
  return {
    main,
    pane,
    resizer,
    btn,
    maxBtn,
    iconMax,
    iconMin,
    props,
    doc: makeMockDocument(byId),
  };
}

Deno.test('Virtual Browser bottom pane: live dot, maximize/Escape, hide keeps stream, close disconnects', async () => {
  resetAllClientState();
  resetVdisplayForTest();

  const { main, resizer, btn, maxBtn, iconMax, iconMin, props, doc } = buildPaneDom();
  const storage = new Map<string, string>();
  const sockets: FakeSocket[] = [];
  class FakeWs implements FakeSocket {
    static readonly OPEN = 1;
    static readonly CONNECTING = 0;
    readyState = 1;
    binaryType = 'arraybuffer';
    onopen: (() => void) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;
    onclose: (() => void) | null = null;
    sent: unknown[] = [];
    closed = false;
    constructor(_url: string) {
      sockets.push(this);
    }
    send(data: unknown): void {
      this.sent.push(data);
    }
    close(): void {
      this.closed = true;
      this.readyState = 3;
    }
  }

  let currentSessions: VirtualDisplaySessionSummary[] = [SAMPLE_SUMMARY];

  await withBrowserEnv(
    {
      document: doc,
      window: {
        innerHeight: 900,
        isSecureContext: true,
        location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      },
      innerHeight: 900,
      location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      localStorage: {
        getItem: (k: string) => storage.get(k) ?? null,
        setItem: (k: string, v: string) => void storage.set(k, v),
        removeItem: (k: string) => void storage.delete(k),
      },
      WebSocket: FakeWs,
      createImageBitmap: () => Promise.resolve({ close: () => {} }),
    },
    async () => {
      await withApiClient(
        {
          get: <T>() =>
            Promise.resolve({
              computer_use_enabled: true,
              browser_available: true,
              sessions: currentSessions,
            } as T),
        },
        async () => {
          bindVirtualDisplay();
          await flushAsync();

          // Boot probe lights up the activity dot when a host virtual browser exists.
          assertStrictEqual(btn.classList.contains('is-vdisplay-live'), true);
          assertStrictEqual(isVdisplayPaneVisible(), false);

          // Open bottom pane -> connects E2EE stream.
          await openVirtualBrowserDialog('vd-pane-1');
          assertStrictEqual(isVdisplayPaneVisible(), true);
          assertStrictEqual(sockets.length, 1);

          const ws = sockets[0]!;
          ws.onopen?.();
          const clientHello = JSON.parse(String(ws.sent[0])) as {
            pub_key: string;
            salt: string;
          };
          const serverKp = await createVdisplayHandshake();
          const { cipher: serverCipher, fingerprint } = await finishVdisplayHandshake(
            serverKp,
            'server',
            clientHello.pub_key,
            clientHello.salt,
          );
          ws.onmessage?.({
            data: JSON.stringify({
              type: 'server_hello',
              v: 1,
              pub_key: serverKp.pubKeyB64,
              salt: serverKp.saltB64,
              fingerprint,
              session: SAMPLE_SUMMARY,
            }),
          } as MessageEvent);
          for (let i = 0; i < 6; i += 1) await flushAsync();

          // Keyboard resizer persists height; double-click resets it.
          resizer.dispatchEvent({
            type: 'keydown',
            key: 'ArrowUp',
            preventDefault: () => {},
          });
          assertStrictEqual(props.get('--rs-vdisplay-pane-h'), '452px');
          assertStrictEqual(storage.get('rs_vdisplay_pane_height'), '452');
          resizer.dispatchEvent({ type: 'dblclick' });
          assertStrictEqual(props.has('--rs-vdisplay-pane-h'), false);

          // Maximize toggles full-screen classes & icons; document Escape restores even when focus is outside pane.
          maxBtn.onclick?.();
          assertStrictEqual(isVdisplayMaximized(), true);
          assertStrictEqual(main.classList.contains('is-vdisplay-maximized'), true);
          assertStrictEqual(maxBtn.getAttribute('aria-pressed'), 'true');
          assertStrictEqual(iconMax.hidden, true);
          assertStrictEqual(iconMin.hidden, false);

          doc.dispatchEvent({ type: 'keydown', key: 'Escape', preventDefault: () => {} });
          assertStrictEqual(isVdisplayMaximized(), false);
          assertStrictEqual(main.classList.contains('is-vdisplay-maximized'), false);

          // Pillarboxed reticle aligns against the scaled canvas rect inside stage.
          showReticle(
            { x: 128, y: 160, action: 'click', label: 'Btn', expires_ms: 800 },
            SAMPLE_SUMMARY,
          );
          assertStrictEqual(doc.getElementById('rs-vdisplay-reticle')?.style.left, '420.8px');
          assertStrictEqual(doc.getElementById('rs-vdisplay-reticle')?.style.top, '56px');

          // Hide keeps E2EE stream alive and leaves activity dot lit; reopen reuses socket.
          hideVirtualBrowserPane();
          assertStrictEqual(isVdisplayPaneVisible(), false);
          assertStrictEqual(ws.closed, false, 'hiding pane must keep E2EE stream alive');
          assertStrictEqual(btn.classList.contains('is-vdisplay-live'), true);

          await openVirtualBrowserDialog('vd-pane-1');
          assertStrictEqual(isVdisplayPaneVisible(), true);
          assertStrictEqual(sockets.length, 1, 'reopening hidden pane must reuse live socket');

          // Close disconnects stream; clearing host sessions turns off activity dot.
          closeVirtualBrowser();
          assertStrictEqual(ws.closed, true);
          assertStrictEqual(isVdisplayPaneVisible(), false);

          currentSessions = [];
          handleVdisplayPhoneAction({ action: 'vdisplay_changed' }, () => {});
          await flushAsync();
          assertStrictEqual(btn.classList.contains('is-vdisplay-live'), false);

          serverCipher.destroy();
        },
      );
    },
  );
  resetVdisplayForTest();
});

Deno.test('Virtual Browser: fences stale host-session probes and blocks launch on insecure HTTP', async () => {
  resetAllClientState();
  resetVdisplayForTest();

  const { btn, doc } = buildPaneDom();
  const pendingResolvers: Array<(sessions: VirtualDisplaySessionSummary[]) => void> = [];
  let postCalls = 0;

  await withBrowserEnv(
    {
      document: doc,
      window: {
        innerHeight: 900,
        isSecureContext: true,
        location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      },
      innerHeight: 900,
      location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
    },
    async () => {
      await withApiClient(
        {
          get: <T>() =>
            new Promise<T>((resolve) => {
              pendingResolvers.push((sessions) =>
                resolve({
                  computer_use_enabled: true,
                  browser_available: true,
                  sessions,
                } as T)
              );
            }),
        },
        async () => {
          bindVirtualDisplay();
          // Second probe starts after first, resolves FIRST with empty list.
          handleVdisplayPhoneAction({ action: 'vdisplay_changed' }, () => {});
          assertStrictEqual(pendingResolvers.length, 2);
          pendingResolvers[1]!([]);
          await flushAsync();
          assertStrictEqual(btn.classList.contains('is-vdisplay-live'), false);

          // Stale first probe resolves LATE with 1 session -> must be ignored!
          pendingResolvers[0]!([SAMPLE_SUMMARY]);
          await flushAsync();
          assertStrictEqual(
            btn.classList.contains('is-vdisplay-live'),
            false,
            'stale probe must not re-light activity dot',
          );
        },
      );
    },
  );

  // Insecure LAN HTTP must block launch without POSTing /api/vdisplay/sessions.
  resetVdisplayForTest();
  await withBrowserEnv(
    {
      document: doc,
      isSecureContext: false,
      window: {
        innerHeight: 900,
        isSecureContext: false,
        location: { protocol: 'http:', host: '192.168.1.20:9123', hostname: '192.168.1.20' },
      },
      innerHeight: 900,
      location: { protocol: 'http:', host: '192.168.1.20:9123', hostname: '192.168.1.20' },
    },
    async () => {
      await withApiClient(
        {
          post: <T>() => {
            postCalls += 1;
            return Promise.resolve(SAMPLE_SUMMARY as T);
          },
        },
        async () => {
          bindVirtualDisplay();
          await openVirtualBrowserDialog();
          doc.getElementById('rs-vdisplay-new-btn')?.onclick?.();
          await flushAsync();
          assertStrictEqual(postCalls, 0, 'insecure HTTP must never POST /api/vdisplay/sessions');
          assertStrictEqual(
            doc.getElementById('rs-vdisplay-empty-title')?.textContent,
            'Secure Context Required',
          );
        },
      );
    },
  );
  resetVdisplayForTest();
});
