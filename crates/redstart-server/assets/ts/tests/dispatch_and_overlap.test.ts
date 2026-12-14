/// <reference lib="deno.ns" />
import { dispatchPrompt } from '@rs/composer';
import { isRecord } from '@rs/dom';
import { refreshCurrentSessionSnapshotSilently } from '@rs/history';
import { clearSessionActiveTurn, setSessionActiveTurn, syncActiveTurns } from '@rs/plan';
import { getSessionStoreState } from '@rs/session_store';
import { applySessionCatalog } from '@rs/sessions';
import { mergeStreamingTextOverlap } from '@rs/snapshot_merge';
import { state } from '@rs/state';
import { prefs } from '@rs/tts';
import { ensureSessionConnectedForSend } from '@rs/ws';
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

function resolveAs<T>(val: unknown): Promise<T> {
  return Promise.resolve(val as T);
}

Deno.test('round-2 dispatch, overlapping reconnects, activeTurns races, and O(N) overlap merge', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = '/repo';
  const promptInputEl = makeMockEl('textarea', 'rs-prompt-input');
  const mockDoc = makeMockDocument(
    {
      'rs-prompt-input': promptInputEl,
      'rs-activity-pill': makeMockEl('div', 'rs-activity-pill'),
      'rs-conn-status': makeMockEl('span', 'rs-conn-status'),
      'rs-continue-banner': makeMockEl('div', 'rs-continue-banner'),
      'rs-continue-msg': makeMockEl('span', 'rs-continue-msg'),
    },
    shellEl,
  );

  const queuedPosts: Array<{ sessionId: string; text: string }> = [];
  const openPosts: string[] = [];
  const rpcs: Array<{ method: string; params: Record<string, unknown> | undefined }> = [];
  let wsConstructed = 0;
  let wsClosed = 0;
  let lastMockWs: MockWs | null = null;

  class MockWs {
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 1;
    onopen: (() => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;
    constructor(_url?: string) {
      wsConstructed += 1;
      lastMockWs = this;
    }
    close() {
      wsClosed += 1;
      this.readyState = 3;
    }
    send(_data?: string) {}
  }

  let getHandler: (url: string) => Promise<unknown> = () => Promise.resolve({ sessions: [] });
  let rpcHandler: (
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<unknown> = () => Promise.resolve({});

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: MockWs,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
        matchMedia: () => ({ matches: false }),
      },
      async () => {
        await withAppHooks(
          {
            renderTimeline: () => {},
            renderSessions: () => {},
            renderConfigOptions: () => {},
            renderPlanBar: () => {},
            updateJumpLatestBtn: () => {},
            restoreDraft: () => {},
            saveCurrentDraft: () => {},
            saveSessionCache: () => {},
            updateAgentChipActivity: () => {},
            renderPendingAttachments: () => {},
            refreshInspector: () => {},
            syncComposerActionButton: () => {},
            syncTabStatus: () => {},
            applyPrefsUI: () => {},
            renderSlashPopup: () => {},
            ttsStop: () => {},
            ttsFlush: () => {},
            updateTopbarCwd: () => {},
            ensureSessionConnectedForSend,
          },
          async () => {
            await withApiClient(
              {
                get: <T>(url: string) => getHandler(url).then((v) => v as T),
                post: <T>(url: string, body: unknown) => {
                  if (url === '/api/queue' && isRecord(body)) {
                    queuedPosts.push({
                      sessionId: typeof body.session_id === 'string' ? body.session_id : '',
                      text: typeof body.text === 'string' ? body.text : '',
                    });
                    return resolveAs<T | null>({ id: `srv-${queuedPosts.length}` });
                  }
                  if (url.includes('/open')) openPosts.push(url);
                  return resolveAs<T | null>(null);
                },
                rpcCall: <T>(method: string, params?: Record<string, unknown>) =>
                  rpcHandler(method, params).then((v) => v as T),
              },
              async () => {
                prefs.busySendMode = 'queue';
                prefs.enterToSend = true;
                prefs.browserNotifications = false;
                prefs.voiceReplies = false;
                prefs.ttsRate = 1.0;

                // 1. Overlapping openSessionPromise wait must not close an open WS.
                let resolveOpen1!: () => void;
                let resolveOpen2!: () => void;
                const open1 = new Promise<void>((r) => {
                  resolveOpen1 = r;
                });
                const open2 = new Promise<void>((r) => {
                  resolveOpen2 = r;
                });
                state.ws = new WebSocket('ws://test');
                state.sessionId = 'S1';
                state.isReplaying = true;
                state.openSessionPromise = open1;
                wsClosed = 0;
                const waitP = ensureSessionConnectedForSend();
                state.openSessionPromise = open2;
                resolveOpen1();
                await Promise.resolve();
                assert.strictEqual(wsClosed, 0);
                state.isReplaying = false;
                state.openSessionPromise = null;
                resolveOpen2();
                assert.strictEqual(await waitP, true);
                assert.strictEqual(wsClosed, 0);

                // 2. Concurrent dispatchPrompt during open wait queues second prompt under 'queue'.
                let resolveOpen3!: () => void;
                state.isReplaying = true;
                state.isGenerating = false;
                state.activeTurns.clear();
                state.openSessionPromise = new Promise<void>((r) => {
                  resolveOpen3 = r;
                });
                const rpcResolvers: Array<(v: { stopReason: string }) => void> = [];
                rpcHandler = (method, params) => {
                  rpcs.push({ method, params });
                  return new Promise((r) => {
                    rpcResolvers.push(r);
                  });
                };
                getHandler = (u) =>
                  u.startsWith('/api/queue')
                    ? Promise.resolve([])
                    : Promise.resolve({ sessions: [] });
                prefs.busySendMode = 'queue';
                const p1 = dispatchPrompt({ text: 'First' });
                const p2 = dispatchPrompt({ text: 'Second' });
                state.isReplaying = false;
                state.openSessionPromise = null;
                resolveOpen3();
                await p2;
                assert.strictEqual(rpcs.length, 1);
                assert.strictEqual(queuedPosts.length, 1);
                assert.strictEqual(queuedPosts[0]!.sessionId, 'S1');
                assert.strictEqual(queuedPosts[0]!.text, 'Second');

                // 3. Under 'interrupt' mode, second prompt sends with _meta.redstart.queueMode = 'steer'.
                prefs.busySendMode = 'interrupt';
                state.isReplaying = true;
                let resolveOpen4!: () => void;
                state.openSessionPromise = new Promise<void>((r) => {
                  resolveOpen4 = r;
                });
                const p3 = dispatchPrompt({ text: 'Steer me' });
                state.isReplaying = false;
                state.openSessionPromise = null;
                resolveOpen4();
                await flushAsync();
                assert.strictEqual(rpcs.length, 2);
                const p3Meta = isRecord(rpcs[1]!.params?._meta) ? rpcs[1]!.params!._meta : null;
                const p3Rs = p3Meta && isRecord(p3Meta.redstart) ? p3Meta.redstart : null;
                assert.strictEqual(p3Rs?.queueMode, 'steer');
                rpcResolvers.forEach((r) => r({ stopReason: 'end_turn' }));
                await p1;
                await p3;

                // 4. Reconnect aborts without calling selectSession if user switches session mid-refresh.
                state.ws = new WebSocket('ws://test');
                lastMockWs!.readyState = MockWs.CLOSED;
                state.sessionId = 'S1';
                state.activeAgentId = 'agy';
                let resolveRefresh2!: (v: unknown) => void;
                rpcHandler = () => Promise.resolve({ agentInfo: { name: 'ACP' } });
                getHandler = (u) =>
                  u.startsWith('/api/sessions')
                    ? new Promise((r) => {
                      resolveRefresh2 = r;
                    })
                    : Promise.resolve({ sessions: [] });
                openPosts.length = 0;
                wsConstructed = 0;
                const reconP = ensureSessionConnectedForSend();
                assert.strictEqual(wsConstructed, 1);
                lastMockWs!.onopen?.();
                await flushAsync();
                state.sessionId = 'S2';
                resolveRefresh2({ sessions: [{ session_id: 'S1' }, { session_id: 'S2' }] });
                assert.strictEqual(await reconP, false);
                assert.deepStrictEqual(openPosts, []);

                // 5. activeTurns idempotency, applySessionCatalog seq gating, and syncActiveTurns.
                state.ws = new WebSocket('ws://test');
                state.sessionId = 'S1';
                state.activeTurns.clear();
                state.localPromptSessions.clear();
                setSessionActiveTurn('S1', 'Responding…', 'agy');
                const seqAfterFirst = getSessionStoreState().activeTurnsRev;
                const timerAfterFirst = state.activeTurnsTimer;
                assert.ok(timerAfterFirst != null);
                let resolveTurns!: (v: unknown[]) => void;
                getHandler = (u) =>
                  u.includes('/api/active-turns')
                    ? new Promise((r) => {
                      resolveTurns = r;
                    })
                    : Promise.resolve({
                      sessions: [],
                      active_turns: [{ session_id: 'S1', label: 'Responding…', agent_id: 'agy' }],
                    });
                const syncP = syncActiveTurns();
                setSessionActiveTurn('S1', 'Responding…', 'agy');
                assert.strictEqual(getSessionStoreState().activeTurnsRev, seqAfterFirst + 1);
                assert.strictEqual(state.activeTurnsTimer, timerAfterFirst);
                applySessionCatalog(
                  {
                    sessions: [],
                    active_turns: [{ session_id: 'S2', label: 'BG…', agent_id: 'agy' }],
                  },
                  'agy',
                  getSessionStoreState().activeTurnsRev,
                );
                assert.strictEqual(getSessionStoreState().activeTurnsRev, seqAfterFirst + 1);
                resolveTurns([
                  { session_id: 'S1', label: 'Responding…', agent_id: 'agy' },
                  { session_id: 'S3', label: 'Fresh', agent_id: 'agy' },
                ]);
                await syncP;
                assert.ok(state.activeTurns.has('S3'));
                await flushAsync();

                // 6. Silent snapshot ignores stale active_turn after clear, and clears on remote null.
                let resolveStaleSnap!: (v: unknown) => void;
                getHandler = () =>
                  new Promise((r) => {
                    resolveStaleSnap = r;
                  });
                const silentP = refreshCurrentSessionSnapshotSilently();
                clearSessionActiveTurn('S1');
                resolveStaleSnap({
                  items: [],
                  active_turn: { label: 'Stale…', agent_id: 'agy' },
                });
                await silentP;
                assert.strictEqual(state.activeTurns.has('S1'), false);

                setSessionActiveTurn('S1', 'Remote…', 'agy');
                getHandler = () => Promise.resolve({ items: [], active_turn: null });
                await refreshCurrentSessionSnapshotSilently();
                assert.strictEqual(state.activeTurns.has('S1'), false);

                // 7. syncActiveTurns reschedules polling on transient network error.
                setSessionActiveTurn('S1', 'Working…', 'agy');
                if (state.activeTurnsTimer !== null) clearTimeout(state.activeTurnsTimer);
                state.activeTurnsTimer = null;
                getHandler = () => Promise.reject(new Error('network'));
                await syncActiveTurns();
                assert.ok(state.activeTurnsTimer != null);
                if (state.activeTurnsTimer !== null) clearTimeout(state.activeTurnsTimer);
                state.activeTurnsTimer = null;

                // 8. O(N) KMP mergeStreamingTextOverlap correctness and speed.
                assert.strictEqual(
                  mergeStreamingTextOverlap('The book', 'keeper', ['keeper']),
                  'The bookkeeper',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('First paragraph.\n', '\nSecond paragraph.', [
                    '\nSecond paragraph.',
                  ]),
                  'First paragraph.\n\nSecond paragraph.',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('First paragraph.\n', '\nSecond paragraph.', [
                    '\n',
                    'Second paragraph.',
                  ]),
                  'First paragraph.\n\nSecond paragraph.',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('``', '`rust\n', ['`rust\n']),
                  '```rust\n',
                );
                assert.strictEqual(mergeStreamingTextOverlap('100', '0', ['0']), '1000');
                assert.strictEqual(mergeStreamingTextOverlap('100', '00', ['00']), '10000');
                assert.strictEqual(mergeStreamingTextOverlap('abcd', 'bcde', ['bcde']), 'abcdbcde');
                assert.strictEqual(
                  mergeStreamingTextOverlap('abcd', 'bcde', ['bcd', 'e']),
                  'abcde',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('xxxxababa', 'abababy', ['aba', 'baby']),
                  'xxxxababababy',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('The book', 'keeper'),
                  'The bookkeeper',
                );
                assert.strictEqual(
                  mergeStreamingTextOverlap('Hello world! How ', '! How are you?'),
                  'Hello world! How are you?',
                );

                const bigBase = 'x'.repeat(30000);
                const bigDelta = 'y'.repeat(15000);
                const t0 = performance.now();
                assert.strictEqual(
                  mergeStreamingTextOverlap(bigBase, bigDelta, [bigDelta]).length,
                  45000,
                );
                assert.strictEqual(mergeStreamingTextOverlap(bigBase, bigDelta).length, 45000);
                assert.ok(
                  performance.now() - t0 < 200,
                  'mergeStreamingTextOverlap must run in O(N)',
                );
              },
            );
          },
        );
      },
    );
  } finally {
    if (state.activeTurnsTimer !== null) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    resetAllClientState();
  }
});
