/// <reference lib="deno.ns" />
import { ApiHttpError } from '@rs/api';
import { dispatchPrompt, handleComposerSubmit } from '@rs/composer';
import { refreshCurrentSessionSnapshotSilently, selectSession } from '@rs/history';
import { setSessionActiveTurn } from '@rs/plan';
import {
  dedupeSteeredUserBubble,
  editQueuedPrompt,
  enqueuePrompt,
  getSessionQueue,
  handleQueuedDispatchedAction,
  removeQueuedPrompt,
  sendQueuedPromptNow,
} from '@rs/queue';
import { dispatchSessionAction, getSessionStoreState } from '@rs/session_store';
import { mergeStreamingTextOverlap } from '@rs/snapshot_merge';
import { state } from '@rs/state';
import { prefs } from '@rs/tts';
import type { TimelineItem } from '@rs/types';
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

class OpenMockWs {
  static readonly OPEN = 1;
  static readonly CLOSED = 3;
  readyState = 1;
  send(): void {}
  close(): void {
    this.readyState = 3;
  }
}

Deno.test('P4-1: enqueuePrompt rollback, edit/remove HTTP errors & full record restore, send-now races, and dedupe', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const trayEl = makeMockEl('div', 'rs-queue-tray');
  const tlEl = makeMockEl('div', 'rs-timeline');
  pillEl.hidden = true;
  const doc = makeMockDocument({
    'rs-prompt-input': inputEl,
    'rs-activity-pill': pillEl,
    'rs-queue-tray': trayEl,
    'rs-timeline': tlEl,
  });

  let syncActiveTurnsCalls = 0;
  let fetchQueueCalls = 0;
  let postImpl: (path: string, body: unknown) => Promise<unknown> = () => Promise.resolve(null);
  const getImpl = (p: string): Promise<unknown> => {
    if (p.startsWith('/api/queue')) fetchQueueCalls += 1;
    return Promise.resolve([]);
  };
  let fetchImpl: (url: string, init?: RequestInit) => Promise<Response> = () =>
    Promise.resolve(new Response(null, { status: 200 }));

  try {
    await withBrowserEnv(
      {
        document: doc,
        WebSocket: OpenMockWs,
        fetch: (input: string | URL | Request, init?: RequestInit) =>
          fetchImpl(String(input), init),
      },
      async () => {
        await withAppHooks(
          {
            renderPendingAttachments: () => {},
            syncComposerActionButton: () => {},
            updateJumpLatestBtn: () => {},
            renderSessions: () => {},
            syncTabStatus: () => {},
            updateAgentChipActivity: () => {},
            renderPlanBar: () => {},
            renderTimeline: () => {},
            refreshSessions: () => Promise.resolve(true),
            refreshInspector: () => {},
            saveSessionCache: () => {},
            ensureSessionConnectedForSend: () => Promise.resolve(true),
            ttsFlush: () => {},
          },
          async () => {
            await withApiClient(
              {
                get: <T>(p: string) => {
                  if (p.includes('/api/active-turns')) {
                    syncActiveTurnsCalls += 1;
                    return Promise.resolve([] as T);
                  }
                  return getImpl(p).then((v) => v as T);
                },
                post: <T>(p: string, b: unknown) => postImpl(p, b).then((v) => v as T | null),
              },
              async () => {
                state.ws = new WebSocket('ws://test');
                state.activeAgentId = 'agy';
                state.sessionId = 'S1';

                // 1a. enqueuePrompt POST failure removes optimistic item, restores draft/attachments, shows error, clears Steering…
                const enqGate = Promise.withResolvers<unknown>();
                postImpl = () => enqGate.promise;
                inputEl.value = '';
                state.pendingImages = [];
                state.pendingFiles = [];
                const enqP = enqueuePrompt('S1', {
                  text: 'Retry me',
                  images: [{ name: 'a.png', mimeType: 'image/png', data: 'AA==' }],
                  files: [{ name: 'note.txt', kind: 'text', mimeType: 'text/plain', text: 'hi' }],
                });
                const opt = getSessionQueue('S1')[0];
                assert.ok(opt);
                await sendQueuedPromptNow('S1', opt.id);
                assert.strictEqual(state.activityLabel, 'Steering…');
                syncActiveTurnsCalls = 0;
                enqGate.reject(new ApiHttpError(429, 'Queue limit reached'));
                await enqP;
                assert.strictEqual(opt._cancelled, true);
                assert.strictEqual(getSessionQueue('S1').length, 0);
                assert.strictEqual(inputEl.value, 'Retry me');
                assert.strictEqual(state.pendingImages.length, 1);
                assert.strictEqual(state.pendingFiles.length, 1);
                assert.ok(pillEl.textContent.includes('Queue limit reached'));
                assert.ok(syncActiveTurnsCalls >= 1);

                // 1b. enqueuePrompt with _sendNowRequested surfaces /send-now HTTP 500 instead of swallowing.
                const enqGate2 = Promise.withResolvers<unknown>();
                postImpl = (p) =>
                  p === '/api/queue'
                    ? enqGate2.promise
                    : Promise.reject(new ApiHttpError(500, 'send-now failed'));
                const enqP2 = enqueuePrompt('S1', { text: 'Steer after create' });
                const opt2 = getSessionQueue('S1')[0];
                assert.ok(opt2);
                await sendQueuedPromptNow('S1', opt2.id);
                syncActiveTurnsCalls = 0;
                enqGate2.resolve({ id: 'srv-sn-fail' });
                await enqP2;
                assert.ok(pillEl.textContent.includes('send-now failed'));
                assert.ok(syncActiveTurnsCalls >= 1);

                // 2. editQueuedPrompt restores item & shows error on HTTP 500 without copying to composer.
                inputEl.value = '';
                state.pendingImages = [];
                state.pendingFiles = [];
                state.promptQueues.set('S1', [{
                  id: 'srv-1',
                  text: 'Truncated…',
                  images: [],
                  files: [],
                }]);
                fetchImpl = () => Promise.resolve(new Response('db error', { status: 500 }));
                await editQueuedPrompt('S1', 'srv-1');
                assert.strictEqual(inputEl.value, '');
                assert.strictEqual(getSessionQueue('S1').length, 1);
                assert.ok(pillEl.textContent.includes('HTTP 500'));

                // 3. editQueuedPrompt on 200 OK parses QueuedPromptRecord text + blocks_json + uploaded file trailers.
                const fullRec = {
                  id: 'srv-2',
                  session_id: 'S1',
                  text:
                    'Full untruncated prompt body\n[Attached file: /tmp/data.bin (application/octet-stream)]',
                  blocks_json: JSON.stringify([
                    { type: 'image', mimeType: 'image/jpeg', data: 'QUJD' },
                    { type: 'audio', mimeType: 'audio/ogg', data: 'T0dH' },
                    {
                      type: 'resource',
                      resource: {
                        uri: 'attachment://spec%20v1.md',
                        mimeType: 'text/markdown',
                        text: '# Hi',
                      },
                    },
                    { type: 'text', text: 'Full untruncated prompt body' },
                  ]),
                };
                state.promptQueues.set('S1', [{
                  id: 'srv-2',
                  text: 'Short',
                  images: [],
                  files: [],
                }]);
                fetchImpl = () =>
                  Promise.resolve(new Response(JSON.stringify(fullRec), { status: 200 }));
                await editQueuedPrompt('S1', 'srv-2');
                assert.strictEqual(inputEl.value, 'Full untruncated prompt body');
                assert.strictEqual(state.pendingImages.length, 1);
                assert.strictEqual(state.pendingImages[0]?.mimeType, 'image/jpeg');
                assert.strictEqual(state.pendingFiles.length, 3);
                assert.strictEqual(state.pendingFiles[0]?.kind, 'audio');
                assert.strictEqual(state.pendingFiles[1]?.name, 'spec v1.md');
                assert.strictEqual(state.pendingFiles[1]?.text, '# Hi');
                assert.strictEqual(state.pendingFiles[2]?.kind, 'uploaded');
                assert.strictEqual(state.pendingFiles[2]?.serverPath, '/tmp/data.bin');

                // 4. removeQueuedPrompt restores item & shows error on network failure.
                state.promptQueues.set('S1', [{
                  id: 'srv-3',
                  text: 'Keep me',
                  images: [],
                  files: [],
                }]);
                fetchImpl = () => Promise.reject(new Error('offline'));
                fetchQueueCalls = 0;
                await removeQueuedPrompt('S1', 'srv-3');
                assert.strictEqual(getSessionQueue('S1').length, 1);
                assert.ok(pillEl.textContent.includes('offline'));
                assert.ok(fetchQueueCalls >= 1);

                // 5. sendQueuedPromptNow clears localPromptSessions & ignores stale 202 after newer live WS event.
                state.localPromptSessions.set('S1', 10);
                state.promptQueues.set('S1', [{
                  id: 'srv-4',
                  text: 'Next',
                  images: [],
                  files: [],
                }]);
                const sendNowGate = Promise.withResolvers<unknown>();
                postImpl = () => sendNowGate.promise;
                const snP = sendQueuedPromptNow('S1', 'srv-4');
                assert.strictEqual(state.localPromptSessions.has('S1'), false);
                handleQueuedDispatchedAction({ sessionId: 'S1', text: 'Next' });
                dispatchSessionAction({ type: 'ws_live_event' });
                assert.strictEqual(state.activityLabel, 'Thinking…');
                sendNowGate.resolve({ status: 'accepted' });
                await snP;
                assert.strictEqual(state.activityLabel, 'Thinking…');

                // 6. sendQueuedPromptNow surfaces HTTP 500 error notice.
                state.promptQueues.set('S1', [{
                  id: 'srv-5',
                  text: 'Fail steer',
                  images: [],
                  files: [],
                }]);
                postImpl = () => Promise.reject(new ApiHttpError(500, 'steer broke'));
                await sendQueuedPromptNow('S1', 'srv-5');
                assert.ok(pillEl.textContent.includes('steer broke'));

                // 7. dedupeSteeredUserBubble does not swallow repeated identical prompt after answered turn.
                const answeredTimeline: TimelineItem[] = [
                  { type: 'user', body: 'continue' },
                  { type: 'agent', thought: '', body: 'Done.' },
                ];
                assert.strictEqual(dedupeSteeredUserBubble(answeredTimeline, 'continue'), false);
                const steeredTimeline: TimelineItem[] = [
                  { type: 'user', body: 'continue', _steered: true },
                  { type: 'agent', thought: '', body: 'Turn 1 tail' },
                ];
                assert.strictEqual(dedupeSteeredUserBubble(steeredTimeline, 'continue'), true);
              },
            );
          },
        );
      },
    );
  } finally {
    clearTimeout(pillEl._rsNoticeTimer as number | undefined);
    resetAllClientState();
  }
});

Deno.test('P4-2: silent snapshot preserves live optimistic turn, closed-WS selectSession, composer queue guard, and overlap merge', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const titleEl = makeMockEl('span', 'rs-session-title');
  const tlEl = makeMockEl('div', 'rs-timeline');
  const doc = makeMockDocument({
    'rs-prompt-input': inputEl,
    'rs-activity-pill': pillEl,
    'rs-session-title': titleEl,
    'rs-timeline': tlEl,
  });

  let getImpl: (p: string) => Promise<unknown> = () => Promise.resolve(null);
  let postImpl: (p: string, b: unknown) => Promise<unknown> = () => Promise.resolve(null);
  let rpcImpl: (m: string, p?: Record<string, unknown>) => Promise<unknown> = () =>
    Promise.resolve({ stopReason: 'end_turn' });

  try {
    await withBrowserEnv({ document: doc, WebSocket: OpenMockWs }, async () => {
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
          fetchSessionQueue: () => {},
          refreshAttentionInbox: () => {},
          refreshSessions: () => Promise.resolve(true),
          ensureSessionConnectedForSend: () => Promise.resolve(true),
        },
        async () => {
          await withApiClient(
            {
              get: <T>(p: string) => getImpl(p).then((v) => v as T),
              post: <T>(p: string, b: unknown) => postImpl(p, b).then((v) => v as T | null),
              rpcCall: <T>(m: string, p?: Record<string, unknown>) =>
                rpcImpl(m, p).then((v) => v as T),
            },
            async () => {
              // 1a. In-flight silent snapshot must not wipe optimistic prompt or resurrect stale plan.
              state.ws = new WebSocket('ws://test');
              state.activeAgentId = 'agy';
              state.sessionId = 'S1';
              state.items = [{ type: 'user', body: 'Turn 1' }];
              const snapGate = Promise.withResolvers<unknown>();
              getImpl = (p) => (p.includes('/snapshot') ? snapGate.promise : Promise.resolve([]));
              const promptGate = Promise.withResolvers<unknown>();
              rpcImpl = () => promptGate.promise;

              const snapP = refreshCurrentSessionSnapshotSilently();
              const seqBefore = getSessionStoreState().wsLiveEventRev;
              const promptP = dispatchPrompt({ text: 'Turn 2 optimistic' });
              await flushAsync();
              assert.ok(getSessionStoreState().wsLiveEventRev > seqBefore);
              assert.strictEqual(state.items.length, 2);
              assert.strictEqual(state.planSteps.length, 0);

              snapGate.resolve({
                items: [
                  { kind: 'user', body: 'Turn 1' },
                  { kind: 'agent', body: 'Old reply' },
                  { kind: 'agent', body: 'Extra stale item' },
                ],
                plan: [{ content: 'Old step', status: 'in_progress' }],
                active_turn: null,
              });
              await snapP;
              assert.strictEqual(state.items.length, 2);
              assert.strictEqual(state.items[1]?.type, 'user');
              assert.strictEqual(state.planSteps.length, 0);
              promptGate.resolve({ stopReason: 'end_turn' });
              await promptP;

              // 1b. Late stopReason: 'steered' reply does not overwrite active label if localPromptSessions moved on.
              const steerGate = Promise.withResolvers<unknown>();
              rpcImpl = () => steerGate.promise;
              const steerP = dispatchPrompt({ text: 'Steer superseded', interrupt: true });
              await flushAsync();
              handleQueuedDispatchedAction({ sessionId: 'S1', text: 'Turn 2 live' });
              assert.strictEqual(state.activityLabel, 'Thinking…');
              steerGate.resolve({ stopReason: 'steered' });
              await steerP;
              assert.strictEqual(state.activityLabel, 'Thinking…');

              // 2. selectSession preserves cached.planSteps, shows notice, avoids 'New session' on /open error.
              state.sessionCache.set('S-CACHED', {
                items: [{ type: 'user', body: 'Cached' }],
                planSteps: [{ content: 'Step A', title: 'Step A', status: 'in_progress' }],
                configOptions: [],
                usage: null,
                scrollTop: 0,
                isPinnedToBottom: true,
                expandedDetails: [],
                expandedTopLevelDetails: [],
              });
              postImpl = () => Promise.reject(new ApiHttpError(502, 'agent crashed'));
              await selectSession({ sessionId: 'S-CACHED', cwd: '/repo', title: null }, false);
              assert.strictEqual(state.planSteps.length, 1);
              assert.strictEqual(state.planSteps[0]?.content, 'Step A');
              assert.ok(pillEl.textContent.includes('agent crashed'));

              state.sessionCache.delete('S-FAIL-NEW-12345');
              await selectSession(
                { sessionId: 'S-FAIL-NEW-12345', cwd: '/repo', title: null },
                false,
              );
              assert.notStrictEqual(titleEl.textContent, 'New session');

              // 3. selectSession must not activate live turn on closed WS.
              const closedWs = new OpenMockWs();
              closedWs.readyState = OpenMockWs.CLOSED;
              state.ws = closedWs as unknown as WebSocket;
              state.activeTurns.clear();
              postImpl = () =>
                Promise.resolve({
                  items: [{ kind: 'user', body: 'Hi' }],
                  active_turn: { label: 'Running…', agent_id: 'agy' },
                });
              await selectSession({ sessionId: 'S-CLOSED', cwd: '/repo', title: 'Closed' }, false);
              assert.strictEqual(state.activeTurns.has('S-CLOSED'), false);
              assert.strictEqual(state.isGenerating, false);

              // 4. handleComposerSubmit does not bypass reconnect with direct enqueuePrompt when WS is closed.
              prefs.busySendMode = 'queue';
              state.sessionId = 'S-RECON';
              setSessionActiveTurn('S-RECON', 'Working…', 'agy');
              let directQueuePosts = 0;
              let ensuredCalled = 0;
              postImpl = (p) => {
                if (p === '/api/queue') directQueuePosts += 1;
                return Promise.resolve({ id: 'q-1' });
              };
              await withAppHooks(
                {
                  ensureSessionConnectedForSend: () => {
                    ensuredCalled += 1;
                    return Promise.resolve(false);
                  },
                },
                async () => {
                  inputEl.value = 'queued while offline';
                  await handleComposerSubmit({ preventDefault() {} } as Event);
                },
              );
              assert.strictEqual(ensuredCalled, 1);
              assert.strictEqual(directQueuePosts, 0);
              assert.strictEqual(inputEl.value, 'queued while offline');

              // 5. mergeStreamingTextOverlap handles multi-chunk prefix, superset, and mid-stream containment.
              assert.strictEqual(
                mergeStreamingTextOverlap(
                  'Hello world! How are you doing today in Redstart?',
                  'Hello world! How are you doing',
                  ['Hello world! ', 'How are you doing'],
                ),
                'Hello world! How are you doing today in Redstart?',
              );
              assert.strictEqual(
                mergeStreamingTextOverlap('Hello world', 'Hello world! How are you?', [
                  'Hello world! How are you?',
                ]),
                'Hello world! How are you?',
              );
              assert.strictEqual(
                mergeStreamingTextOverlap(
                  'Prefix: Hello world! How are you doing today?',
                  'Hello world! How are you',
                  ['Hello world! ', 'How are you'],
                ),
                'Prefix: Hello world! How are you doing today?',
              );
            },
          );
        },
      );
    });
  } finally {
    clearTimeout(pillEl._rsNoticeTimer as number | undefined);
    resetAllClientState();
  }
});
