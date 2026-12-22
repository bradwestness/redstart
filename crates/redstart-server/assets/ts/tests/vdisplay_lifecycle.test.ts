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
  openVirtualBrowserDialog,
  resetVdisplayForTest,
} from '@rs/vdisplay';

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

function buildDialogDom() {
  const pane = makeMockEl('section', 'rs-vdisplay-pane');
  pane.hidden = true;
  const canvas = makeMockEl('canvas', 'rs-vdisplay-canvas');
  let drawCalls = 0;
  canvas.width = 640;
  canvas.height = 400;
  canvas.getContext = () => ({
    drawImage: () => {
      drawCalls += 1;
    },
  });
  canvas.getBoundingClientRect = () => ({
    left: 0,
    top: 0,
    right: 640,
    bottom: 400,
    width: 640,
    height: 400,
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
  return {
    pane,
    canvas,
    doc: makeMockDocument(byId),
    getDrawCalls: () => drawCalls,
  };
}

const SAMPLE_SUMMARY: VirtualDisplaySessionSummary = {
  id: 'vd-1',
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

Deno.test('VD-RES-002: coalesces video frames without blocking control frames and cancels stale decodes', async () => {
  resetAllClientState();
  resetVdisplayForTest();

  const { canvas, doc, getDrawCalls } = buildDialogDom();
  const sockets: FakeSocket[] = [];
  class FakeWs implements FakeSocket {
    static readonly OPEN = 1;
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

  let decodeCalls = 0;
  let closedBitmaps = 0;
  const pendingResolvers: Array<(bmp: { close: () => void }) => void> = [];

  await withBrowserEnv(
    {
      document: doc,
      window: {
        isSecureContext: true,
        location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      },
      location: { protocol: 'https:', host: 'box.ts.net', hostname: 'box.ts.net' },
      WebSocket: FakeWs,
      createImageBitmap: () => {
        decodeCalls += 1;
        return new Promise<{ close: () => void }>((resolve) => {
          pendingResolvers.push(resolve);
        });
      },
    },
    async () => {
      bindVirtualDisplay();
      await withApiClient(
        {
          get: <T>() =>
            Promise.resolve({
              computer_use_enabled: true,
              browser_available: true,
              sessions: [SAMPLE_SUMMARY],
            } as T),
        },
        async () => {
          await openVirtualBrowserDialog('vd-1');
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

          const f1 = await serverCipher.sealFrame({
            kind: 'video_frame',
            format: 'jpeg',
            width: 1280,
            height: 800,
            seq: 1,
            payload: new Uint8Array([1, 2, 3]),
          });
          const f2 = await serverCipher.sealFrame({
            kind: 'video_frame',
            format: 'jpeg',
            width: 1280,
            height: 800,
            seq: 2,
            payload: new Uint8Array([4, 5, 6]),
          });
          const f3 = await serverCipher.sealFrame({
            kind: 'video_frame',
            format: 'jpeg',
            width: 1280,
            height: 800,
            seq: 3,
            payload: new Uint8Array([7, 8, 9]),
          });
          const statePaused = await serverCipher.sealFrame({
            kind: 'state',
            summary: { ...SAMPLE_SUMMARY, control_mode: 'paused' },
          });
          const reticle = await serverCipher.sealFrame({
            kind: 'reticle',
            reticle: { x: 40, y: 40, action: 'click', label: 'Fast', expires_ms: 800 },
          });

          ws.onmessage?.({ data: f1.buffer } as MessageEvent);
          ws.onmessage?.({ data: f2.buffer } as MessageEvent);
          ws.onmessage?.({ data: f3.buffer } as MessageEvent);
          ws.onmessage?.({ data: statePaused.buffer } as MessageEvent);
          ws.onmessage?.({ data: reticle.buffer } as MessageEvent);

          for (let i = 0; i < 15; i += 1) await flushAsync();

          // State and reticle must NOT be head-of-line blocked by in-flight createImageBitmap(seq=1).
          assertStrictEqual(decodeCalls, 1, 'only one createImageBitmap should run at a time');
          assertStrictEqual(doc.getElementById('rs-vdisplay-mode-pill')?.textContent, 'Paused');
          assertStrictEqual(doc.getElementById('rs-vdisplay-reticle-label')?.textContent, 'Fast');
          assertStrictEqual(canvas.width, 640, 'canvas must not resize before decode resolves');

          // Finish seq=1 -> coalescer should skip seq=2 and decode only seq=3 next.
          pendingResolvers.shift()?.({
            close: () => {
              closedBitmaps += 1;
            },
          });
          for (let i = 0; i < 10; i += 1) await flushAsync();
          assertStrictEqual(getDrawCalls(), 1);
          assertStrictEqual(canvas.width, 1280);
          assertStrictEqual(decodeCalls, 2, 'seq=2 must be dropped in favor of latest seq=3');

          // Close pane while seq=3 decode is still in flight -> must NOT draw or hide empty state.
          closeVirtualBrowser();
          const empty = doc.getElementById('rs-vdisplay-empty')!;
          empty.hidden = false;
          canvas.width = 320;
          pendingResolvers.shift()?.({
            close: () => {
              closedBitmaps += 1;
            },
          });
          for (let i = 0; i < 10; i += 1) await flushAsync();

          assertStrictEqual(
            getDrawCalls(),
            1,
            'stale decode after close must not draw onto canvas',
          );
          assertStrictEqual(canvas.width, 320, 'stale decode must not resize canvas');
          assertStrictEqual(empty.hidden, false, 'stale decode must not hide empty overlay');
          assertStrictEqual(closedBitmaps, 2, 'canceled ImageBitmap must still be closed');
          serverCipher.destroy();
        },
      );
    },
  );
  resetVdisplayForTest();
});

Deno.test('VD-PAR-03: unexpected ws.onclose resets activeSummary, fingerprint, controls, and empty overlay', async () => {
  resetAllClientState();
  resetVdisplayForTest();

  const { doc } = buildDialogDom();
  const sockets: FakeSocket[] = [];
  class FakeWs implements FakeSocket {
    static readonly OPEN = 1;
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
              sessions: [SAMPLE_SUMMARY],
            } as T),
        },
        async () => {
          await openVirtualBrowserDialog('vd-1');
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
          for (let i = 0; i < 10; i += 1) await flushAsync();

          assertStrictEqual(
            doc.getElementById('rs-vdisplay-mode-pill')?.textContent,
            'You are in control',
          );
          assertStrictEqual(
            doc.getElementById('rs-vdisplay-fp')?.textContent,
            `E2EE ${fingerprint}`,
          );

          // Simulate abrupt socket drop without an encrypted Closed frame.
          ws.readyState = 3;
          ws.onclose?.();

          assertStrictEqual(
            doc.getElementById('rs-vdisplay-mode-pill')?.textContent,
            'Disconnected',
          );
          assertStrictEqual(doc.getElementById('rs-vdisplay-fp')?.textContent, 'E2EE');
          assertStrictEqual(doc.getElementById('rs-vdisplay-empty')?.hidden, false);
          assertStrictEqual(
            doc.getElementById('rs-vdisplay-empty-title')?.textContent,
            'Disconnected',
          );
          assertStrictEqual(
            (doc.getElementById('rs-vdisplay-pause-btn') as unknown as { disabled?: boolean })
              ?.disabled,
            true,
          );
          serverCipher.destroy();
        },
      );
    },
  );
  resetVdisplayForTest();
});
