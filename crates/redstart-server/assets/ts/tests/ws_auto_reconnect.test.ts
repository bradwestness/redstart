/// <reference lib="deno.ns" />
import { showLocalCommandNote } from '@rs/commands';
import { pruneAlreadySentDraft } from '@rs/interactive_state';
import { getTabAgent, persistClientState, setTabAgent, state } from '@rs/state';
import {
  ensureSessionConnectedForSend,
  handleWsClosed,
  reconnectInPlace,
  triggerReconnectNow,
} from '@rs/ws';
import {
  cancelWsAutoReconnect,
  getWsReconnectDebugState,
  resolveInitialBootTarget,
  WS_RECONNECT_BANNER_GRACE_MS,
  wsReconnectDelayMs,
} from '@rs/ws_reconnect';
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

function makeMemoryStorage(): Storage {
  const map = new Map<string, string>();
  return {
    get length() {
      return map.size;
    },
    clear: () => map.clear(),
    getItem: (k: string) => map.get(k) ?? null,
    key: (i: number) => Array.from(map.keys())[i] ?? null,
    removeItem: (k: string) => {
      map.delete(k);
    },
    setItem: (k: string, v: string) => {
      map.set(k, v);
    },
  };
}

class ControlledWs {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static instances: ControlledWs[] = [];
  readyState = ControlledWs.CONNECTING;
  onopen: (() => void | Promise<void>) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  url: string;

  constructor(url: string) {
    this.url = url;
    ControlledWs.instances.push(this);
  }

  send(_data: string): void {}

  close(): void {
    if (this.readyState === ControlledWs.CLOSED) return;
    this.readyState = ControlledWs.CLOSED;
    this.onclose?.();
  }

  async openNow(): Promise<void> {
    this.readyState = ControlledWs.OPEN;
    await this.onopen?.();
  }
}

Deno.test('ws_reconnect: exponential backoff schedule, per-tab agent priority, and slash command pill routing', () => {
  assert.strictEqual(wsReconnectDelayMs(0), 500);
  assert.strictEqual(wsReconnectDelayMs(1), 1_000);
  assert.strictEqual(wsReconnectDelayMs(2), 2_000);
  assert.strictEqual(wsReconnectDelayMs(3), 4_000);
  assert.strictEqual(wsReconnectDelayMs(4), 8_000);
  assert.strictEqual(wsReconnectDelayMs(99), 8_000);

  resetAllClientState();
  const storage = makeMemoryStorage();
  const pill = makeMockEl('div', 'rs-activity-pill');
  const continueBanner = makeMockEl('div', 'rs-continue-banner');
  continueBanner.hidden = true;
  const doc = makeMockDocument({
    'rs-activity-pill': pill,
    'rs-continue-banner': continueBanner,
  });

  try {
    withBrowserEnv({ document: doc, sessionStorage: storage }, () => {
      const agents = [{ id: 'agy' }, { id: 'omp' }, { id: 'claude' }];
      const saved = {
        active_agent_id: 'agy',
        active_session_id: 's-agy',
        active_cwd: '/repo',
        last_sessions_by_agent: { agy: 's-agy' },
      };

      // Without a per-tab agent, boot uses /api/state's active_agent_id.
      assert.strictEqual(
        resolveInitialBootTarget(agents, 'agy', saved, null, null).initialAgent,
        'agy',
      );

      // Once this tab pins 'omp', reloading stays on 'omp' even though /api/state says 'agy'.
      setTabAgent('omp');
      assert.strictEqual(getTabAgent(), 'omp');
      assert.strictEqual(
        resolveInitialBootTarget(agents, 'agy', saved, null, null).initialAgent,
        'omp',
      );

      // Explicit deep-link still beats per-tab storage.
      const deep = resolveInitialBootTarget(agents, 'agy', saved, 'claude', 's-deep');
      assert.strictEqual(deep.initialAgent, 'claude');
      assert.strictEqual(deep.initialTarget?.sessionId, 's-deep');

      // persistClientState updates rs_tab_agent alongside rs_tab_session.
      withAppHooks({ apiPost: () => Promise.resolve(null) }, () => {
        persistClientState({ active_agent_id: 'claude', active_session_id: 's-c1' });
      });
      assert.strictEqual(getTabAgent(), 'claude');

      // Slash command notes route to the transient activity pill, never mutating #rs-continue-banner.
      showLocalCommandNote('Pinned current session.');
      assert.strictEqual(pill.textContent, 'Pinned current session.');
      assert.strictEqual(pill.hidden, false);
      assert.strictEqual(continueBanner.hidden, true);
    });
  } finally {
    clearTimeout(pill._rsNoticeTimer as number | undefined);
    resetAllClientState();
  }
});

function makeReconnectHarness() {
  const connEl = makeMockEl('span', 'rs-conn-status');
  const titleEl = makeMockEl('span', 'rs-session-title');
  const bannerEl = makeMockEl('div', 'rs-continue-banner');
  const msgEl = makeMockEl('span', 'rs-continue-msg');
  const btnEl = makeMockEl('button', 'rs-continue-btn');
  const tlEl = makeMockEl('div', 'rs-timeline');
  bannerEl.hidden = true;
  const doc = makeMockDocument({
    'rs-conn-status': connEl,
    'rs-session-title': titleEl,
    'rs-continue-banner': bannerEl,
    'rs-continue-msg': msgEl,
    'rs-continue-btn': btnEl,
    'rs-timeline': tlEl,
  });
  Object.defineProperty(doc, 'visibilityState', { value: 'visible', configurable: true });
  const statePosts: string[] = [];
  const hooks = {
    renderTimeline: () => {},
    renderSessions: () => {},
    renderPlanBar: () => {},
    renderUsagePill: () => {},
    renderConfigOptions: () => {},
    updateAgentChipActivity: () => {},
    updateJumpLatestBtn: () => {},
    updateTopbarCwd: () => {},
    restoreDraft: () => {},
    saveCurrentDraft: () => {},
    saveSessionCache: () => {},
    syncComposerActionButton: () => {},
    syncTabStatus: () => {},
    fetchSessionQueue: () => {},
    refreshAttentionInbox: () => {},
    refreshInspector: () => {},
    apiPost: (path: string) => {
      if (path === '/api/state') statePosts.push(path);
      return Promise.resolve(null);
    },
  };
  const browserEnv = {
    document: doc,
    WebSocket: ControlledWs,
    sessionStorage: makeMemoryStorage(),
    location: {
      protocol: 'http:',
      host: '127.0.0.1:9123',
      search: '',
      href: 'http://127.0.0.1:9123/',
    },
  };
  return { connEl, bannerEl, msgEl, doc, statePosts, hooks, browserEnv };
}

Deno.test('ws_reconnect: auto-reconnect preserves open session across server restart with partial catalog and grace window', async () => {
  resetAllClientState();
  ControlledWs.instances = [];
  const { connEl, bannerEl, doc, statePosts, hooks, browserEnv } = makeReconnectHarness();
  const openedSessions: Array<{ sid: string; persist: boolean }> = [];

  try {
    await withBrowserEnv(browserEnv, async () => {
      await withAppHooks(hooks, async () => {
        await withApiClient(
          {
            rpcCall: <T>(method: string) => {
              if (method === 'initialize') {
                return Promise.resolve({ agentInfo: { name: 'ACP', version: '1.0' } } as T);
              }
              return Promise.resolve({} as T);
            },
            get: <T>(path: string) => {
              // Simulate cold post-restart catalog that does NOT yet list 's-open-before-restart'.
              if (path.startsWith('/api/sessions')) {
                return Promise.resolve({
                  sessions: [{ session_id: 's-other', title: 'Other Session', cwd: '/repo' }],
                } as T);
              }
              if (path.startsWith('/api/active-turns')) {
                return Promise.resolve({ turns: [] } as T);
              }
              return Promise.resolve({} as T);
            },
            post: <T>(path: string) => {
              const m = /\/api\/sessions\/([^/]+)\/open/.exec(path);
              if (m?.[1]) {
                openedSessions.push({ sid: decodeURIComponent(m[1]), persist: false });
              }
              return Promise.resolve({
                items: [{ kind: 'user', body: 'Still here' }],
                loaded_from_agent: true,
              } as T);
            },
          },
          async () => {
            const initialWs = new ControlledWs('ws://127.0.0.1:9123/acp/agy');
            initialWs.readyState = ControlledWs.OPEN;
            state.ws = initialWs as unknown as WebSocket;
            state.activeAgentId = 'agy';
            state.sessionId = 's-open-before-restart';
            state.cwd = '/repo';

            // 1. Server restart drops WS -> banner stays hidden during grace window, backoff timer armed.
            initialWs.readyState = ControlledWs.CLOSED;
            handleWsClosed(initialWs as unknown as WebSocket);
            assert.strictEqual(connEl.textContent, 'Reconnecting…');
            assert.strictEqual(bannerEl.hidden, true);
            const dbg = getWsReconnectDebugState();
            assert.strictEqual(dbg.hasReconnectTimer, true);
            assert.strictEqual(dbg.hasBannerGraceTimer, true);
            assert.strictEqual(dbg.attempt, 1);

            // 2. Manual/immediate reconnect (e.g. tab focus or Reconnect click) reconnects in place.
            triggerReconnectNow();
            assert.strictEqual(ControlledWs.instances.length, 2);
            const reconnectedWs = ControlledWs.instances[1]!;
            await reconnectedWs.openNow();
            await flushAsync();

            // Reopened the exact open session even though catalog only listed 's-other',
            // and did NOT overwrite global /api/state.
            assert.strictEqual(state.sessionId, 's-open-before-restart');
            assert.deepStrictEqual(
              openedSessions.map((o) => o.sid),
              ['s-open-before-restart'],
            );
            assert.strictEqual(statePosts.length, 0);
            assert.strictEqual(bannerEl.hidden, true);
            assert.strictEqual(getWsReconnectDebugState().hasReconnectTimer, false);
            assert.strictEqual(getWsReconnectDebugState().hasBannerGraceTimer, false);

            // 3. When hidden, WS close defers reconnect without flashing banner.
            Object.defineProperty(doc, 'visibilityState', {
              value: 'hidden',
              configurable: true,
            });
            reconnectedWs.readyState = ControlledWs.CLOSED;
            handleWsClosed(reconnectedWs as unknown as WebSocket);
            assert.strictEqual(bannerEl.hidden, true);
            assert.strictEqual(getWsReconnectDebugState().deferredWhileHidden, true);
            assert.strictEqual(getWsReconnectDebugState().hasReconnectTimer, false);

            // 4. During server self-update restart, handleWsClosed stays quiet and shows Restarting server…
            Object.defineProperty(doc, 'visibilityState', {
              value: 'visible',
              configurable: true,
            });
            state.serverUpdateBusy = true;
            const updWs = new ControlledWs('ws://127.0.0.1:9123/acp/agy');
            updWs.readyState = ControlledWs.CLOSED;
            state.ws = updWs as unknown as WebSocket;
            handleWsClosed(updWs as unknown as WebSocket);
            assert.strictEqual(connEl.textContent, 'Restarting server…');
            assert.strictEqual(bannerEl.hidden, true);
            assert.strictEqual(getWsReconnectDebugState().hasReconnectTimer, false);

            // 5. reconnectInPlace on an already-OPEN WS simply returns true and clears banner.
            state.serverUpdateBusy = false;
            updWs.readyState = ControlledWs.OPEN;
            bannerEl.hidden = false;
            assert.strictEqual(await reconnectInPlace({ persistOnOpen: false }), true);
            assert.strictEqual(bannerEl.hidden, true);
            assert.strictEqual(WS_RECONNECT_BANNER_GRACE_MS, 6_000);
            cancelWsAutoReconnect(true);
          },
        );
      });
    });
  } finally {
    resetAllClientState();
  }
});

Deno.test('ws_reconnect: send-reconnect coalesces mid-handshake and manual/send retries never suppress disconnect banner', async () => {
  resetAllClientState();
  ControlledWs.instances = [];
  const { bannerEl, msgEl, statePosts, hooks, browserEnv } = makeReconnectHarness();

  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const scheduled = new Map<number, { fn: () => void; ms: number }>();
  let nextTimerId = 1_000_000;
  const fakeSetTimeout = ((fn: () => void, ms = 0) => {
    if (ms < 100) return realSetTimeout(fn, ms);
    const id = nextTimerId++;
    scheduled.set(id, { fn, ms });
    return id;
  }) as unknown as typeof setTimeout;
  const fakeClearTimeout = ((id: number) => {
    if (!scheduled.delete(id)) realClearTimeout(id);
  }) as unknown as typeof clearTimeout;

  const fireTimersOfDelay = (ms: number): void => {
    for (const [id, entry] of Array.from(scheduled.entries())) {
      if (entry.ms === ms) {
        scheduled.delete(id);
        entry.fn();
      }
    }
  };

  let resolveInit!: (v: unknown) => void;
  let resolveSessions!: (v: unknown) => void;
  let openedCount = 0;

  try {
    globalThis.setTimeout = fakeSetTimeout;
    globalThis.clearTimeout = fakeClearTimeout;
    await withBrowserEnv(browserEnv, async () => {
      await withAppHooks(hooks, async () => {
        await withApiClient(
          {
            rpcCall: <T>(method: string) => {
              if (method === 'initialize') {
                return new Promise<T>((r) => {
                  resolveInit = (v) => r(v as T);
                });
              }
              return Promise.resolve({} as T);
            },
            get: <T>(path: string) => {
              if (path.startsWith('/api/sessions')) {
                return new Promise<T>((r) => {
                  resolveSessions = (v) => r(v as T);
                });
              }
              return Promise.resolve({ turns: [] } as T);
            },
            post: <T>(path: string) => {
              if (path.includes('/open')) openedCount += 1;
              return Promise.resolve({ items: [], loaded_from_agent: true } as T);
            },
          },
          async () => {
            // 1. Outage > 2.5s surfaces banner; manual Reconnect & send-reconnect failures keep it visible.
            const ws0 = new ControlledWs('ws://127.0.0.1:9123/acp/agy');
            ws0.readyState = ControlledWs.CLOSED;
            state.ws = ws0 as unknown as WebSocket;
            state.activeAgentId = 'agy';
            state.sessionId = 's1';
            state.cwd = '/repo';

            handleWsClosed(ws0 as unknown as WebSocket);
            assert.strictEqual(bannerEl.hidden, true);
            fireTimersOfDelay(WS_RECONNECT_BANNER_GRACE_MS);
            assert.strictEqual(getWsReconnectDebugState().bannerShown, true);
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(msgEl.textContent, 'Connection lost — reconnecting…');

            // Manual reconnect keeps banner visible ("Reconnecting…") and restores message on failure.
            triggerReconnectNow();
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(msgEl.textContent, 'Reconnecting…');
            const manualWs = ControlledWs.instances[ControlledWs.instances.length - 1]!;
            manualWs.close();
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(msgEl.textContent, 'Connection lost — reconnecting…');

            // Send-triggered reconnect also keeps banner visible if retry fails.
            const sendFailP = ensureSessionConnectedForSend();
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(msgEl.textContent, 'Reconnecting…');
            const sendFailWs = ControlledWs.instances[ControlledWs.instances.length - 1]!;
            sendFailWs.close();
            assert.strictEqual(await sendFailP, false);
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(msgEl.textContent, 'Connection lost — reconnecting…');

            // 2. While reconnectInPlace WS is OPEN mid-handshake / mid-refresh,
            // ensureSessionConnectedForSend() MUST wait for handshake + selectSession instead of fast-pathing.
            const bgReconnectP = reconnectInPlace({
              persistOnOpen: false,
              showFailureNotice: false,
            });
            const midWs = ControlledWs.instances[ControlledWs.instances.length - 1]!;
            const wsCountBeforeSend = ControlledWs.instances.length;
            midWs.readyState = ControlledWs.OPEN;
            const openFlowP = midWs.onopen?.();
            await flushAsync();

            let sendSettled = false;
            const sendMidHandshakeP = ensureSessionConnectedForSend().then((ok) => {
              sendSettled = true;
              return ok;
            });
            await flushAsync();
            assert.strictEqual(sendSettled, false, 'must wait for initialize handshake');
            assert.strictEqual(ControlledWs.instances.length, wsCountBeforeSend);

            // triggerReconnectNow() mid-handshake must NOT prematurely hide banner or reset bannerShown.
            triggerReconnectNow();
            assert.strictEqual(bannerEl.hidden, false);
            assert.strictEqual(getWsReconnectDebugState().bannerShown, true);
            assert.strictEqual(ControlledWs.instances.length, wsCountBeforeSend);

            // Complete initialize -> now paused on /api/sessions refresh; send must STILL wait.
            resolveInit({ agentInfo: { name: 'ACP', version: '1.0' } });
            await flushAsync();
            assert.strictEqual(sendSettled, false, 'must wait for refreshSessions + selectSession');
            assert.strictEqual(bannerEl.hidden, true);
            assert.strictEqual(getWsReconnectDebugState().bannerShown, false);

            // Complete /api/sessions -> selectSession opens s1, then both promises resolve true.
            resolveSessions({ sessions: [{ session_id: 's1', title: 'S1', cwd: '/repo' }] });
            await openFlowP;
            assert.strictEqual(await bgReconnectP, true);
            assert.strictEqual(await sendMidHandshakeP, true);
            assert.strictEqual(openedCount, 1);
            assert.strictEqual(statePosts.length, 1);
            cancelWsAutoReconnect(true);
          },
        );
      });
    });
  } finally {
    globalThis.setTimeout = realSetTimeout;
    globalThis.clearTimeout = realClearTimeout;
    resetAllClientState();
  }
});

Deno.test('composer: pruneAlreadySentDraft drops stale sent prompts while preserving unsent drafts', async () => {
  resetAllClientState();
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const doc = makeMockDocument({ 'rs-prompt-input': inputEl });
  try {
    await withBrowserEnv({ document: doc }, () => {
      state.sessionId = 's-sent';
      state.drafts.set('s-sent', { text: 'Already sent message', images: [], files: [] });
      inputEl.value = 'Already sent message';
      const items = [
        { type: 'user' as const, body: 'Already sent message' },
        { type: 'agent' as const, thought: '', body: 'Working on it' },
      ];
      assert.strictEqual(pruneAlreadySentDraft('s-sent', items), true);
      assert.strictEqual(inputEl.value, '');
      assert.strictEqual(state.drafts.has('s-sent'), false);

      // Genuine unsent draft is left intact.
      state.drafts.set('s-sent', { text: 'Next unsent thought', images: [], files: [] });
      inputEl.value = 'Next unsent thought';
      assert.strictEqual(pruneAlreadySentDraft('s-sent', items), false);
      assert.strictEqual(inputEl.value, 'Next unsent thought');
      assert.strictEqual(state.drafts.get('s-sent')?.text, 'Next unsent thought');
    });
  } finally {
    resetAllClientState();
  }
});
