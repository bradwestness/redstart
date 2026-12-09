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
import { collectFinalAssistantTurnIndices, groupWebTimelineEntries } from '@rs/tool_groups';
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

function makeRec(id: number, turnIndex: number, modelId: string, sid = 'sess-sync') {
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

Deno.test('silent snapshot catch-up fetches /telemetry and pins Turn 1 without tail-shifting onto Turn 2', async () => {
  const doc = makeTestDoc();
  let resolveTelemetry!: (val: unknown) => void;
  const telemetryPromise = new Promise<unknown>((resolve) => {
    resolveTelemetry = resolve;
  });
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
                { kind: 'agent', body: 'A2' },
              ],
              active_turn: null,
            });
          }
          if (path.includes('/telemetry')) return telemetryPromise;
          return Promise.resolve(null);
        }),
        post: fakeApiPost(() => Promise.resolve(null)),
      },
      async () => {
        state.sessionId = 'sess-sync';
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.items = [
          { type: 'user', body: 'Q1' },
          { type: 'agent', thought: '', body: 'A1' },
        ];
        recordLiveTurnTelemetry('sess-sync', makeRec(10, 1, 'model-t1'));
        const initialMapped = mapTurnTelemetryToAssistantIndices('sess-sync', [1], false, 0);
        assertStrictEqual(initialMapped.get(1)?.model_id, 'model-t1');

        // Turn 2 completes remotely; live WS turn_telemetry was missed.
        await refreshCurrentSessionSnapshotSilently();

        // /telemetry must have been triggered automatically.
        assert(
          getPaths.some((p) => p === '/api/sessions/sess-sync/telemetry'),
          `expected /telemetry fetch, got: ${JSON.stringify(getPaths)}`,
        );

        // While /telemetry is still in flight, Turn 1 MUST stay bound to model-t1 and Turn 2 MUST NOT steal it.
        const indices = collectFinalAssistantTurnIndices(
          groupWebTimelineEntries(state.items, false, 2),
        );
        assertStrictEqual(indices.join(','), '1,3');
        const midFlight = mapTurnTelemetryToAssistantIndices('sess-sync', indices, false, 2);
        assertStrictEqual(midFlight.get(1)?.model_id, 'model-t1');
        assertStrictEqual(midFlight.get(3), undefined);

        // Once /telemetry resolves, both turns bind to their exact telemetry records.
        resolveTelemetry({
          session_id: 'sess-sync',
          turns: [makeRec(10, 1, 'model-t1'), makeRec(20, 2, 'model-t2')],
        });
        await flushAsync();

        const afterFetch = mapTurnTelemetryToAssistantIndices('sess-sync', indices, false, 2);
        assertStrictEqual(afterFetch.get(1)?.model_id, 'model-t1');
        assertStrictEqual(afterFetch.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('silent snapshot completing an active streaming turn without adding items fetches /telemetry', async () => {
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
                { kind: 'agent', body: 'A2 done' },
              ],
              active_turn: null,
            });
          }
          if (path.includes('/telemetry')) {
            return Promise.resolve({
              session_id: 'sess-finish',
              turns: [
                makeRec(10, 1, 'model-t1', 'sess-finish'),
                makeRec(20, 2, 'model-t2', 'sess-finish'),
              ],
            });
          }
          return Promise.resolve(null);
        }),
        post: fakeApiPost(() => Promise.resolve(null)),
      },
      async () => {
        state.sessionId = 'sess-finish';
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.isGenerating = true;
        state.items = [
          { type: 'user', body: 'Q1' },
          { type: 'agent', thought: '', body: 'A1' },
          { type: 'user', body: 'Q2' },
          { type: 'agent', thought: '', body: 'A2 done' },
        ];
        recordLiveTurnTelemetry('sess-finish', makeRec(10, 1, 'model-t1', 'sess-finish'));

        await refreshCurrentSessionSnapshotSilently();
        await flushAsync();

        assert(
          getPaths.some((p) => p === '/api/sessions/sess-finish/telemetry'),
          'expected /telemetry fetch when active_turn flips to null',
        );
        const mapped = mapTurnTelemetryToAssistantIndices('sess-finish', [1, 3], false, 2);
        assertStrictEqual(mapped.get(1)?.model_id, 'model-t1');
        assertStrictEqual(mapped.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('silent snapshot skips redundant /telemetry fetch when live WS already delivered Turn 2', async () => {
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
                { kind: 'agent', body: 'A2' },
              ],
              active_turn: null,
            });
          }
          return Promise.resolve(null);
        }),
        post: fakeApiPost(() => Promise.resolve(null)),
      },
      async () => {
        state.sessionId = 'sess-covered';
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.items = [
          { type: 'user', body: 'Q1' },
          { type: 'agent', thought: '', body: 'A1' },
        ];
        recordLiveTurnTelemetry('sess-covered', makeRec(10, 1, 'model-t1', 'sess-covered'));
        assertStrictEqual(
          mapTurnTelemetryToAssistantIndices('sess-covered', [1], false, 0).get(1)?.model_id,
          'model-t1',
        );
        recordLiveTurnTelemetry('sess-covered', makeRec(20, 2, 'model-t2', 'sess-covered'));

        await refreshCurrentSessionSnapshotSilently();
        await flushAsync();

        assertStrictEqual(
          getPaths.some((p) => p.includes('/telemetry')),
          false,
          'must not fetch /telemetry when cache already covers newly completed turns',
        );
        const mapped = mapTurnTelemetryToAssistantIndices('sess-covered', [1, 3], false, 2);
        assertStrictEqual(mapped.get(1)?.model_id, 'model-t1');
        assertStrictEqual(mapped.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('ahead-of-snapshot /telemetry in selectSession does not tail-shift Turn 2 onto cached Turn 1', async () => {
  const doc = makeTestDoc();

  resetAllClientState();
  await withBrowserEnv({ document: doc, WebSocket: FakeOpenWebSocket }, async () => {
    await withApiClient(
      {
        get: fakeApiGet((path: string) => {
          if (path.includes('/telemetry')) {
            return Promise.resolve({
              session_id: 'sess-ahead',
              turns: [
                makeRec(10, 1, 'model-t1', 'sess-ahead'),
                makeRec(20, 2, 'model-t2', 'sess-ahead'),
              ],
            });
          }
          return Promise.resolve(null);
        }),
        // Simulate /open failing so selectSession falls back to stale cached Turn 1 items.
        post: fakeApiPost(() => Promise.reject(new Error('temporary open failure'))),
      },
      async () => {
        state.ws = new FakeOpenWebSocket() as unknown as WebSocket;
        state.sessionCache.set('sess-ahead', {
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
        recordLiveTurnTelemetry('sess-ahead', makeRec(10, 1, 'model-t1', 'sess-ahead'));

        await selectSession('sess-ahead', false);
        await flushAsync();

        // Even though /telemetry returned [t1, t2], cached timeline only has Turn 1 — must stay pinned to t1.
        const whileStale = mapTurnTelemetryToAssistantIndices('sess-ahead', [1], false, 0);
        assertStrictEqual(whileStale.get(1)?.model_id, 'model-t1');

        // Once Turn 2 arrives in the timeline, both turns align cleanly.
        const onceCaughtUp = mapTurnTelemetryToAssistantIndices('sess-ahead', [1, 3], false, 2);
        assertStrictEqual(onceCaughtUp.get(1)?.model_id, 'model-t1');
        assertStrictEqual(onceCaughtUp.get(3)?.model_id, 'model-t2');
        clearTurnTelemetryCache();
      },
    );
  });
});

Deno.test('early live turn_telemetry before turn_finished does not mis-anchor onto legacy turn or skip turn_index gaps', async () => {
  const doc = makeTestDoc();
  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    state.sessionId = 'sess-legacy-live';

    // Legacy Turn 0 has no telemetry; Turn 1 is actively streaming when live turn_telemetry arrives first.
    recordLiveTurnTelemetry('sess-legacy-live', makeRec(10, 1, 'model-t1', 'sess-legacy-live'));
    // Render while Turn 1 is still marked streaming (isGenerating = true, lastSlotIdx 3 > lastUserIdx 2).
    mapTurnTelemetryToAssistantIndices('sess-legacy-live', [1, 3], true, 2);

    // Next tick: turn_finished flips isGenerating to false; Turn 1 MUST receive model-t1, NOT Turn 0.
    const afterFinish = mapTurnTelemetryToAssistantIndices('sess-legacy-live', [1, 3], false, 2);
    assertStrictEqual(afterFinish.get(1), undefined);
    assertStrictEqual(afterFinish.get(3)?.model_id, 'model-t1');

    // Now simulate a turn_index gap: Turn 2 (turn_index 2) missed, live Turn 3 (turn_index 3) arrives.
    recordLiveTurnTelemetry('sess-legacy-live', makeRec(30, 3, 'model-t3', 'sess-legacy-live'));
    const withGap = mapTurnTelemetryToAssistantIndices('sess-legacy-live', [1, 3, 5, 7], false, 6);
    assertStrictEqual(withGap.get(1), undefined);
    assertStrictEqual(withGap.get(3)?.model_id, 'model-t1');
    assertStrictEqual(withGap.get(5), undefined);
    assertStrictEqual(withGap.get(7)?.model_id, 'model-t3');

    // Once /telemetry fills Turn 2 (turn_index 2), all three turns bind contiguously.
    recordLiveTurnTelemetry('sess-legacy-live', makeRec(20, 2, 'model-t2', 'sess-legacy-live'));
    const filled = mapTurnTelemetryToAssistantIndices('sess-legacy-live', [1, 3, 5, 7], false, 6);
    assertStrictEqual(filled.get(3)?.model_id, 'model-t1');
    assertStrictEqual(filled.get(5)?.model_id, 'model-t2');
    assertStrictEqual(filled.get(7)?.model_id, 'model-t3');
    clearTurnTelemetryCache();
  });
});
