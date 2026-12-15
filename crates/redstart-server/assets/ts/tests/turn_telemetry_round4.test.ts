/// <reference lib="deno.ns" />
import { assert, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';
import { refreshCurrentSessionSnapshotSilently, selectSession } from '@rs/history';
import { state } from '@rs/state';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import {
  clearTurnTelemetryCache,
  mapTurnTelemetryToAssistantIndices,
  recordLiveTurnTelemetry,
} from '@rs/turn_telemetry';

class FakeOpenWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readyState = FakeOpenWebSocket.OPEN;
  close(): void {
    this.readyState = FakeOpenWebSocket.CLOSED;
  }
}

function makeRec(id: number, turnIndex: number, modelId: string, sid: string) {
  return {
    id,
    session_id: sid,
    turn_index: turnIndex,
    duration_ms: 1000,
    output_tokens: turnIndex * 100,
    is_estimated: false,
    model_id: modelId,
  };
}

function makeTestDoc() {
  const shellEl = makeMockEl('div');
  shellEl.dataset = { basePrefix: '', defaultCwd: '/repo' };
  const doc = makeMockDocument(
    {
      'rs-session-title': makeMockEl('span', 'rs-session-title'),
      'rs-timeline': makeMockEl('div', 'rs-timeline'),
      'rs-live-progress': makeMockEl('div', 'rs-live-progress'),
      'rs-prompt-input': makeMockEl('textarea', 'rs-prompt-input'),
    },
    shellEl,
  );
  const origCreate = doc.createElement;
  doc.createElement = (tag: string) => {
    const el = origCreate(tag);
    if (tag.toLowerCase() === 'template') {
      (el as unknown as { content: { children: unknown[] } }).content = { children: [] };
    }
    return el;
  };
  return doc;
}

function fakeApiGet(
  handler: (path: string) => Promise<unknown>,
): <T = unknown>(path: string) => Promise<T> {
  return <T = unknown>(path: string) => handler(path) as Promise<T>;
}

function fakeApiPost(
  handler: (path: string) => Promise<unknown>,
): <T = unknown>(path: string) => Promise<T> {
  return <T = unknown>(path: string) => handler(path) as Promise<T>;
}

Deno.test('R4-WEB-ANCHOR-01: stale replay render with ahead-of-timeline live WS telemetry never locks Turn 1 to Turn 3', async () => {
  const doc = makeTestDoc();
  let resolveOpen!: (val: unknown) => void;
  let resolveTelemetry!: (val: unknown) => void;
  const openPromise = new Promise<unknown>((resolve) => {
    resolveOpen = resolve;
  });
  const telemetryPromise = new Promise<unknown>((resolve) => {
    resolveTelemetry = resolve;
  });

  resetAllClientState();
  await withBrowserEnv({ document: doc, WebSocket: FakeOpenWebSocket }, async () => {
    await withApiClient(
      {
        get: fakeApiGet((path: string) => {
          if (path.includes('/telemetry')) return telemetryPromise;
          return Promise.resolve(null);
        }),
        post: fakeApiPost((path: string) => {
          if (path.includes('/open')) return openPromise;
          return Promise.resolve(null);
        }),
      },
      async () => {
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.sessionCache.set('sess-r4-anchor', {
          items: [
            { type: 'user', body: 'Q1' },
            { type: 'agent', thought: '', body: 'A1' },
          ],
          planSteps: [],
          configOptions: [],
          usage: null,
          scrollTop: 0,
          isPinnedToBottom: true,
          expandedDetails: [],
          expandedTopLevelDetails: [],
        });

        // While user is on another session, Turns 2 and 3 arrive over WS (no anchor exists yet).
        recordLiveTurnTelemetry('sess-r4-anchor', makeRec(20, 2, 'model-t2', 'sess-r4-anchor'));
        recordLiveTurnTelemetry('sess-r4-anchor', makeRec(30, 3, 'model-t3', 'sess-r4-anchor'));

        // Switch back: selectSession immediately renders stale [Q1, A1] during isReplaying = true.
        const selectDone = selectSession('sess-r4-anchor', false);
        await flushAsync();

        // Now /open and /telemetry both resolve with all 3 turns.
        resolveOpen({
          items: [
            { kind: 'user', body: 'Q1' },
            { kind: 'agent', body: 'A1' },
            { kind: 'user', body: 'Q2' },
            { kind: 'agent', body: 'A2' },
            { kind: 'user', body: 'Q3' },
            { kind: 'agent', body: 'A3' },
          ],
          active_turn: null,
        });
        resolveTelemetry({
          session_id: 'sess-r4-anchor',
          turns: [
            makeRec(10, 1, 'model-t1', 'sess-r4-anchor'),
            makeRec(20, 2, 'model-t2', 'sess-r4-anchor'),
            makeRec(30, 3, 'model-t3', 'sess-r4-anchor'),
          ],
        });
        await selectDone;
        await flushAsync();

        const mapped = mapTurnTelemetryToAssistantIndices('sess-r4-anchor', [1, 3, 5], false, 4);
        assertStrictEqual(mapped.get(1)?.model_id, 'model-t1');
        assertStrictEqual(mapped.get(3)?.model_id, 'model-t2');
        assertStrictEqual(mapped.get(5)?.model_id, 'model-t3');

        // Active-session variant: >=2 ahead-of-timeline live WS frames without prior anchor.
        clearTurnTelemetryCache();
        state.isReplaying = false;
        recordLiveTurnTelemetry(
          'sess-active-ahead',
          makeRec(20, 2, 'model-t2', 'sess-active-ahead'),
        );
        recordLiveTurnTelemetry(
          'sess-active-ahead',
          makeRec(30, 3, 'model-t3', 'sess-active-ahead'),
        );
        mapTurnTelemetryToAssistantIndices('sess-active-ahead', [1], false, 0);
        recordLiveTurnTelemetry(
          'sess-active-ahead',
          makeRec(10, 1, 'model-t1', 'sess-active-ahead'),
        );
        const activeAligned = mapTurnTelemetryToAssistantIndices(
          'sess-active-ahead',
          [1, 3, 5],
          false,
          4,
        );
        assertStrictEqual(activeAligned.get(1)?.model_id, 'model-t1');
        assertStrictEqual(activeAligned.get(3)?.model_id, 'model-t2');
        assertStrictEqual(activeAligned.get(5)?.model_id, 'model-t3');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('R4-2: selectSession does not freeze partial telemetry anchor before follow-up refresh settles', async () => {
  const doc = makeTestDoc();
  let telemetryCall = 0;
  let resolveOpen!: (val: unknown) => void;
  let resolveSecondTelemetry!: (val: unknown) => void;
  const openPromise = new Promise<unknown>((resolve) => {
    resolveOpen = resolve;
  });
  const secondTelemetryPromise = new Promise<unknown>((resolve) => {
    resolveSecondTelemetry = resolve;
  });

  resetAllClientState();
  await withBrowserEnv({ document: doc, WebSocket: FakeOpenWebSocket }, async () => {
    await withApiClient(
      {
        get: fakeApiGet((path: string) => {
          if (path.includes('/telemetry')) {
            telemetryCall += 1;
            if (telemetryCall === 1) {
              // Initial fetch settles before /open with only Turn 1 persisted so far.
              return Promise.resolve({
                session_id: 'sess-r4-partial',
                turns: [makeRec(10, 1, 'model-t1', 'sess-r4-partial')],
              });
            }
            return secondTelemetryPromise;
          }
          return Promise.resolve(null);
        }),
        post: fakeApiPost((path: string) => {
          if (path.includes('/open')) return openPromise;
          return Promise.resolve(null);
        }),
      },
      async () => {
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;

        const selectDone = selectSession('sess-r4-partial', false);
        // Let initial /telemetry resolve before /open so telemetrySettled becomes true.
        await flushAsync();

        // Now /open resolves with 2 completed turns; selectSession triggers follow-up /telemetry.
        resolveOpen({
          items: [
            { kind: 'user', body: 'Q1' },
            { kind: 'agent', body: 'A1' },
            { kind: 'user', body: 'Q2' },
            { kind: 'agent', body: 'A2' },
          ],
          active_turn: null,
        });
        await selectDone;
        assertStrictEqual(telemetryCall, 2);

        // Follow-up /telemetry resolves with [rec1, rec2]; rec2 MUST NOT be discarded.
        resolveSecondTelemetry({
          session_id: 'sess-r4-partial',
          turns: [
            makeRec(10, 1, 'model-t1', 'sess-r4-partial'),
            makeRec(20, 2, 'model-t2', 'sess-r4-partial'),
          ],
        });
        await flushAsync();

        const mapped = mapTurnTelemetryToAssistantIndices('sess-r4-partial', [1, 3], false, 2);
        assertStrictEqual(mapped.get(1)?.model_id, 'model-t1');
        assertStrictEqual(mapped.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('silent snapshot still fetches /telemetry when syncActiveTurns cleared isGenerating beforehand', async () => {
  const doc = makeTestDoc();
  const getPaths: string[] = [];

  resetAllClientState();
  await withBrowserEnv({ document: doc, WebSocket: FakeOpenWebSocket }, async () => {
    await withApiClient(
      {
        get: fakeApiGet((path: string) => {
          getPaths.push(path);
          if (path.includes('/snapshot')) {
            return Promise.resolve({
              items: [
                { kind: 'user', body: 'Q1' },
                { kind: 'agent', body: 'A1' },
                { kind: 'user', body: 'Q2' },
                { kind: 'agent', body: 'A2 final' },
              ],
              active_turn: null,
            });
          }
          if (path.includes('/telemetry')) {
            return Promise.resolve({
              session_id: 'sess-idle-before-snap',
              turns: [
                makeRec(10, 1, 'model-t1', 'sess-idle-before-snap'),
                makeRec(20, 2, 'model-t2', 'sess-idle-before-snap'),
              ],
            });
          }
          return Promise.resolve(null);
        }),
        post: fakeApiPost(() => Promise.resolve(null)),
      },
      async () => {
        state.sessionId = 'sess-idle-before-snap';
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.items = [
          { type: 'user', body: 'Q1' },
          { type: 'agent', thought: '', body: 'A1' },
        ];
        recordLiveTurnTelemetry(
          'sess-idle-before-snap',
          makeRec(10, 1, 'model-t1', 'sess-idle-before-snap'),
        );
        // Anchor Turn 1 cleanly.
        assertStrictEqual(
          mapTurnTelemetryToAssistantIndices('sess-idle-before-snap', [1], false, 0).get(1)
            ?.model_id,
          'model-t1',
        );

        // Turn 2 streamed locally, then syncActiveTurns flipped isGenerating -> false before snapshot.
        state.isGenerating = false;
        state.items = [
          { type: 'user', body: 'Q1' },
          { type: 'agent', thought: '', body: 'A1' },
          { type: 'user', body: 'Q2' },
          { type: 'agent', thought: '', body: 'A2 partial' },
        ];

        await refreshCurrentSessionSnapshotSilently();
        await flushAsync();

        assert(
          getPaths.some((p) => p === '/api/sessions/sess-idle-before-snap/telemetry'),
          'must fetch /telemetry even when isGenerating was already cleared before silent snapshot',
        );
        const mapped = mapTurnTelemetryToAssistantIndices(
          'sess-idle-before-snap',
          [1, 3],
          false,
          2,
        );
        assertStrictEqual(mapped.get(1)?.model_id, 'model-t1');
        assertStrictEqual(mapped.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('stream_smooth drains cleanly when streaming ends and cancels rAF if bubble disappears', async () => {
  const doc = makeTestDoc();
  let nextRafId = 100;
  const cancelledIds: number[] = [];
  const pendingCbs = new Map<number, (ts: number) => void>();

  resetAllClientState();
  await withBrowserEnv(
    {
      document: doc,
      requestAnimationFrame: (cb: (ts: number) => void) => {
        const id = nextRafId++;
        pendingCbs.set(id, cb);
        return id;
      },
      cancelAnimationFrame: (id: number) => {
        cancelledIds.push(id);
        pendingCbs.delete(id);
      },
    },
    () => {
      state.sessionId = 'sess-raf-cleanup';
      state.isGenerating = true;
      state.items = [
        { type: 'user', body: 'Hello' },
        {
          type: 'agent',
          thought: '',
          body: 'Word '.repeat(120),
        },
      ];
      renderTimeline(true);
      assert(pendingCbs.size >= 1, 'streaming render should schedule an rAF reveal frame');

      // Turning off live activity drains remaining buffered text smoothly over a bounded
      // sequence of rAF frames and leaves zero pending rAFs once finished.
      setLiveActivity(null);
      let frameTs = performance.now() + 16;
      let guard = 0;
      while (pendingCbs.size > 0 && guard < 40) {
        const entries = [...pendingCbs.entries()];
        pendingCbs.clear();
        for (const [, cb] of entries) cb(frameTs);
        frameTs += 16;
        guard += 1;
      }
      assert(guard >= 2 && guard < 40, `expected bounded multi-frame drain, took ${guard} frames`);
      assertStrictEqual(pendingCbs.size, 0);

      // If the streaming bubble disappears or timeline resets mid-stream, pending rAF must cancel immediately.
      state.isGenerating = true;
      state.items = [
        { type: 'user', body: 'Hello' },
        {
          type: 'agent',
          thought: '',
          body: 'Word '.repeat(160),
        },
      ];
      renderTimeline(true);
      assert(pendingCbs.size >= 1, 'resumed streaming should schedule a fresh rAF');
      const secondIds = [...pendingCbs.keys()];
      state.isGenerating = false;
      state.items = [{ type: 'user', body: 'Hello' }];
      renderTimeline(false);
      for (const id of secondIds) {
        assert(
          cancelledIds.includes(id),
          `expected pending stream rAF ${id} to be cancelled when streaming bubble disappears`,
        );
      }
      assertStrictEqual(pendingCbs.size, 0);
    },
  );
});
