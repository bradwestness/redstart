/// <reference lib="deno.ns" />
import { apiGet, rpcCall } from '@rs/api';
import { EffectSlotManager, isAbortError, KeyedFifoQueue } from '@rs/effect_slots';
import { setSessionActiveTurn, syncActiveTurns } from '@rs/plan';
import { dispatchSessionAction, getSessionStoreState } from '@rs/session_store';
import { refreshSessions, resetSessionsUiForTest } from '@rs/sessions';
import { state } from '@rs/state';
import { createStore } from '@rs/store';
import { refreshUnifiedSessions, resetUnifiedMenuForTest } from '@rs/unified_menu';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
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

Deno.test('EffectSlotManager audit regressions: runCoalesced sync throws, runLatestAwaitScope ABA & re-entrant abort, mixed slot modes', async () => {
  const mgr = new EffectSlotManager();

  // 1. Two consecutive synchronous throws in runCoalesced must NOT wedge the slot.
  let errCount = 0;
  for (let i = 0; i < 2; i++) {
    try {
      await mgr.runCoalesced('snap', () => {
        throw new Error(`sync-${i}`);
      });
    } catch {
      errCount += 1;
    }
  }
  assert.strictEqual(errCount, 2);
  assert.strictEqual(mgr.isInFlight('snap'), false);

  let ranAfterSyncThrows = false;
  await mgr.runCoalesced('snap', async () => {
    ranAfterSyncThrows = true;
    await Promise.resolve();
  });
  assert.strictEqual(ranAfterSyncThrows, true);

  // 2. Re-entrant supersession during abort listener in runLatestAwaitScope must NOT self-deadlock.
  const g1 = Promise.withResolvers<string>();
  const g2 = Promise.withResolvers<string>();
  const g3 = Promise.withResolvers<string>();
  let p3!: Promise<string>;
  const p1 = mgr.runLatestAwaitScope('cat', 'S', 'fallback', async (ctx) => {
    ctx.signal.addEventListener('abort', () => {
      p3 = mgr.runLatestAwaitScope('cat', 'S', 'fallback', async () => await g3.promise);
    });
    return await g1.promise;
  });
  const p2 = mgr.runLatestAwaitScope('cat', 'S', 'fallback', async () => await g2.promise);
  g3.resolve('from-3');
  g1.resolve('from-1');
  g2.resolve('from-2');
  assert.deepStrictEqual(await Promise.all([p1, p2, p3]), ['from-3', 'from-3', 'from-3']);

  // 3. ABA stale-scope chaining (S -> OTHER -> S) and cancel -> S must return fallback, not chain to R3.
  const a1 = Promise.withResolvers<string>();
  const a2 = Promise.withResolvers<string>();
  const a3 = Promise.withResolvers<string>();
  const r1 = mgr.runLatestAwaitScope('aba', 'S', 'fallback', async () => await a1.promise);
  const r2 = mgr.runLatestAwaitScope('aba', 'OTHER', 'fallback', async () => await a2.promise);
  const r3 = mgr.runLatestAwaitScope('aba', 'S', 'fallback', async () => await a3.promise);
  a1.resolve('late-1');
  a2.resolve('late-2');
  assert.strictEqual(await r1, 'fallback');
  assert.strictEqual(await r2, 'fallback');
  a3.resolve('fresh-3');
  assert.strictEqual(await r3, 'fresh-3');

  const c1 = Promise.withResolvers<string>();
  const c2 = Promise.withResolvers<string>();
  const rc1 = mgr.runLatestAwaitScope('canc', 'S', 'fallback', async () => await c1.promise);
  mgr.cancel('canc');
  const rc2 = mgr.runLatestAwaitScope('canc', 'S', 'fallback', async () => await c2.promise);
  c1.resolve('late-c1');
  assert.strictEqual(await rc1, 'fallback');
  c2.resolve('fresh-c2');
  assert.strictEqual(await rc2, 'fresh-c2');

  // 4. Mixing runCoalesced and runLatest on the same slot drops queued coalesced rerun & aborts cleanly.
  const m1 = Promise.withResolvers<void>();
  const m3 = Promise.withResolvers<string>();
  let droppedCoalescedRan = false;
  let m3Signal!: AbortSignal;
  const mc1 = mgr.runCoalesced('mix', async () => {
    await m1.promise;
  });
  void mgr.runCoalesced('mix', () => {
    droppedCoalescedRan = true;
    return Promise.resolve();
  });
  const ml3 = mgr.runLatest('mix', async (ctx) => {
    m3Signal = ctx.signal;
    return await m3.promise;
  });
  m1.resolve();
  await mc1;
  assert.strictEqual(droppedCoalescedRan, false);
  assert.strictEqual(m3Signal.aborted, false);
  m3.resolve('ok');
  assert.strictEqual(await ml3, 'ok');
});

Deno.test('createStore & KeyedFifoQueue audit regressions: reset drains queue, rejects nested reset, resyncs slice, and wakes hung FIFO tasks', async () => {
  const store = createStore<
    { n: number; tag: string },
    { type: 'inc' } | { type: 'tag'; v: string }
  >(
    () => ({ n: 0, tag: 'init' }),
    (prev, action) =>
      action.type === 'inc' ? { ...prev, n: prev.n + 1 } : { ...prev, tag: action.v },
  );

  // 1. reset({ notify: true }) drains actions dispatched synchronously by subscribers.
  store.dispatch({ type: 'inc' });
  const unsubDrain = store.subscribe((next) => {
    if (next.n === 0 && next.tag === 'init') {
      store.dispatch({ type: 'tag', v: 'after-reset' });
    }
  });
  store.reset({ notify: true });
  assert.deepStrictEqual(store.getState(), { n: 0, tag: 'after-reset' });
  unsubDrain();

  // 2. Nested reset() inside notification throws cleanly without corrupting store.
  let nestedThrew = false;
  const unsubNested = store.subscribe(() => {
    try {
      store.reset({ notify: true });
    } catch {
      nestedThrew = true;
    }
  });
  store.dispatch({ type: 'inc' });
  assert.strictEqual(nestedThrew, true);
  unsubNested();

  // 3. subscribeSlice resyncs across silent reset() (no dropped transition or spurious fire).
  store.reset();
  const sliceEvents: Array<[string, string]> = [];
  const unsubSlice = store.subscribeSlice(
    (s) => s.tag,
    (next, prev) => sliceEvents.push([prev, next]),
  );
  store.dispatch({ type: 'tag', v: 'v2' });
  assert.deepStrictEqual(sliceEvents, [['init', 'v2']]);
  store.reset(); // silent reset back to tag='init'
  store.dispatch({ type: 'inc' }); // unrelated change must NOT spuriously fire tag slice
  assert.deepStrictEqual(sliceEvents, [['init', 'v2']]);
  store.dispatch({ type: 'tag', v: 'v2' }); // 'init' -> 'v2' MUST fire!
  assert.deepStrictEqual(sliceEvents, [['init', 'v2'], ['init', 'v2']]);
  unsubSlice();

  // 4. KeyedFifoQueue.reset() immediately settles queued tasks parked behind a hung predecessor.
  const fifo = new KeyedFifoQueue();
  const neverSettles = new Promise<string>(() => {});
  void fifo.enqueue('H', () => neverSettles, () => 'stale');
  const queued = fifo.enqueue('H', () => Promise.resolve('ran'), () => 'stale-on-reset');
  fifo.reset();
  assert.strictEqual(await queued, 'stale-on-reset');
});

Deno.test('api, session_store, plan, and sessions audit regressions', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  resetSessionsUiForTest();
  resetUnifiedMenuForTest();

  try {
    // 1. session_store unified_payload_patched keeps unifiedFetchStatus consistent.
    const samplePayload = {
      self_host_id: 'h1',
      self_host_name: 'box',
      hosts: [],
      agents: [],
      sessions: [],
      errors: [],
      has_multiple_hosts: false,
      host_count: 1,
      reachable_hosts: 1,
      catalog_rev: 1,
    };
    dispatchSessionAction({
      type: 'unified_payload_loaded',
      payload: samplePayload,
      turnsRev: 3,
      syncedRev: 2,
    });
    assert.strictEqual(getSessionStoreState().unifiedFetchStatus, 'ready');
    dispatchSessionAction({ type: 'unified_payload_patched', payload: null });
    assert.strictEqual(getSessionStoreState().unifiedFetchStatus, 'idle');
    assert.strictEqual(getSessionStoreState().unifiedPayloadTurnsRev, 0);
    dispatchSessionAction({ type: 'unified_fetch_started' });
    assert.strictEqual(getSessionStoreState().unifiedFetchStatus, 'loading');

    // 2. apiGet rethrows AbortError when signal aborts while reading non-OK body, and rpcCall cleans up on sync send throw.
    const ctrl = new AbortController();
    const fakeFetch = (() =>
      Promise.resolve({
        ok: false,
        status: 500,
        text: () => {
          ctrl.abort();
          return Promise.reject(new DOMException('Aborted', 'AbortError'));
        },
      } as unknown as Response)) as typeof fetch;

    await withBrowserEnv({
      document: makeMockDocument({}),
      fetch: fakeFetch,
      WebSocket: OpenMockWs,
    }, async () => {
      let caughtErr: unknown = null;
      try {
        await apiGet('/api/fail', { signal: ctrl.signal });
      } catch (err) {
        caughtErr = err;
      }
      assert.strictEqual(isAbortError(caughtErr), true);

      const throwingWs = new OpenMockWs();
      throwingWs.send = () => {
        throw new Error('socket send exploded');
      };
      state.ws = throwingWs as unknown as WebSocket;
      state.pendingRpc.clear();
      let rpcErr: unknown = null;
      try {
        await rpcCall('session/test', {});
      } catch (err) {
        rpcErr = err;
      }
      assert.ok(rpcErr instanceof Error);
      assert.strictEqual(state.pendingRpc.size, 0);

      // 3. syncActiveTurns catch does NOT re-arm activeTurnsTimer when aborted by a newer call.
      state.ws = new WebSocket('ws://test');
      state.activeAgentId = 'agy';
      state.activeTurns.clear();
      if (state.activeTurnsTimer !== null) {
        clearTimeout(state.activeTurnsTimer);
        state.activeTurnsTimer = null;
      }
      setSessionActiveTurn('S1', 'Working…', 'agy');
      if (state.activeTurnsTimer !== null) {
        clearTimeout(state.activeTurnsTimer);
        state.activeTurnsTimer = null;
      }
      const turnGates: Array<PromiseWithResolvers<unknown>> = [];
      await withAppHooks(
        {
          renderSessions: () => {},
          syncTabStatus: () => {},
          updateAgentChipActivity: () => {},
        },
        async () => {
          await withApiClient(
            {
              get: <T>(_path: string, opts?: { signal?: AbortSignal }) => {
                const g = Promise.withResolvers<unknown>();
                opts?.signal?.addEventListener('abort', () => {
                  g.reject(new DOMException('Aborted', 'AbortError'));
                });
                turnGates.push(g);
                return g.promise as Promise<T>;
              },
            },
            async () => {
              const t1 = syncActiveTurns();
              const t2 = syncActiveTurns();
              await t1;
              assert.strictEqual(
                state.activeTurnsTimer,
                null,
                'aborted syncActiveTurns must not arm activeTurnsTimer while newer fetch is in flight',
              );
              turnGates[1]!.resolve([]);
              await t2;
            },
          );
        },
      );

      // 4. Overlapping refreshSessions(false) preserves latched forceUnified=true from refreshSessions(true).
      const sessGates: Array<PromiseWithResolvers<unknown>> = [];
      let fleetFetchCount = 0;
      const fleetGates: Array<PromiseWithResolvers<unknown>> = [];
      await withAppHooks(
        { renderSessions: () => {}, syncTabStatus: () => {} },
        async () => {
          await withApiClient(
            {
              get: <T>(path: string, opts?: { signal?: AbortSignal }) => {
                const g = Promise.withResolvers<unknown>();
                if (path.includes('/api/fleet/sessions')) {
                  fleetFetchCount += 1;
                  fleetGates.push(g);
                } else if (path.includes('/api/sessions')) {
                  opts?.signal?.addEventListener('abort', () => {
                    g.reject(new DOMException('Aborted', 'AbortError'));
                  });
                  sessGates.push(g);
                } else {
                  g.resolve({ worktrees: [] });
                }
                return g.promise as Promise<T>;
              },
            },
            async () => {
              // Start an in-flight fleet fetch first.
              const u0 = refreshUnifiedSessions();
              assert.strictEqual(fleetFetchCount, 1);
              const rForce = refreshSessions(true);
              const rNormal = refreshSessions(false);
              sessGates[1]!.resolve({ sessions: [] });
              await Promise.all([rForce, rNormal]);
              await flushAsync();
              assert.strictEqual(
                fleetFetchCount,
                2,
                'same-scope refreshSessions(false) must preserve pending forceUnified=true',
              );
              fleetGates[0]!.resolve(samplePayload);
              fleetGates[1]!.resolve(samplePayload);
              await u0;
            },
          );
        },
      );
    });
  } finally {
    if (state.activeTurnsTimer !== null) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    resetSessionsUiForTest();
    resetUnifiedMenuForTest();
    resetAllClientState();
  }
});
