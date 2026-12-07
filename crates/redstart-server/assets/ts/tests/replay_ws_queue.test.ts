/// <reference lib="deno.ns" />
import { applyPushQueueUpdate } from '@rs/elicitation';
import {
  finishTurnForSession,
  scheduleActiveTurnsPoll,
  setSessionActiveTurn,
  syncActiveTurns,
} from '@rs/plan';
import { editQueuedPrompt, enqueuePrompt, mergeServerQueueWithLocalPending } from '@rs/queue';
import {
  appendLiveDeltaItems,
  extractAnchoredEphemerals,
  reinsertAnchoredDividers,
  shouldApplySilentSnapshotItems,
} from '@rs/snapshot_merge';
import { state } from '@rs/state';
import { computeTabStatus, syncTabStatus, tabStatusState } from '@rs/tab_status';
import type { TimelineItem } from '@rs/types';
import { handleWsMessage } from '@rs/ws_messages';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('replay, dividers, WS RPC/broadcast races, active-turns poll, and prompt queue', async () => {
  const shellEl = makeMockEl('div');
  shellEl.dataset = { basePrefix: '', defaultCwd: '/repo' };
  const promptInputEl = makeMockEl('textarea', 'rs-prompt-input');
  const queueTrayEl = makeMockEl('div', 'rs-queue-tray');
  const mockDoc = makeMockDocument(
    {
      'rs-prompt-input': promptInputEl,
      'rs-queue-tray': queueTrayEl,
    },
    shellEl,
  );

  class FakeWebSocket {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSING = 2;
    static readonly CLOSED = 3;
    static last: FakeWebSocket | null = null;
    url: string;
    readyState = FakeWebSocket.OPEN;

    constructor(url: string) {
      this.url = url;
      FakeWebSocket.last = this;
    }

    send(_data: string): void {}

    close(): void {
      this.readyState = FakeWebSocket.CLOSED;
    }
  }

  let getImpl: (path: string) => Promise<unknown> = () => Promise.resolve(null);
  let postImpl: (path: string) => Promise<unknown> = () => Promise.resolve(null);
  let fetchImpl: (url: string, init?: RequestInit) => Promise<Response> = (url) =>
    Promise.reject(new Error(`unexpected fetch ${url}`));
  let ttsFlushCalls = 0;

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: FakeWebSocket,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '?token=tok123' },
        fetch: (input: string | URL | Request, init?: RequestInit): Promise<Response> =>
          fetchImpl(String(input), init),
      },
      async () => {
        await withAppHooks(
          {
            renderSessions: () => {},
            setLiveActivity: () => {},
            updateAgentChipActivity: () => {},
            syncTabStatus: () => {},
            refreshInspector: () => {},
            renderPromptQueue: () => {},
            renderPendingAttachments: () => {},
            syncComposerActionButton: () => {},
            mergeServerQueueWithLocalPending,
            ttsFlush: () => {
              ttsFlushCalls += 1;
            },
          },
          async () => {
            await withApiClient(
              {
                get: <T = unknown>(path: string): Promise<T> =>
                  getImpl(path).then((val) => val as T),
                post: <T = unknown>(path: string): Promise<T | null> =>
                  postImpl(path).then((val) => val as T | null),
              },
              async () => {
                const mergedText = appendLiveDeltaItems(
                  [{ type: 'agent', thought: '', body: 'Hello world! How ' }],
                  [{
                    type: 'agent',
                    thought: '',
                    body: '! How are you?',
                    _chunks: ['! How ', 'are you?'],
                  }],
                );
                assert.strictEqual(mergedText.length, 1);
                assert.ok(mergedText[0]?.type === 'agent');
                assert.strictEqual(mergedText[0].body, 'Hello world! How are you?');

                const mergedPreTool = appendLiveDeltaItems(
                  [
                    { type: 'agent', thought: '', body: 'Hello world! How ' },
                    {
                      type: 'tool',
                      toolCallId: 't1',
                      title: 'Read',
                      kind: '',
                      status: 'completed',
                      detail: '',
                    },
                  ],
                  [
                    { type: 'agent', thought: '', body: '! How ', _chunks: ['! How '] },
                    {
                      type: 'tool',
                      toolCallId: 't1',
                      title: 'Read',
                      kind: '',
                      status: 'completed',
                      detail: '',
                    },
                    { type: 'agent', thought: '', body: 'Done.' },
                  ],
                );
                assert.strictEqual(mergedPreTool.length, 3);
                assert.ok(mergedPreTool[0]?.type === 'agent');
                assert.strictEqual(mergedPreTool[0].body, 'Hello world! How ');
                assert.ok(mergedPreTool[2]?.type === 'agent');
                assert.strictEqual(mergedPreTool[2].body, 'Done.');

                const curItems: TimelineItem[] = [
                  { type: 'user', body: 'Q1' },
                  { type: 'agent', thought: '', body: 'A1' },
                  { type: 'divider', label: 'Context compacted' },
                  { type: 'user', body: 'Q2' },
                  { type: 'agent', thought: '', body: 'Long live streamed answer' },
                ];
                const eph = extractAnchoredEphemerals(curItems);
                const staleSnap: TimelineItem[] = [
                  { type: 'user', body: 'Q1' },
                  { type: 'agent', thought: '', body: 'A1' },
                  { type: 'user', body: 'Q2' },
                  { type: 'agent', thought: '', body: 'Long' },
                ];
                const reinserted = reinsertAnchoredDividers(staleSnap, eph.dividers);
                assert.strictEqual(
                  reinserted[2]?.type,
                  'divider',
                  'divider must remain anchored at index 2',
                );
                assert.strictEqual(
                  shouldApplySilentSnapshotItems(curItems, reinserted),
                  false,
                  'truncated snapshot must be rejected',
                );

                state.usage = null;
                state.sessionId = 'sess-B';
                state.pendingRpc.set(77, {
                  resolve: () => {},
                  reject: () => {},
                  sessionId: 'sess-A',
                });
                handleWsMessage(
                  JSON.stringify({ jsonrpc: '2.0', id: 77, result: { usage: { used: 999 } } }),
                );
                assert.strictEqual(state.usage, null);

                state.activeTurns.clear();
                state.activeTurns.set('sess-A', {
                  session_id: 'sess-A',
                  label: 'Working…',
                  agent_id: 'agy',
                });
                handleWsMessage(
                  JSON.stringify({
                    jsonrpc: '2.0',
                    id: 88,
                    result: { stopReason: 'end_turn', usage: { used: 500 } },
                  }),
                );
                assert.strictEqual(state.usage, null);
                assert.strictEqual(state.activeTurns.has('sess-A'), true);
                assert.strictEqual(ttsFlushCalls, 0);

                let resolveSlowPoll!: (v: unknown[]) => void;
                state.ws = new WebSocket('ws://test');
                getImpl = () =>
                  new Promise((r) => {
                    resolveSlowPoll = r;
                  });
                const pSlow = syncActiveTurns();
                setSessionActiveTurn('sess-B', 'Running…', 'agy');
                resolveSlowPoll([]);
                await pSlow;
                assert.ok(state.activeTurns.has('sess-B'));
                if (FakeWebSocket.last) FakeWebSocket.last.readyState = FakeWebSocket.CLOSED;
                scheduleActiveTurnsPoll();
                assert.strictEqual(state.activeTurnsTimer, null);

                const events: Array<{ type: string; url: string }> = [];
                let resolvePost!: (v: { id: string }) => void;
                state.sessionId = 'sess-B';
                postImpl = () =>
                  new Promise((r) => {
                    resolvePost = r;
                  });
                fetchImpl = (url, opts) => {
                  const method = opts?.method ?? 'GET';
                  events.push({ type: method, url });
                  assert.ok(!url.includes('token='), `DELETE URL must not contain ?token=: ${url}`);
                  return Promise.resolve(new Response(null, { status: 200 }));
                };
                getImpl = (p) => {
                  events.push({ type: 'GET', url: p });
                  return Promise.resolve([]);
                };
                const enqP = enqueuePrompt('sess-B', { text: 'Fix tests' });
                const pendingId = state.promptQueues.get('sess-B')?.[0]?.id;
                assert.ok(pendingId);
                await editQueuedPrompt('sess-B', pendingId);
                resolvePost({ id: 'srv-42' });
                await enqP;
                assert.deepStrictEqual(events.map((e) => e.type), ['DELETE', 'GET']);

                state.promptQueues.set('sess-B', [
                  { id: 'pending-99', text: 'Second', _cancelled: false, _persisted: false },
                ]);
                applyPushQueueUpdate('sess-B', [{ id: 'srv-1', text: 'First' }]);
                assert.strictEqual(state.promptQueues.get('sess-B')?.length, 2);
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

Deno.test('finishTurnForSession and syncActiveTurns invoke notifyTurnReady without globalThis', async () => {
  const mockDoc = makeMockDocument({});
  const notifications: Array<{ title: string; body?: string; tag?: string }> = [];
  class FakeNotification {
    static permission: NotificationPermission = 'granted';
    onclick: (() => void) | null = null;
    constructor(title: string, opts?: NotificationOptions) {
      notifications.push({ title, body: opts?.body, tag: opts?.tag });
    }
    close(): void {}
  }
  class OpenWebSocket {
    static readonly OPEN = 1;
    static readonly CLOSED = 3;
    readyState = 1;
    send(): void {}
    close(): void {
      this.readyState = 3;
    }
  }

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        Notification: FakeNotification,
        WebSocket: OpenWebSocket,
      },
      async () => {
        await withAppHooks(
          {
            isBrowserNotificationsEnabled: () => true,
            syncTabStatus,
            setLiveActivity: (label: string | null) => {
              state.isGenerating = Boolean(label);
              state.activityLabel = label;
            },
            renderSessions: () => {},
            refreshSessions: () => Promise.resolve(),
            refreshInspector: () => Promise.resolve(),
            refreshCurrentSessionSnapshotSilently: () => Promise.resolve(),
            drainPromptQueue: () => Promise.resolve(),
            ttsFlush: () => {},
          },
          async () => {
            await withApiClient({ get: <T>() => Promise.resolve([] as T) }, async () => {
              state.ws = new WebSocket('ws://test');
              state.activeAgentId = 'agy';
              state.sessionId = 'sess-cur';
              state.sessions = [
                { sessionId: 'sess-cur', title: 'Current Task' },
                { sessionId: 'sess-bg', title: 'Background Task' },
                { sessionId: 'sess-cancel', title: 'Cancelled Task' },
              ];
              state.sessionCache.set('sess-bg', {
                items: [{ type: 'agent', body: 'All checks passed.', thought: '' }],
                planSteps: [],
                configOptions: [],
                usage: null,
                scrollTop: 0,
                isPinnedToBottom: true,
                expandedDetails: [],
                expandedTopLevelDetails: [],
              });

              // 1. finishTurnForSession on background session marks ready & notifies.
              setSessionActiveTurn('sess-bg', 'Running tests…', 'agy');
              finishTurnForSession('sess-bg', 'end_turn');
              assert.strictEqual(tabStatusState.readySessions.has('sess-bg'), true);
              assert.strictEqual(notifications.length, 1);
              assert.strictEqual(notifications[0]?.title, 'Ready · Background Task');
              assert.strictEqual(notifications[0]?.body, 'All checks passed.');

              // 2. finishTurnForSession with 'cancelled' clears needsInput without marking ready.
              tabStatusState.needsInputSessions.add('sess-cancel');
              setSessionActiveTurn('sess-cancel', 'Waiting…', 'agy');
              finishTurnForSession('sess-cancel', 'cancelled');
              assert.strictEqual(tabStatusState.needsInputSessions.has('sess-cancel'), false);
              assert.strictEqual(tabStatusState.readySessions.has('sess-cancel'), false);
              assert.strictEqual(notifications.length, 1);

              // 3. syncActiveTurns ending a remote turn on a hidden tab notifies & updates title.
              mockDoc.hidden = true;
              state.items = [{ type: 'agent', body: 'Deployed cleanly.', thought: '' }];
              state.isGenerating = true;
              state.activityLabel = 'Deploying…';
              state.activeTurns.set('sess-cur', {
                session_id: 'sess-cur',
                label: 'Deploying…',
                agent_id: 'agy',
              });
              await syncActiveTurns();
              assert.strictEqual(state.isGenerating, false);
              assert.strictEqual(tabStatusState.readySessions.has('sess-cur'), true);
              assert.strictEqual(computeTabStatus().status, 'ready');
              assert.strictEqual(mockDoc.title, 'Ready · Current Task — Redstart');
              assert.strictEqual(notifications.length, 2);
              assert.strictEqual(notifications[1]?.title, 'Ready · Current Task');
              assert.strictEqual(notifications[1]?.body, 'Deployed cleanly.');
            });
          },
        );
      },
    );
  } finally {
    resetAllClientState();
  }
});
