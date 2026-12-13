import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import { makeMockDocument, resetAllClientState, withApiClient, withAppHooks } from './test_env.ts';
import {
  acceptCatalogResponseRev,
  acceptFleetResponseRev,
  acceptSnapshotResponseRev,
  beginSnapshotSession,
  type CatalogSessionDelta,
  getCatalogRevResetGen,
  getCatalogRevSnapshot,
  handleCatalogChangedPush,
  parseCatalogRev,
  resetCatalogRevs,
  shouldAcceptCatalogRev,
} from '@rs/catalog_rev';
import { applySessionCatalog } from '@rs/sessions';
import {
  getUnifiedPayload,
  invalidateUnifiedRefresh,
  refreshUnifiedSessions,
  resetUnifiedMenuForTest,
} from '@rs/unified_menu';
import { parseFleetSessionsPayload } from '@rs/unified_menu_logic';
import { appHooks, state } from '@rs/state';
import { handleWsMessage } from '@rs/ws_messages';

Deno.test('catalog_rev: monotonic accept/drop rules and legacy 0 compatibility', () => {
  resetCatalogRevs();
  assertStrictEqual(parseCatalogRev(undefined), 0);
  assertStrictEqual(parseCatalogRev(-5), 0);
  assertStrictEqual(parseCatalogRev(12.9), 12);
  assert(shouldAcceptCatalogRev(0, 10));
  assert(shouldAcceptCatalogRev(10, 10));
  assert(!shouldAcceptCatalogRev(9, 10));

  assert(acceptCatalogResponseRev(5));
  assert(!acceptCatalogResponseRev(4));
  assert(acceptCatalogResponseRev(5));
  assert(acceptCatalogResponseRev(8));
  assertStrictEqual(getCatalogRevSnapshot().appliedCatalogRev, 8);

  assert(acceptFleetResponseRev(7));
  assert(!acceptFleetResponseRev(6));
  assert(acceptFleetResponseRev(9));
  assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 9);

  beginSnapshotSession('s1');
  assert(acceptSnapshotResponseRev('s1', 10));
  assert(!acceptSnapshotResponseRev('s1', 9));
  assert(acceptSnapshotResponseRev('s1', 10));
  // Switching session resets snapshot rev floor.
  beginSnapshotSession('s2');
  assert(acceptSnapshotResponseRev('s2', 3));
  assertStrictEqual(getCatalogRevSnapshot().appliedSnapshotRev, 3);

  // Reconnect reset clears all watermarks so server restart (rev=1) is accepted.
  resetCatalogRevs();
  assert(acceptCatalogResponseRev(1));
  assert(acceptFleetResponseRev(1));
  assert(acceptSnapshotResponseRev('s1', 1));
});

Deno.test('catalog_rev: applySessionCatalog drops stale catalog_rev responses', () => {
  makeMockDocument();
  resetAllClientState();
  resetUnifiedMenuForTest();

  const appliedNew = applySessionCatalog(
    {
      catalog_rev: 12,
      sessions: [{
        session_id: 's-new',
        title: 'Fresh',
        updated_at: 200,
        live_state: 'live_local',
      }],
      active_turns: [],
    },
    'claude',
  );
  assert(appliedNew);
  assertDeepEqual(state.sessions.map((s) => s.sessionId), ['s-new']);

  const appliedStale = applySessionCatalog(
    {
      catalog_rev: 11,
      sessions: [{ session_id: 's-old', title: 'Stale', updated_at: 100 }],
      active_turns: [],
    },
    'claude',
  );
  assert(!appliedStale);
  assertDeepEqual(state.sessions.map((s) => s.sessionId), ['s-new']);

  // Legacy response without catalog_rev is still accepted.
  const appliedLegacy = applySessionCatalog(
    {
      sessions: [{ session_id: 's-legacy', title: 'Legacy', updated_at: 300 }],
      active_turns: [],
    },
    'claude',
  );
  assert(appliedLegacy);
  assertDeepEqual(state.sessions.map((s) => s.sessionId), ['s-legacy']);
});

Deno.test('catalog_rev: parseFleetSessionsPayload extracts additive catalog_rev', () => {
  const parsed = parseFleetSessionsPayload({
    self_host_id: 'h1',
    self_host_name: 'bazzite',
    catalog_rev: 27,
    hosts: [],
    agents: [],
    sessions: [],
    errors: [],
  });
  assert(parsed !== null);
  assertStrictEqual(parsed.catalog_rev, 27);
});

Deno.test('catalog_rev: handleCatalogChangedPush deduplicates stale pushes and applies deltas', () => {
  resetCatalogRevs();
  const upserts: Array<{ sid: string; liveState?: string | null }> = [];
  const metaPatches: CatalogSessionDelta[] = [];
  let refreshCount = 0;
  let activeTurnSyncs = 0;
  let attentionSyncs = 0;

  const cb = {
    activeAgentId: 'claude',
    upsertLocalSession: (sid: string, patch: { liveState?: string | null }) => {
      upserts.push({ sid, liveState: patch.liveState });
    },
    patchLocalMeta: (delta: CatalogSessionDelta) => {
      metaPatches.push(delta);
    },
    refreshSessions: () => {
      refreshCount += 1;
    },
    syncActiveTurns: () => {
      activeTurnSyncs += 1;
    },
    refreshAttentionInbox: () => {
      attentionSyncs += 1;
    },
  };

  // Fresh session_created push applies optimistic local upsert and schedules refresh.
  const d1 = handleCatalogChangedPush(
    {
      action: 'session_catalog_changed',
      rev: 10,
      reason: 'session_created',
      agentId: 'claude',
      sessionId: 's-fresh',
      session: { session_id: 's-fresh', cwd: '/repo', updated_at: 1000, live_state: 'live_local' },
    },
    cb,
  );
  assert(!d1.stale);
  assertDeepEqual(upserts, [{ sid: 's-fresh', liveState: 'live_local' }]);
  assertStrictEqual(refreshCount, 1);
  assertStrictEqual(activeTurnSyncs, 0);

  // Older/duplicate push (rev <= 10) is ignored completely.
  const dStale = handleCatalogChangedPush(
    {
      action: 'session_catalog_changed',
      rev: 9,
      reason: 'session_created',
      agentId: 'claude',
      sessionId: 's-older',
      session: { session_id: 's-older', live_state: 'live_local' },
    },
    cb,
  );
  assert(dStale.stale);
  assertStrictEqual(upserts.length, 1);
  assertStrictEqual(refreshCount, 1);

  // Local meta_updated push patches meta immediately; already-applied catalog rev skips refresh.
  acceptCatalogResponseRev(15);
  acceptFleetResponseRev(15);
  const dMeta = handleCatalogChangedPush(
    {
      action: 'session_catalog_changed',
      rev: 15,
      reason: 'meta_updated',
      sessionId: 's-fresh',
      session: { session_id: 's-fresh', pinned: true, archived: false },
    },
    cb,
  );
  assert(!dMeta.stale);
  assertStrictEqual(metaPatches.length, 1);
  assertStrictEqual(metaPatches[0]?.pinned, true);
  assertStrictEqual(refreshCount, 1);

  // Turn lifecycle push triggers active turns + attention sync as well as catalog refresh.
  const dTurn = handleCatalogChangedPush(
    {
      action: 'session_catalog_changed',
      rev: 16,
      reason: 'turn_started',
      agentId: 'claude',
      sessionId: 's-fresh',
    },
    cb,
  );
  assert(!dTurn.stale);
  assertStrictEqual(refreshCount, 2);
  assertStrictEqual(activeTurnSyncs, 1);
  assertStrictEqual(attentionSyncs, 1);
});

Deno.test('catalog_rev: ws_messages routes session_catalog_changed phone_action', () => {
  makeMockDocument();
  resetAllClientState();
  resetUnifiedMenuForTest();
  state.activeAgentId = 'claude';

  let attentionRefreshes = 0;
  const origAttention = appHooks.refreshAttentionInbox;
  appHooks.refreshAttentionInbox = () => {
    attentionRefreshes += 1;
  };
  try {
    handleWsMessage(
      JSON.stringify({
        jsonrpc: '2.0',
        method: 'redstart/phone_action',
        params: {
          action: 'session_catalog_changed',
          rev: 20,
          reason: 'meta_updated',
          sessionId: 's-meta',
          session: {
            session_id: 's-meta',
            title: 'Pinned Session',
            pinned: true,
            archived: false,
            updated_at: 500,
          },
        },
      }),
    );
    assertStrictEqual(state.meta['s-meta']?.pinned, true);
    assertStrictEqual(state.meta['s-meta']?.title, 'Pinned Session');
    assertStrictEqual(attentionRefreshes, 0);
  } finally {
    appHooks.refreshAttentionInbox = origAttention;
  }
});

Deno.test('catalog_rev: resetGen fences pre-reset responses across reconnects and restarts', () => {
  resetCatalogRevs();
  const gen1 = getCatalogRevResetGen();
  assert(acceptCatalogResponseRev(40, gen1));
  assert(acceptFleetResponseRev(40, gen1));
  assert(acceptSnapshotResponseRev('s1', 40, gen1));

  // Reconnect/restart bumps resetGen and clears all watermarks.
  resetCatalogRevs();
  const gen2 = getCatalogRevResetGen();
  assert(gen2 > gen1);

  // Late pre-reset responses carrying gen1 must be rejected without poisoning gen2.
  assert(!acceptCatalogResponseRev(99, gen1));
  assert(!acceptFleetResponseRev(99, gen1));
  assert(!acceptSnapshotResponseRev('s1', 99, gen1));
  assertStrictEqual(getCatalogRevSnapshot().appliedCatalogRev, 0);
  assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 0);
  assertStrictEqual(getCatalogRevSnapshot().appliedSnapshotRev, 0);

  // Post-restart rev=1 with current gen2 is accepted cleanly.
  assert(acceptCatalogResponseRev(1, gen2));
  assert(acceptFleetResponseRev(1, gen2));
  assert(acceptSnapshotResponseRev('s1', 1, gen2));
});

Deno.test('catalog_rev: in-flight refreshUnifiedSessions cannot poison appliedFleetCatalogRev after reconnect/restart', async () => {
  makeMockDocument();
  resetAllClientState();
  resetUnifiedMenuForTest();

  const makeFleetPayload = (catalogRev: number, title: string) => ({
    self_host_id: 'h1',
    self_host_name: 'bazzite',
    catalog_rev: catalogRev,
    hosts: [],
    agents: [{ id: 'claude', label: 'Claude' }],
    sessions: [{
      host_id: 'h1',
      host_name: 'bazzite',
      host_web_url: 'https://bazzite.ts.net',
      host_ws_url: 'wss://bazzite.ts.net/acp',
      is_self: true,
      agent_id: 'claude',
      agent_label: 'Claude',
      session_id: `s-${catalogRev}`,
      title,
      updated_at: 1_700_000_000 + catalogRev,
      pinned: false,
      archived: false,
      live_state: 'live_local',
    }],
    errors: [],
  });

  const ws1 = { readyState: 1 } as unknown as WebSocket;
  const ws2 = { readyState: 1 } as unknown as WebSocket;
  state.ws = ws1;

  const preRestartGate = Promise.withResolvers<unknown>();
  const postRestartGate = Promise.withResolvers<unknown>();
  let fetchCalls = 0;

  await withAppHooks({ renderSessions: () => {} }, async () => {
    await withApiClient({
      get: <T>() => {
        fetchCalls += 1;
        return (fetchCalls === 1 ? preRestartGate.promise : postRestartGate.promise) as Promise<T>;
      },
    }, async () => {
      // 1. Pre-reconnect fetch starts against server at rev=40.
      const pStale = refreshUnifiedSessions();
      assertStrictEqual(fetchCalls, 1);

      // 2. Reconnect / server restart resets catalog revs & switches WS before pStale settles.
      resetCatalogRevs();
      invalidateUnifiedRefresh();
      state.ws = ws2;

      // 3. Stale pre-restart response resolves with rev=40 during handshake: must be dropped.
      preRestartGate.resolve(makeFleetPayload(40, 'Stale Pre-Restart'));
      await pStale;
      assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 0);
      assertStrictEqual(getUnifiedPayload(), null);

      // 4. Post-restart refresh starts a fresh fetch (no coalescing onto pStale) and accepts rev=1.
      const pFresh = refreshUnifiedSessions();
      assertStrictEqual(fetchCalls, 2);
      postRestartGate.resolve(makeFleetPayload(1, 'Fresh Post-Restart'));
      await pFresh;
      assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 1);
      assertStrictEqual(getUnifiedPayload()?.catalog_rev, 1);
      assertStrictEqual(getUnifiedPayload()?.sessions[0]?.title, 'Fresh Post-Restart');
    });
  });

  // 5. Even if a caller calls resetCatalogRevs() directly without invalidateUnifiedRefresh(),
  // resetGen still blocks coalescing and drops the pre-reset response.
  resetUnifiedMenuForTest();
  state.ws = ws1;
  const gateA = Promise.withResolvers<unknown>();
  const gateB = Promise.withResolvers<unknown>();
  fetchCalls = 0;
  await withAppHooks({ renderSessions: () => {} }, async () => {
    await withApiClient({
      get: <T>() => {
        fetchCalls += 1;
        return (fetchCalls === 1 ? gateA.promise : gateB.promise) as Promise<T>;
      },
    }, async () => {
      const pA = refreshUnifiedSessions();
      assertStrictEqual(fetchCalls, 1);
      resetCatalogRevs();
      const pB = refreshUnifiedSessions();
      assertStrictEqual(fetchCalls, 2);
      gateA.resolve(makeFleetPayload(50, 'Old Epoch'));
      await pA;
      assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 0);
      gateB.resolve(makeFleetPayload(1, 'New Epoch'));
      await pB;
      assertStrictEqual(getCatalogRevSnapshot().appliedFleetCatalogRev, 1);
      assertStrictEqual(getUnifiedPayload()?.sessions[0]?.title, 'New Epoch');
    });
  });
});
