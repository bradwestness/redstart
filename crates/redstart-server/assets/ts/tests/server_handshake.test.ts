/// <reference lib="deno.ns" />
import { dispatchPrompt } from '@rs/composer';
import { isRecord } from '@rs/dom';
import { syncComposerActionButton } from '@rs/prefs';
import { enqueuePrompt, sendQueuedPromptNow } from '@rs/queue';
import { state } from '@rs/state';
import { prefs } from '@rs/tts';
import { connectAgent, ensureSessionConnectedForSend } from '@rs/ws';
import {
  applyServerHandshakeFromInit,
  hasServerCapability,
  isHardIncompatibleServer,
  parseServerHandshakeFromInit,
} from '@rs/ws_handshake';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

function makeStorageStub(): Storage {
  return {
    length: 0,
    clear: () => {},
    getItem: () => null,
    key: () => null,
    removeItem: () => {},
    setItem: () => {},
  };
}

Deno.test('server handshake: version drift banner, hard incompatibility, and BiDi/cap sanitization', async () => {
  const shellEl = makeMockEl('div');
  shellEl.dataset = {
    basePrefix: '',
    defaultCwd: '/tmp',
    serverVersion: '0.1.0',
    apiVersion: '1',
  };
  const banner = makeMockEl('div', 'rs-compat-banner');
  const msg = makeMockEl('span', 'rs-compat-msg');
  const dismiss = makeMockEl('button', 'rs-compat-dismiss-btn');
  const reloadBtn = makeMockEl('button', 'rs-compat-reload-btn');
  const continueBanner = makeMockEl('div', 'rs-continue-banner');
  const mockDoc = makeMockDocument(
    {
      'rs-compat-banner': banner,
      'rs-compat-msg': msg,
      'rs-compat-dismiss-btn': dismiss,
      'rs-compat-reload-btn': reloadBtn,
      'rs-continue-banner': continueBanner,
    },
    shellEl,
  );

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '', reload: () => {} },
        sessionStorage: makeStorageStub(),
        localStorage: makeStorageStub(),
      },
      () => {
        applyServerHandshakeFromInit({
          _meta: {
            redstart: {
              serverVersion: '0.1.0',
              apiVersion: 1,
              minClientApiVersion: 1,
              hostOs: 'linux',
              hostId: 'rs-host-42',
              hostName: 'workstation',
              tailnetDnsName: 'workstation.tail123.ts.net',
              capabilities: ['version_handshake', 'prompt_queue', 'multi_host'],
            },
          },
        });
        assert.strictEqual(banner.hidden, true);
        assert.strictEqual(hasServerCapability('version_handshake'), true);
        assert.strictEqual(hasServerCapability('multi_host'), true);
        assert.strictEqual(hasServerCapability('self_update'), false);
        assert.strictEqual(state.serverHandshake?.hostId, 'rs-host-42');
        assert.strictEqual(state.serverHandshake?.hostName, 'workstation');
        assert.strictEqual(
          state.serverHandshake?.tailnetDnsName,
          'workstation.tail123.ts.net',
        );

        applyServerHandshakeFromInit({
          _meta: {
            redstart: {
              serverVersion: '0.2.0',
              apiVersion: 1,
              minClientApiVersion: 1,
              capabilities: ['version_handshake'],
            },
          },
        });
        assert.strictEqual(banner.hidden, false);
        assert.strictEqual(dismiss.hidden, false);
        assert.ok(msg.textContent.includes('0.2.0'));
        dismiss.onclick?.();
        assert.strictEqual(banner.hidden, true);

        applyServerHandshakeFromInit({
          _meta: {
            redstart: {
              serverVersion: '0.3.0',
              apiVersion: 3,
              minClientApiVersion: 2,
              capabilities: ['version_handshake'],
            },
          },
        });
        assert.strictEqual(banner.hidden, false);
        assert.strictEqual(dismiss.hidden, true);
        assert.strictEqual(state.serverHandshake?.hardIncompatible, true);
        assert.strictEqual(isHardIncompatibleServer(), true);
        assert.ok(msg.textContent.includes('API v2'));

        const hugeCaps = Array.from({ length: 1000 }, (_, i) => {
          if (i === 0) return ' prompt_queue ';
          if (i === 1) return 'prompt_queue';
          if (i === 2) return '\u202Espoof';
          if (i === 3) return 'bad\ncap';
          return `cap_${i}`;
        });
        const parsedEvil = parseServerHandshakeFromInit({
          _meta: {
            redstart: {
              serverVersion: '\u202E2.0.0 — click Reload\nnow',
              apiVersion: 1e20,
              minClientApiVersion: 1e20,
              hostOs: 'Plan9',
              capabilities: hugeCaps,
            },
          },
        });
        assert.strictEqual(parsedEvil.serverVersion, null);
        assert.strictEqual(parsedEvil.apiVersion, 0);
        assert.strictEqual(parsedEvil.minClientApiVersion, 1);
        assert.strictEqual(parsedEvil.legacyUnversioned, true);
        assert.strictEqual(parsedEvil.hostOs, 'other');
        assert.ok(parsedEvil.capabilities.length <= 64);
        assert.strictEqual(parsedEvil.capabilities[0], 'prompt_queue');
        assert.strictEqual(parsedEvil.capabilities.includes('\u202Espoof'), false);
        assert.strictEqual(parsedEvil.capabilities.includes('bad\ncap'), false);
        assert.strictEqual(
          parsedEvil.capabilities.filter((c) => c === 'prompt_queue').length,
          1,
        );
        assert.strictEqual(
          parseServerHandshakeFromInit({ _meta: { redstart: { hostOs: 'FreeBSD' } } }).hostOs,
          'freebsd',
        );
      },
    );
  } finally {
    resetAllClientState();
  }
});

Deno.test('server handshake lockout: aborts session RPCs, blocks sends/queue, and preserves lockout across reconnect', async () => {
  const shellEl = makeMockEl('div');
  shellEl.dataset = {
    basePrefix: '',
    defaultCwd: '/repo',
    serverVersion: '0.1.0',
    apiVersion: '1',
  };
  const promptInput = makeMockEl('textarea', 'rs-prompt-input');
  const sendBtn = makeMockEl('button', 'rs-send-btn');
  const compatBanner = makeMockEl('div', 'rs-compat-banner');
  const compatMsg = makeMockEl('span', 'rs-compat-msg');
  const compatDismiss = makeMockEl('button', 'rs-compat-dismiss-btn');
  const compatReload = makeMockEl('button', 'rs-compat-reload-btn');
  const continueBanner = makeMockEl('div', 'rs-continue-banner');
  const continueMsg = makeMockEl('span', 'rs-continue-msg');
  const connStatus = makeMockEl('span', 'rs-conn-status');
  const sessionTitle = makeMockEl('span', 'rs-session-title');
  const queueTray = makeMockEl('div', 'rs-queue-tray');
  const mockDoc = makeMockDocument(
    {
      'rs-prompt-input': promptInput,
      'rs-send-btn': sendBtn,
      'rs-compat-banner': compatBanner,
      'rs-compat-msg': compatMsg,
      'rs-compat-dismiss-btn': compatDismiss,
      'rs-compat-reload-btn': compatReload,
      'rs-continue-banner': continueBanner,
      'rs-continue-msg': continueMsg,
      'rs-conn-status': connStatus,
      'rs-session-title': sessionTitle,
      'rs-queue-tray': queueTray,
    },
    shellEl,
  );

  let wsClosed = 0;
  let refreshCount = 0;
  let apiPosts = 0;
  const initPayloads: Array<Record<string, unknown>> = [];

  class FakeWebSocket {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSING = 2;
    static readonly CLOSED = 3;
    static last: FakeWebSocket | null = null;
    url: string;
    readyState = FakeWebSocket.OPEN;
    onopen: ((ev: Event) => unknown) | null = null;
    onclose: ((ev: CloseEvent) => unknown) | null = null;
    onerror: ((ev: Event) => unknown) | null = null;
    onmessage: ((ev: MessageEvent) => unknown) | null = null;

    constructor(url: string) {
      this.url = url;
      FakeWebSocket.last = this;
    }

    send(_data: string): void {}

    close(): void {
      if (this.readyState === FakeWebSocket.CLOSED) return;
      wsClosed += 1;
      this.readyState = FakeWebSocket.CLOSED;
      this.onclose?.(new CloseEvent('close'));
    }

    async openNow(): Promise<void> {
      await this.onopen?.(new Event('open'));
    }
  }

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: FakeWebSocket,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '', reload: () => {} },
        matchMedia: () => ({ matches: false }),
        sessionStorage: makeStorageStub(),
        localStorage: makeStorageStub(),
      },
      async () => {
        await withAppHooks(
          {
            syncComposerActionButton,
            renderTimeline: () => {},
            refreshInspector: () => {},
            renderPendingAttachments: () => {},
            renderSlashPopup: () => {},
            syncTabStatus: () => {},
          },
          async () => {
            await withApiClient(
              {
                get: <T = unknown>(path: string): Promise<T> => {
                  if (path.includes('/api/sessions') || path.includes('/api/active-turns')) {
                    refreshCount += 1;
                  }
                  const empty: unknown = null;
                  return Promise.resolve(empty as T);
                },
                post: <T = unknown>(path: string): Promise<T | null> => {
                  if (path.includes('/open')) refreshCount += 1;
                  apiPosts += 1;
                  const created: unknown = { id: 'q1' };
                  return Promise.resolve(created as T);
                },
                rpcCall: <T = unknown>(
                  method: string,
                  params?: Record<string, unknown>,
                ): Promise<T> => {
                  if (method === 'initialize') {
                    initPayloads.push(params ?? {});
                    const resp: unknown = {
                      agentInfo: { name: 'ACP', version: '2.0' },
                      _meta: {
                        redstart: {
                          serverVersion: '0.2.0',
                          apiVersion: 2,
                          minClientApiVersion: 2,
                          hostOs: 'linux',
                          capabilities: ['version_handshake'],
                        },
                      },
                    };
                    return Promise.resolve(resp as T);
                  }
                  if (method === 'session/new') refreshCount += 1;
                  return Promise.reject(new Error(`unexpected RPC ${method}`));
                },
              },
              async () => {
                prefs.busySendMode = 'queue';
                prefs.enterToSend = true;
                prefs.browserNotifications = false;
                prefs.voiceReplies = false;
                prefs.ttsRate = 1.0;

                const closedWs = new WebSocket('ws://initial');
                if (FakeWebSocket.last) FakeWebSocket.last.readyState = FakeWebSocket.CLOSED;
                state.ws = closedWs;
                state.sessionId = 'S1';
                state.activeAgentId = 'agy';

                const sendRecon = ensureSessionConnectedForSend();
                await FakeWebSocket.last?.openNow();
                const ok = await sendRecon;
                assert.strictEqual(ok, false);
                assert.strictEqual(initPayloads.length, 1);
                const firstInit = initPayloads[0];
                assert.ok(firstInit && isRecord(firstInit.clientInfo));
                assert.strictEqual(firstInit.clientInfo.version, '0.1.0');
                assert.ok(isRecord(firstInit._meta) && isRecord(firstInit._meta.redstart));
                assert.strictEqual(firstInit._meta.redstart.clientApiVersion, 1);
                assert.strictEqual(firstInit._meta.redstart.minServerApiVersion, 1);
                assert.strictEqual(refreshCount, 0);
                assert.strictEqual(wsClosed, 1);
                assert.strictEqual(compatBanner.hidden, false);
                assert.strictEqual(compatDismiss.hidden, true);
                assert.strictEqual(continueBanner.hidden, true);
                assert.strictEqual(sendBtn.disabled, true);

                promptInput.value = '';
                await dispatchPrompt({ text: 'keep my draft' });
                assert.strictEqual(promptInput.value, 'keep my draft');
                state.promptQueues.set('S1', [{ id: 'srv-1', text: 'queued item' }]);
                await enqueuePrompt('S1', { text: 'new queued' });
                await sendQueuedPromptNow('S1', 'srv-1');
                assert.strictEqual(apiPosts, 0);
                assert.strictEqual(state.promptQueues.get('S1')?.length, 1);

                refreshCount = 0;
                await connectAgent('agy');
                assert.strictEqual(isHardIncompatibleServer(), true);
                state.ws?.close();
                assert.strictEqual(continueBanner.hidden, true);
                assert.strictEqual(connStatus.textContent, 'Reload required');
                await connectAgent('agy');
                await FakeWebSocket.last?.openNow();
                assert.strictEqual(refreshCount, 0);
                assert.strictEqual(isHardIncompatibleServer(), true);
                assert.strictEqual(continueBanner.hidden, true);
              },
            );
          },
        );
      },
    );
  } finally {
    resetAllClientState();
  }
});
