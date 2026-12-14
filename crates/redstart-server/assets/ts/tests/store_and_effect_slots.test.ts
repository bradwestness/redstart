/// <reference lib="deno.ns" />
import { EffectSlotManager, isAbortError, KeyedFifoQueue } from '@rs/effect_slots';
import { refreshCurrentSessionSnapshotSilently, selectSession } from '@rs/history';
import {
  dispatchSessionAction,
  EFFECT_SLOTS,
  getSessionStoreState,
  sessionEffects,
} from '@rs/session_store';
import { refreshSessions } from '@rs/sessions';
import { state } from '@rs/state';
import { createStore } from '@rs/store';
import {
  getUnifiedFilters,
  getUnifiedPayload,
  invalidateUnifiedRefresh,
  refreshUnifiedSessions,
  resetUnifiedMenuForTest,
  setUnifiedFilterTab,
} from '@rs/unified_menu';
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
  readyState = 1;
  send(): void {}
  close(): void {}
}

function expectThrows(fn: () => void): void {
  let threw = false;
  try {
    fn();
  } catch {
    threw = true;
  }
  assert.strictEqual(threw, true, 'expected callback to throw');
}

Deno.test('createStore: sequential re-entrant dispatch, slice subscriptions, error recovery, and reset', () => {
  interface CounterState {
    readonly count: number;
    readonly tag: string;
  }
  type CounterAction =
    | { type: 'inc'; by: number }
    | { type: 'tag'; value: string }
    | { type: 'noop' }
    | { type: 'illegal_reenter' };

  const store = createStore<CounterState, CounterAction>(
    () => ({ count: 0, tag: 'init' }),
    (prev, action) => {
      switch (action.type) {
        case 'inc':
          return { ...prev, count: prev.count + action.by };
        case 'tag':
          return prev.tag === action.value ? prev : { ...prev, tag: action.value };
        case 'noop':
          return prev;
        case 'illegal_reenter':
          store.dispatch({ type: 'inc', by: 1 });
          return prev;
      }
    },
  );

  // Re-entrant dispatch from listener queues FIFO after current notification pass.
  const observed: string[] = [];
  const unsub1 = store.subscribe((next, prev) => {
    observed.push(`L1:${prev.count}->${next.count}:${next.tag}`);
    if (next.count === 1 && next.tag === 'init') {
      store.dispatch({ type: 'tag', value: 'queued' });
      store.dispatch({ type: 'inc', by: 2 });
    }
  });
  const unsub2 = store.subscribe((next, prev) => {
    observed.push(`L2:${prev.count}->${next.count}:${next.tag}`);
  });

  store.dispatch({ type: 'inc', by: 1 });
  assert.deepStrictEqual(observed, [
    'L1:0->1:init',
    'L2:0->1:init',
    'L1:1->1:queued',
    'L2:1->1:queued',
    'L1:1->3:queued',
    'L2:1->3:queued',
  ]);
  assert.deepStrictEqual(store.getState(), { count: 3, tag: 'queued' });

  // No-op action does not fire listeners.
  observed.length = 0;
  store.dispatch({ type: 'noop' });
  assert.deepStrictEqual(observed, []);
  unsub1();
  unsub2();

  // Slice subscription fires only when selected slice changes.
  const tagChanges: Array<[string, string]> = [];
  const unsubSlice = store.subscribeSlice(
    (s) => s.tag,
    (next, prev) => tagChanges.push([prev, next]),
  );
  store.dispatch({ type: 'inc', by: 5 });
  assert.deepStrictEqual(tagChanges, []);
  store.dispatch({ type: 'tag', value: 'v2' });
  assert.deepStrictEqual(tagChanges, [['queued', 'v2']]);
  unsubSlice();

  // Synchronous dispatch inside reducer throws without wedging the store.
  expectThrows(() => store.dispatch({ type: 'illegal_reenter' }));
  assert.strictEqual(store.dispatch({ type: 'inc', by: 1 }).count, 9);

  // Listener throwing recovers cleanly and allows subsequent dispatches.
  const unsubThrow = store.subscribe(() => {
    throw new Error('boom');
  });
  expectThrows(() => store.dispatch({ type: 'inc', by: 1 }));
  unsubThrow();
  assert.strictEqual(store.dispatch({ type: 'inc', by: 1 }).count, 11);

  // Silent reset vs notifying reset.
  let resetNotified = 0;
  const unsubReset = store.subscribe(() => {
    resetNotified += 1;
  });
  store.reset();
  assert.strictEqual(store.getState().count, 0);
  assert.strictEqual(resetNotified, 0);
  store.dispatch({ type: 'inc', by: 4 });
  assert.strictEqual(resetNotified, 1);
  store.reset({ notify: true });
  assert.strictEqual(resetNotified, 2);
  unsubReset();
});

Deno.test('EffectSlotManager: runLatest aborts superseded signals and runCoalesced collapses + cancels cleanly', async () => {
  const mgr = new EffectSlotManager();
  const signals: AbortSignal[] = [];
  const gates = [Promise.withResolvers<string>(), Promise.withResolvers<string>()];

  const p1 = mgr.runLatest('open', async (ctx) => {
    signals.push(ctx.signal);
    const val = await gates[0]!.promise;
    return ctx.isCurrent() ? val : 'stale-1';
  });
  assert.strictEqual(mgr.isInFlight('open'), true);
  assert.strictEqual(signals[0]?.aborted, false);

  const p2 = mgr.runLatest('open', async (ctx) => {
    signals.push(ctx.signal);
    const val = await gates[1]!.promise;
    return ctx.isCurrent() ? val : 'stale-2';
  });
  assert.strictEqual(signals[0]?.aborted, true, 'newer runLatest must abort previous AbortSignal');
  assert.strictEqual(signals[1]?.aborted, false);

  gates[1]!.resolve('fresh-2');
  assert.strictEqual(await p2, 'fresh-2');
  assert.strictEqual(mgr.isInFlight('open'), false);

  gates[0]!.resolve('late-1');
  assert.strictEqual(await p1, 'stale-1');

  // runCoalesced collapses 3 triggers into 2 executions.
  let runCount = 0;
  const cGates = [Promise.withResolvers<void>(), Promise.withResolvers<void>()];
  const c1 = mgr.runCoalesced('snap', async () => {
    const idx = runCount++;
    await cGates[idx]!.promise;
  });
  const c2 = mgr.runCoalesced('snap', async () => {
    const idx = runCount++;
    await cGates[idx]!.promise;
  });
  const c3 = mgr.runCoalesced('snap', async () => {
    const idx = runCount++;
    await cGates[idx]!.promise;
  });
  assert.strictEqual(c1, c2);
  assert.strictEqual(c2, c3);
  assert.strictEqual(runCount, 1);
  cGates[0]!.resolve();
  await flushAsync();
  assert.strictEqual(runCount, 2);
  cGates[1]!.resolve();
  await c1;
  assert.strictEqual(runCount, 2);

  // Cancelling a coalesced run aborts its signal, drops pending rerun, and permits an immediate new run.
  let abortedObserved = false;
  let newSessionRan = false;
  const slowGate = Promise.withResolvers<void>();
  const oldRun = mgr.runCoalesced('snap', async (ctx) => {
    ctx.signal.addEventListener('abort', () => {
      abortedObserved = true;
    });
    await slowGate.promise;
  });
  void mgr.runCoalesced('snap', () => {
    throw new Error('dropped trailing rerun must never execute after cancel');
  });
  mgr.cancel('snap');
  assert.strictEqual(abortedObserved, true);
  assert.strictEqual(mgr.isInFlight('snap'), false);

  await mgr.runCoalesced('snap', async (ctx) => {
    assert.strictEqual(ctx.isCurrent(), true);
    newSessionRan = true;
    await Promise.resolve();
  });
  assert.strictEqual(newSessionRan, true);
  slowGate.resolve();
  await oldRun;
});

Deno.test('KeyedFifoQueue: strict per-key FIFO, independent key concurrency, error isolation, and epoch reset', async () => {
  const queue = new KeyedFifoQueue();
  const order: string[] = [];
  const gA1 = Promise.withResolvers<void>();
  const gB1 = Promise.withResolvers<void>();

  const pA1 = queue.enqueue(
    'A',
    async () => {
      order.push('A1:start');
      await gA1.promise;
      order.push('A1:end');
      throw new Error('A1 failed');
    },
    () => 'stale',
  );
  const pA2 = queue.enqueue(
    'A',
    async () => {
      order.push('A2:run');
      await Promise.resolve();
      return 'A2:ok';
    },
    () => 'stale',
  );
  const pB1 = queue.enqueue(
    'B',
    async () => {
      order.push('B1:start');
      await gB1.promise;
      order.push('B1:end');
      return 'B1:ok';
    },
    () => 'stale',
  );

  assert.strictEqual(queue.hasPending('A'), true);
  assert.strictEqual(queue.pendingCount(), 2);
  assert.deepStrictEqual(order, ['A1:start', 'B1:start']);

  gB1.resolve();
  assert.strictEqual(await pB1, 'B1:ok');
  assert.strictEqual(queue.hasPending('B'), false);

  gA1.resolve();
  let a1Threw = false;
  try {
    await pA1;
  } catch {
    a1Threw = true;
  }
  assert.strictEqual(a1Threw, true);
  assert.strictEqual(await pA2, 'A2:ok');
  assert.strictEqual(queue.hasPending(), false);
  assert.deepStrictEqual(order, ['A1:start', 'B1:start', 'B1:end', 'A1:end', 'A2:run']);

  // Reset fences queued tasks without running them.
  const gC1 = Promise.withResolvers<void>();
  let c2Ran = false;
  const pC1 = queue.enqueue(
    'C',
    async (ctx) => {
      await gC1.promise;
      return ctx.isCurrent() ? 'fresh' : 'stale-after-await';
    },
    () => 'stale-before-start',
  );
  const pC2 = queue.enqueue(
    'C',
    () => {
      c2Ran = true;
      return Promise.resolve('should-not-run');
    },
    () => 'stale-before-start',
  );
  queue.reset();
  assert.strictEqual(queue.hasPending(), false);
  gC1.resolve();
  assert.strictEqual(await pC1, 'stale-after-await');
  assert.strictEqual(await pC2, 'stale-before-start');
  assert.strictEqual(c2Ran, false);
});

Deno.test('Session store & effect slots: selectSession aborts superseded /open, silent snapshot cancels on switch, unified menu aborts on invalidate', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  resetUnifiedMenuForTest();
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const doc = makeMockDocument({
    'rs-timeline': makeMockEl('div', 'rs-timeline'),
    'rs-session-title': makeMockEl('span', 'rs-session-title'),
    'rs-live-progress': makeMockEl('div', 'rs-live-progress'),
    'rs-activity-pill': pillEl,
  });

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
          syncTabStatus: () => {},
          syncComposerActionButton: () => {},
          updateTopbarCwd: () => {},
          fetchSessionQueue: () => {},
          refreshInspector: () => {},
          refreshAttentionInbox: () => {},
          ttsStop: () => {},
        },
        async () => {
          const openSignals: AbortSignal[] = [];
          const openGates: Array<PromiseWithResolvers<unknown>> = [];
          const snapSignals: AbortSignal[] = [];
          const snapGates: Array<PromiseWithResolvers<unknown>> = [];
          const unifiedSignals: AbortSignal[] = [];
          const unifiedGates: Array<PromiseWithResolvers<unknown>> = [];

          await withApiClient(
            {
              post: <T>(path: string, _body: unknown, opts?: { signal?: AbortSignal }) => {
                if (path.includes('/open')) {
                  if (opts?.signal) openSignals.push(opts.signal);
                  const gate = Promise.withResolvers<unknown>();
                  opts?.signal?.addEventListener('abort', () => {
                    gate.reject(new DOMException('Aborted', 'AbortError'));
                  });
                  openGates.push(gate);
                  return gate.promise as Promise<T | null>;
                }
                return Promise.resolve(null);
              },
              get: <T>(path: string, opts?: { signal?: AbortSignal }) => {
                if (path.includes('/snapshot')) {
                  if (opts?.signal) snapSignals.push(opts.signal);
                  const gate = Promise.withResolvers<unknown>();
                  snapGates.push(gate);
                  return gate.promise as Promise<T>;
                }
                if (path.includes('/api/fleet/sessions')) {
                  if (opts?.signal) unifiedSignals.push(opts.signal);
                  const gate = Promise.withResolvers<unknown>();
                  unifiedGates.push(gate);
                  return gate.promise as Promise<T>;
                }
                if (path.includes('/api/sessions')) {
                  return Promise.resolve({ sessions: [] } as T);
                }
                return Promise.resolve([] as T);
              },
            },
            async () => {
              state.ws = new WebSocket('ws://test');
              state.activeAgentId = 'agy';

              // 1. Rapid selectSession(S1) -> selectSession(S2) aborts S1's AbortSignal and leaves zero error notices.
              const s1P = selectSession({ sessionId: 'S1', cwd: '/repo', title: 'First' }, false);
              assert.strictEqual(openSignals.length, 1);
              assert.strictEqual(openSignals[0]?.aborted, false);
              const loadGenAfterS1 = getSessionStoreState().loadGen;

              const s2P = selectSession({ sessionId: 'S2', cwd: '/repo', title: 'Second' }, false);
              assert.strictEqual(openSignals.length, 2);
              assert.strictEqual(openSignals[0]?.aborted, true);
              assert.strictEqual(getSessionStoreState().loadGen, loadGenAfterS1 + 1);

              openGates[1]!.resolve({
                items: [{ kind: 'user', body: 'Hello S2' }],
                loaded_from_agent: true,
              });
              await Promise.all([s1P, s2P]);
              assert.strictEqual(state.sessionId, 'S2');
              assert.strictEqual(state.items.length, 1);
              assert.strictEqual(pillEl.textContent, '');

              // 2. Switching sessions cancels in-flight silent snapshot and drops any queued rerun.
              const snapP = refreshCurrentSessionSnapshotSilently();
              void refreshCurrentSessionSnapshotSilently();
              assert.strictEqual(snapSignals.length, 1);
              assert.strictEqual(snapSignals[0]?.aborted, false);
              assert.strictEqual(sessionEffects.isInFlight(EFFECT_SLOTS.SILENT_SNAPSHOT), true);

              const s3P = selectSession({ sessionId: 'S3', cwd: '/repo', title: 'Third' }, false);
              assert.strictEqual(snapSignals[0]?.aborted, true);
              openGates[2]!.resolve({
                items: [{ kind: 'user', body: 'Hello S3' }],
                loaded_from_agent: true,
              });
              snapGates[0]!.resolve({ items: [{ kind: 'user', body: 'Stale S2' }] });
              await Promise.all([snapP, s3P]);
              assert.strictEqual(
                snapSignals.length,
                1,
                'cancelled coalesced snapshot must not rerun',
              );
              assert.strictEqual(state.sessionId, 'S3');
              const firstItem = state.items[0];
              assert.strictEqual(firstItem?.type, 'user');
              if (firstItem?.type === 'user') assert.strictEqual(firstItem.body, 'Hello S3');

              // 3. Unified menu filters & payload flow through sessionStore and abort on invalidate.
              setUnifiedFilterTab('pinned');
              assert.strictEqual(getUnifiedFilters().tab, 'pinned');
              const u1 = refreshUnifiedSessions();
              assert.strictEqual(unifiedSignals.length, 1);
              assert.strictEqual(unifiedSignals[0]?.aborted, false);
              invalidateUnifiedRefresh();
              assert.strictEqual(unifiedSignals[0]?.aborted, true);
              unifiedGates[0]!.resolve({
                self_host_id: 'h1',
                self_host_name: 'workstation',
                hosts: [],
                agents: [],
                sessions: [],
                errors: [],
              });
              await u1;
              assert.strictEqual(getUnifiedPayload(), null);

              // 4. refreshSessions + ws_live_event dispatch smoke check.
              const revBefore = getSessionStoreState().wsLiveEventRev;
              dispatchSessionAction({ type: 'ws_live_event' });
              assert.strictEqual(getSessionStoreState().wsLiveEventRev, revBefore + 1);
              assert.strictEqual(await refreshSessions(), true);
              assert.strictEqual(isAbortError(new DOMException('Aborted', 'AbortError')), true);
            },
          );
        },
      );
    });
  } finally {
    resetUnifiedMenuForTest();
    resetAllClientState();
  }
});
