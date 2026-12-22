/// <reference lib="deno.ns" />
import { assertDeepEqual, assertNotStrictEqual, assertStrictEqual, fail } from './assert.ts';
import { derivePtyCipherFromShared } from '@rs/pty_crypto';
import {
  createVdisplayHandshake,
  deriveVdisplayCipherFromShared,
  finishVdisplayHandshake,
  mapClientPointToViewport,
  validateSandboxUrl,
  type VirtualDisplayFrame,
} from '@rs/vdisplay_crypto';

async function expectRejects(fn: () => Promise<unknown>): Promise<void> {
  try {
    await fn();
  } catch {
    return;
  }
  fail('Expected promise to reject');
}

Deno.test('validateSandboxUrl permits http/https/about:blank and blocks dangerous schemes', () => {
  assertStrictEqual(validateSandboxUrl('about:blank'), 'about:blank');
  assertStrictEqual(
    validateSandboxUrl('HTTPS://Example.com/path?a=1'),
    'https://Example.com/path?a=1',
  );
  assertStrictEqual(validateSandboxUrl('http://127.0.0.1:3000'), 'http://127.0.0.1:3000');

  for (
    const blocked of [
      '',
      'file:///etc/passwd',
      'javascript:alert(1)',
      'data:text/html,<h1>hi</h1>',
      'chrome://settings',
      'devtools://devtools/bundled/inspector.html',
      'http://user:pass@example.com',
      'https://example.com/a b',
    ]
  ) {
    assertStrictEqual(validateSandboxUrl(blocked), null, `expected blocked: ${blocked}`);
  }
});

Deno.test('mapClientPointToViewport scales and clamps pointer coordinates accurately', () => {
  const pt = mapClientPointToViewport(
    350,
    250,
    { left: 100, top: 50, width: 500, height: 400 },
    1280,
    800,
  );
  assertStrictEqual(pt.x, 640);
  assertStrictEqual(pt.y, 400);

  const clamped = mapClientPointToViewport(
    -20,
    9999,
    { left: 0, top: 0, width: 500, height: 400 },
    1280,
    800,
  );
  assertStrictEqual(clamped.x, 0);
  assertStrictEqual(clamped.y, 800);
});

Deno.test('vdisplay WebCrypto ECDH + AES-256-GCM round-trips frames, rejects replay/tamper, and separates domain from PTY', async () => {
  const cKp = await createVdisplayHandshake();
  const sKp = await createVdisplayHandshake();

  const { cipher: client, fingerprint: cFp } = await finishVdisplayHandshake(
    cKp,
    'client',
    sKp.pubKeyB64,
    sKp.saltB64,
  );
  const { cipher: server, fingerprint: sFp } = await finishVdisplayHandshake(
    sKp,
    'server',
    cKp.pubKeyB64,
    cKp.saltB64,
  );
  assertStrictEqual(cFp, sFp);

  const s2cFrames: VirtualDisplayFrame[] = [
    {
      kind: 'video_frame',
      format: 'jpeg',
      width: 1280,
      height: 800,
      seq: 7,
      payload: new Uint8Array([0xff, 0xd8, 0xff, 0xd9]),
    },
    {
      kind: 'reticle',
      reticle: { x: 120, y: 80, action: 'click', label: 'Sign in', expires_ms: 1200 },
    },
    { kind: 'keepalive' },
    { kind: 'error', message: 'take control first' },
    { kind: 'closed', reason: 'done' },
  ];

  for (const f of s2cFrames) {
    const wire = await server.sealFrame(f);
    const decoded = await client.openFrame(wire);
    if (f.kind === 'video_frame' && decoded.kind === 'video_frame') {
      assertStrictEqual(decoded.format, f.format);
      assertStrictEqual(decoded.width, f.width);
      assertStrictEqual(decoded.height, f.height);
      assertStrictEqual(decoded.seq, f.seq);
      assertDeepEqual(Array.from(decoded.payload), Array.from(f.payload));
    } else {
      assertDeepEqual(decoded, f);
    }
  }

  const wireCtrl = await client.sealFrame({ kind: 'control', mode: 'human_control' });
  const tampered = wireCtrl.slice();
  tampered[tampered.length - 1] = (tampered[tampered.length - 1] ?? 0) ^ 0x01;
  await expectRejects(() => server.openFrame(tampered));

  const decodedCtrl = await server.openFrame(wireCtrl);
  assertDeepEqual(decodedCtrl, { kind: 'control', mode: 'human_control' });
  await expectRejects(() => server.openFrame(wireCtrl));

  // Verify domain separation from PTY with identical raw ECDH inputs.
  const shared = new Uint8Array(32).fill(0x42);
  const cPub = new Uint8Array(65).fill(0x11);
  cPub[0] = 0x04;
  const sPub = new Uint8Array(65).fill(0x22);
  sPub[0] = 0x04;
  const cSalt = new Uint8Array(32).fill(0x33);
  const sSalt = new Uint8Array(32).fill(0x44);
  const vdRes = await deriveVdisplayCipherFromShared('client', shared, cPub, sPub, cSalt, sSalt);
  const ptyRes = await derivePtyCipherFromShared('client', shared, cPub, sPub, cSalt, sSalt);
  assertNotStrictEqual(vdRes.fingerprint, ptyRes.fingerprint);
  vdRes.cipher.destroy();
  ptyRes.cipher.destroy();
  client.destroy();
  server.destroy();
});

Deno.test('VD-CONC-01 & VD-CONC-09: Web UI serializes server_hello + seq=0..2 bursts and cancels attach on dialog close', async () => {
  const {
    flushAsync,
    makeMockDocument,
    makeMockEl,
    resetAllClientState,
    withApiClient,
    withBrowserEnv,
  } = await import('./test_env.ts');
  const {
    bindVirtualDisplay,
    closeVirtualBrowser,
    openVirtualBrowserDialog,
    resetVdisplayForTest,
  } = await import('@rs/vdisplay');

  resetAllClientState();
  resetVdisplayForTest();

  const pane = makeMockEl('section', 'rs-vdisplay-pane');
  pane.hidden = true;
  const canvas = makeMockEl('canvas', 'rs-vdisplay-canvas');
  let drawCalls = 0;
  canvas.width = 1280;
  canvas.height = 800;
  canvas.getContext = () => ({
    drawImage: () => {
      drawCalls += 1;
    },
  });
  canvas.getBoundingClientRect = () => ({
    left: 0,
    top: 0,
    right: 1280,
    bottom: 800,
    width: 1280,
    height: 800,
  });

  const ids = [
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
  ];
  const byId: Record<string, ReturnType<typeof makeMockEl>> = {
    'rs-vdisplay-pane': pane,
    'rs-vdisplay-canvas': canvas,
  };
  for (const id of ids) byId[id] = makeMockEl('div', id);
  const doc = makeMockDocument(byId);

  const createdSockets: FakeWs[] = [];
  class FakeWs {
    static readonly OPEN = 1;
    readyState = 1;
    binaryType = 'arraybuffer';
    onopen: (() => void) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;
    onclose: (() => void) | null = null;
    sent: unknown[] = [];
    closed = false;
    constructor(_url: string) {
      createdSockets.push(this);
    }
    send(data: unknown): void {
      this.sent.push(data);
    }
    close(): void {
      this.closed = true;
      this.readyState = 3;
    }
  }

  const summary = {
    id: 'vd-1',
    backend: 'mock-cdp',
    url: 'https://example.com',
    title: 'Example',
    width: 1280,
    height: 800,
    control_mode: 'agent_autonomous' as const,
    computer_use_enabled: true,
    viewer_count: 1,
    created_at_ms: 1,
    last_activity_ms: 2,
  };

  await withBrowserEnv(
    {
      document: doc,
      window: {
        isSecureContext: true,
        location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      },
      location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      WebSocket: FakeWs,
      createImageBitmap: () => Promise.resolve({ close: () => {} }),
    },
    async () => {
      bindVirtualDisplay();

      await withApiClient(
        {
          get: <T>() =>
            Promise.resolve({
              computer_use_enabled: true,
              browser_available: true,
              sessions: [summary],
            } as T),
        },
        async () => {
          await openVirtualBrowserDialog('vd-1');
          assertStrictEqual(createdSockets.length, 1);
          const ws = createdSockets[0]!;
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
          const frame0 = await serverCipher.sealFrame({
            kind: 'video_frame',
            format: 'png',
            width: 1280,
            height: 800,
            seq: 1,
            payload: new Uint8Array([0x89, 0x50, 0x4e, 0x47]),
          });
          const frame1 = await serverCipher.sealFrame({
            kind: 'reticle',
            reticle: { x: 100, y: 80, action: 'click', label: 'Go', expires_ms: 600 },
          });
          const frame2 = await serverCipher.sealFrame({
            kind: 'state',
            summary: { ...summary, control_mode: 'human_control' },
          });

          // Deliver server_hello + 3 back-to-back binary frames synchronously in the same tick.
          ws.onmessage?.({
            data: JSON.stringify({
              type: 'server_hello',
              v: 1,
              pub_key: serverKp.pubKeyB64,
              salt: serverKp.saltB64,
              fingerprint,
              session: summary,
            }),
          } as MessageEvent);
          ws.onmessage?.({ data: frame0.buffer } as MessageEvent);
          ws.onmessage?.({ data: frame1.buffer } as MessageEvent);
          ws.onmessage?.({ data: frame2.buffer } as MessageEvent);

          for (let i = 0; i < 15 && drawCalls === 0; i += 1) {
            await flushAsync();
          }
          await flushAsync();
          await flushAsync();

          assertStrictEqual(ws.closed, false, 'serialized recvChain must not desync or close WS');
          assertStrictEqual(drawCalls, 1, 'seq=0 video frame arriving during handshake must draw');
          assertStrictEqual(
            doc.getElementById('rs-vdisplay-mode-pill')?.textContent,
            'You are in control',
            'seq=2 state frame must apply in order',
          );
          assertStrictEqual(doc.getElementById('rs-vdisplay-reticle-label')?.textContent, 'Go');
          serverCipher.destroy();
        },
      );

      // VD-CONC-09: closing dialog while launchNewBrowser POST is in flight must not open a WS.
      let resolvePost: ((val: typeof summary) => void) | null = null;
      const beforeWsCount = createdSockets.length;
      await withApiClient(
        {
          post: <T>() =>
            new Promise<T | null>((resolve) => {
              resolvePost = (val) => resolve(val as T);
            }),
          get: <T>() =>
            Promise.resolve({
              computer_use_enabled: true,
              browser_available: true,
              sessions: [summary],
            } as T),
        },
        async () => {
          const newBtn = doc.getElementById('rs-vdisplay-new-btn');
          newBtn?.onclick?.();
          await flushAsync();
          closeVirtualBrowser();
          resolvePost?.(summary);
          await flushAsync();
          await flushAsync();
          assertStrictEqual(
            createdSockets.length,
            beforeWsCount,
            'closing dialog during launch POST must not open a background WebSocket',
          );
        },
      );
    },
  );
  resetVdisplayForTest();
});
