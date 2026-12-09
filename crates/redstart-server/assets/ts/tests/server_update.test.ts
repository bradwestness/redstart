/// <reference lib="deno.ns" />
import { checkForServerUpdate, triggerServerSelfUpdate } from '@rs/server_update';
import { state } from '@rs/state';
import { initWebUi } from '@rs/ui';
import { boot } from '@rs/ws';
import { applyServerHandshakeFromInit, isHardIncompatibleServer } from '@rs/ws_handshake';
import { handleWsMessage } from '@rs/ws_messages';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

function jsonRes(body: unknown, status = 200): Promise<Response> {
  return Promise.resolve(
    new Response(JSON.stringify(body), {
      status,
      headers: { 'Content-Type': 'application/json' },
    }),
  );
}

function initMeta(
  serverVersion: string,
  capabilities: string[] = ['version_handshake', 'self_update'],
): Record<string, unknown> {
  return {
    _meta: { redstart: { serverVersion, apiVersion: 1, minClientApiVersion: 1, capabilities } },
  };
}

function installable(cur: string, next: string): Record<string, unknown> {
  return {
    eligible: true,
    current_version: cur,
    latest_version: next,
    update_available: true,
    asset_available: true,
  };
}

function makeStorageStub(defaultVal: string | null): Storage {
  return {
    length: 0,
    clear: () => {},
    getItem: () => defaultVal,
    key: () => null,
    removeItem: () => {},
    setItem: () => {},
  };
}

Deno.test('handshake hardening and server self-update UI state transitions and race guards', async () => {
  const realSetTimeout = globalThis.setTimeout;
  const drainAsync = (): Promise<void> => new Promise((resolve) => realSetTimeout(resolve, 0));

  const shellEl = makeMockEl('div');
  shellEl.dataset = {
    basePrefix: '',
    defaultCwd: '/repo',
    serverVersion: '0.1.0',
    apiVersion: '1',
  };
  const agentChips = makeMockEl('div', 'rs-agent-chips');
  const continueBanner = makeMockEl('div', 'rs-continue-banner');
  const continueMsg = makeMockEl('span', 'rs-continue-msg');
  const continueBtn = makeMockEl('button', 'rs-continue-btn');
  const compatBanner = makeMockEl('div', 'rs-compat-banner');
  const compatMsg = makeMockEl('span', 'rs-compat-msg');
  const compatDismiss = makeMockEl('button', 'rs-compat-dismiss-btn');
  const compatReload = makeMockEl('button', 'rs-compat-reload-btn');
  const connStatus = makeMockEl('span', 'rs-conn-status');
  const sessionTitle = makeMockEl('span', 'rs-session-title');
  const updateBox = makeMockEl('div', 'rs-server-update-box');
  const updateStatus = makeMockEl('span', 'rs-server-update-status');
  const updateCheckBtn = makeMockEl('button', 'rs-server-update-check-btn');
  const updateApplyBtn = makeMockEl('button', 'rs-server-update-apply-btn');
  const mockDoc = makeMockDocument(
    {
      'rs-agent-chips': agentChips,
      'rs-continue-banner': continueBanner,
      'rs-continue-msg': continueMsg,
      'rs-continue-btn': continueBtn,
      'rs-compat-banner': compatBanner,
      'rs-compat-msg': compatMsg,
      'rs-compat-dismiss-btn': compatDismiss,
      'rs-compat-reload-btn': compatReload,
      'rs-conn-status': connStatus,
      'rs-session-title': sessionTitle,
      'rs-server-update-box': updateBox,
      'rs-server-update-status': updateStatus,
      'rs-server-update-check-btn': updateCheckBtn,
      'rs-server-update-apply-btn': updateApplyBtn,
    },
    shellEl,
  );

  let reloadCount = 0;
  let bootCalls = 0;
  let persistCalls = 0;
  let wsOpens = 0;

  class FakeWebSocket {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSING = 2;
    static readonly CLOSED = 3;
    url: string;
    readyState = FakeWebSocket.CLOSED;
    onopen: ((ev: Event) => unknown) | null = null;
    onclose: ((ev: CloseEvent) => unknown) | null = null;
    onerror: ((ev: Event) => unknown) | null = null;
    onmessage: ((ev: MessageEvent) => unknown) | null = null;

    constructor(url: string) {
      this.url = url;
      wsOpens += 1;
    }

    send(_data: string): void {}

    close(): void {
      this.readyState = FakeWebSocket.CLOSED;
      this.onclose?.(new CloseEvent('close'));
    }
  }

  let fetchImpl: (url: string) => Promise<Response> = (url) =>
    Promise.reject(new Error(`unexpected fetch ${url}`));

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: FakeWebSocket,
        innerWidth: 1280,
        location: {
          protocol: 'http:',
          host: '127.0.0.1:9123',
          search: '?nopair=1',
          reload: () => {
            reloadCount += 1;
          },
        },
        matchMedia: () => ({ matches: false, addEventListener: () => {} }),
        addEventListener: () => {},
        sessionStorage: makeStorageStub(null),
        localStorage: makeStorageStub('1'),
        AbortSignal: undefined,
        fetch: (input: string | URL | Request): Promise<Response> => fetchImpl(String(input)),
      },
      async () => {
        await withAppHooks(
          {
            refreshInspector: () => {},
            renderTimeline: () => {},
            renderConfigOptions: () => {},
            renderSessions: () => {},
            renderPlanBar: () => {},
            updateJumpLatestBtn: () => {},
            updateAgentChipActivity: () => {},
            syncComposerActionButton: () => {},
            renderPromptQueue: () => {},
            syncTabStatus: () => {},
            evaluateNudgesSoon: () => {},
            scheduleBackgroundServerUpdateCheck: () => {},
          },
          async () => {
            await withApiClient(
              {
                get: <T = unknown>(url: string): Promise<T> => {
                  if (url === '/agents') {
                    bootCalls += 1;
                    const catalog: unknown = {
                      default: 'agy',
                      agents: [{ id: 'agy', label: 'Agy' }, { id: 'qwen', label: 'Qwen' }],
                    };
                    return Promise.resolve(catalog as T);
                  }
                  const empty: unknown = null;
                  return Promise.resolve(empty as T);
                },
                post: <T = unknown>(url: string): Promise<T | null> => {
                  if (url === '/api/state') persistCalls += 1;
                  return Promise.resolve(null);
                },
              },
              async () => {
                let resolved = 0;
                state.pendingRpc.set(42, {
                  resolve: () => {
                    resolved += 1;
                  },
                  reject: () => {},
                  sessionId: null,
                });
                for (const bad of [null, '', false, 0]) {
                  handleWsMessage(
                    JSON.stringify({
                      jsonrpc: '2.0',
                      id: 42,
                      method: bad,
                      result: { protocolVersion: 1 },
                    }),
                  );
                }
                assert.strictEqual(resolved, 0);
                assert.strictEqual(state.pendingRpc.has(42), true);
                handleWsMessage(
                  JSON.stringify({ jsonrpc: '2.0', id: 42, result: { protocolVersion: 1 } }),
                );
                assert.strictEqual(resolved, 1);

                await boot();
                applyServerHandshakeFromInit({
                  _meta: {
                    redstart: { serverVersion: '0.3.0', apiVersion: 2, minClientApiVersion: 2 },
                  },
                });
                assert.strictEqual(isHardIncompatibleServer(), true);
                const opensBeforeChip = wsOpens;
                const chips = agentChips.children;
                assert.strictEqual(chips.length, 2);
                chips[1]?.onclick?.();
                assert.strictEqual(persistCalls, 0);
                assert.strictEqual(wsOpens, opensBeforeChip);

                initWebUi();
                await flushAsync();
                bootCalls = 0;
                continueBanner.hidden = true;
                state.ws = new WebSocket('ws://closed');
                mockDoc.dispatchEvent({ type: 'visibilitychange' });
                await flushAsync();
                assert.strictEqual(continueBanner.hidden, true);
                continueBtn.onclick?.();
                assert.strictEqual(reloadCount, 1);
                assert.strictEqual(bootCalls, 0);

                applyServerHandshakeFromInit(initMeta('0.2.0', ['version_handshake']));
                assert.strictEqual(updateBox.hidden, true);
                assert.strictEqual(updateApplyBtn.hidden, true);
                applyServerHandshakeFromInit(initMeta('0.2.0'));
                assert.strictEqual(updateBox.hidden, false);
                assert.strictEqual(updateApplyBtn.hidden, true);

                const scheduled: Array<{ fn: () => void; ms: number }> = [];
                await withBrowserEnv(
                  {
                    setTimeout: (fn: () => void, ms = 0): number => {
                      scheduled.push({ fn, ms });
                      return scheduled.length;
                    },
                  },
                  async () => {
                    fetchImpl = (url) =>
                      url === '/api/server/update/check'
                        ? jsonRes({
                          eligible: true,
                          current_version: '0.2.0',
                          latest_version: '0.3.0',
                          update_available: true,
                          asset_available: false,
                        })
                        : Promise.reject(new Error(`unexpected fetch ${url}`));
                    await checkForServerUpdate();
                    assert.ok(updateStatus.textContent.includes('no prebuilt binary'));
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    fetchImpl = () =>
                      jsonRes({
                        eligible: true,
                        current_version: '0.2.0',
                        latest_version: '0.2.0',
                        update_available: false,
                        asset_available: true,
                      });
                    await checkForServerUpdate();
                    assert.ok(updateStatus.textContent.includes('Server is up to date'));
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    fetchImpl = () =>
                      jsonRes({
                        eligible: false,
                        current_version: '0.2.0',
                        latest_version: '0.3.0',
                        update_available: true,
                        asset_available: true,
                        reason: 'Managed by Homebrew.',
                      });
                    await checkForServerUpdate();
                    assert.ok(updateStatus.textContent.includes('Managed by Homebrew'));
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    fetchImpl = () => jsonRes(installable('0.2.0', '0.3.0'));
                    await checkForServerUpdate();
                    assert.ok(updateStatus.textContent.includes('Update available: v0.3.0'));
                    assert.strictEqual(updateApplyBtn.hidden, false);

                    fetchImpl = () =>
                      jsonRes({
                        eligible: true,
                        current_version: '0.2.0',
                        latest_version: '0.2.0',
                        update_available: false,
                        asset_available: true,
                      });
                    await checkForServerUpdate();
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    let resolveStaleCheck!: (v: Response) => void;
                    fetchImpl = () =>
                      new Promise<Response>((r) => {
                        resolveStaleCheck = r;
                      });
                    const staleCheckP = checkForServerUpdate();
                    assert.strictEqual(state.serverUpdateBusy, true);
                    applyServerHandshakeFromInit(initMeta('0.3.0'));
                    resolveStaleCheck(await jsonRes(installable('0.2.0', '0.3.0')));
                    await staleCheckP;
                    assert.strictEqual(state.serverUpdateBusy, false);
                    assert.strictEqual(state.serverUpdateAvailable, false);
                    assert.strictEqual(updateApplyBtn.hidden, true);
                    assert.strictEqual(
                      updateStatus.textContent,
                      'In-place updates are enabled on this host.',
                    );

                    let resolveDisabledCheck!: (v: Response) => void;
                    fetchImpl = () =>
                      new Promise<Response>((r) => {
                        resolveDisabledCheck = r;
                      });
                    const disabledCheckP = checkForServerUpdate();
                    applyServerHandshakeFromInit(initMeta('0.3.0', ['version_handshake']));
                    assert.strictEqual(updateBox.hidden, true);
                    resolveDisabledCheck(await jsonRes(installable('0.3.0', '0.4.0')));
                    await disabledCheckP;
                    assert.strictEqual(state.serverUpdateAvailable, false);
                    assert.strictEqual(updateApplyBtn.hidden, true);
                    applyServerHandshakeFromInit(initMeta('0.3.0'));
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    fetchImpl = () => jsonRes(installable('0.3.0', '0.4.0'));
                    await checkForServerUpdate();
                    assert.strictEqual(updateApplyBtn.hidden, false);
                    let resolveFailedPost!: (v: Response) => void;
                    fetchImpl = () =>
                      new Promise<Response>((r) => {
                        resolveFailedPost = r;
                      });
                    const failedPostP = triggerServerSelfUpdate();
                    assert.strictEqual(state.serverUpdateBusy, true);
                    applyServerHandshakeFromInit(initMeta('0.4.0'));
                    assert.strictEqual(state.serverUpdateAvailable, false);
                    assert.strictEqual(updateApplyBtn.hidden, true);
                    resolveFailedPost(await jsonRes({ error: 'Bad Gateway' }, 502));
                    await failedPostP;
                    assert.strictEqual(state.serverUpdateBusy, false);
                    assert.strictEqual(state.serverUpdateAvailable, false);
                    assert.strictEqual(updateApplyBtn.hidden, true);
                    assert.strictEqual(
                      updateStatus.textContent,
                      'In-place updates are enabled on this host.',
                    );

                    fetchImpl = () => jsonRes(installable('0.4.0', '0.5.0'));
                    await checkForServerUpdate();
                    fetchImpl = () => jsonRes({ error: 'Transient error' }, 500);
                    await triggerServerSelfUpdate();
                    assert.strictEqual(state.serverUpdateAvailable, true);
                    assert.strictEqual(updateApplyBtn.hidden, false);
                    assert.strictEqual(updateStatus.textContent, 'Transient error');

                    let rejectNetPost!: (err: Error) => void;
                    fetchImpl = () =>
                      new Promise<Response>((_, rej) => {
                        rejectNetPost = rej;
                      });
                    const netPostP = triggerServerSelfUpdate();
                    applyServerHandshakeFromInit(initMeta('0.5.0'));
                    rejectNetPost(new Error('Failed to fetch'));
                    await netPostP;
                    assert.strictEqual(state.serverUpdateAvailable, false);
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    applyServerHandshakeFromInit(initMeta('0.2.0'));
                    fetchImpl = () => jsonRes(installable('0.2.0', '0.3.0'));
                    await checkForServerUpdate();
                    fetchImpl = (url) =>
                      url === '/api/server/update'
                        ? jsonRes({
                          updated: false,
                          restarting: false,
                          message: 'Server is already up to date.',
                        })
                        : Promise.reject(new Error(`unexpected fetch ${url}`));
                    await triggerServerSelfUpdate();
                    assert.strictEqual(updateApplyBtn.hidden, true);

                    let healthAttempt = 0;
                    fetchImpl = (url) => {
                      if (url === '/api/server/update') {
                        return jsonRes(
                          {
                            updated: true,
                            restarting: true,
                            from_version: '0.1.0',
                            to_version: '0.2.0',
                          },
                          202,
                        );
                      }
                      if (url === '/healthz') {
                        healthAttempt += 1;
                        if (healthAttempt === 1) return jsonRes({}, 502);
                        if (healthAttempt === 2) return Promise.reject(new Error('ECONNREFUSED'));
                        return jsonRes({ status: 'ok', server_version: '0.2.0' });
                      }
                      return Promise.reject(new Error(`unexpected fetch ${url}`));
                    };
                    const reloadsBefore = reloadCount;
                    await triggerServerSelfUpdate();
                    assert.strictEqual(state.serverUpdateBusy, true);
                    assert.strictEqual(reloadCount, reloadsBefore);
                    assert.strictEqual(scheduled.length, 1);
                    scheduled.shift()?.fn();
                    await drainAsync();
                    assert.strictEqual(reloadCount, reloadsBefore);
                    scheduled.shift()?.fn();
                    await drainAsync();
                    assert.strictEqual(reloadCount, reloadsBefore);
                    scheduled.shift()?.fn();
                    await drainAsync();
                    assert.strictEqual(reloadCount, reloadsBefore + 1);
                  },
                );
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
