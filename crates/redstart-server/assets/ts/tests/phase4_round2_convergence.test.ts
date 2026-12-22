/// <reference lib="deno.ns" />
import { clearSessionActiveTurn, setSessionActiveTurn, syncActiveTurns } from '@rs/plan';
import { refreshSessions, resetSessionsUiForTest } from '@rs/sessions';
import { mergeStreamingTextOverlap } from '@rs/snapshot_merge';
import { state } from '@rs/state';
import {
  refreshUnifiedSessions,
  renderUnifiedSessionsInto,
  resetUnifiedMenuForTest,
  setUnifiedFilterTab,
} from '@rs/unified_menu';
import { connectAgent, handleWsClosed } from '@rs/ws';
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

class MockWs {
  static readonly OPEN = 1;
  static readonly CLOSED = 3;
  static instances: MockWs[] = [];
  readyState = 1;
  onopen: (() => void | Promise<void>) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  constructor(_url?: string) {
    MockWs.instances.push(this);
  }
  send(_data?: string): void {}
  close(): void {
    this.readyState = 3;
  }
}

function makeFleetPayload(
  sessions: Array<{
    session_id: string;
    title: string;
    active_turn?: { agent_id: string; session_id: string; label: string } | null;
    live_state?: string | null;
  }>,
) {
  return {
    self_host_id: 'h-self',
    self_host_name: 'mac',
    host_count: 1,
    reachable_hosts: 1,
    has_multiple_hosts: false,
    hosts: [{ host_id: 'h-self', host_name: 'mac', is_self: true, reachable: true }],
    agents: [{ id: 'omp', label: 'Oh My Pi' }],
    sessions: sessions.map((s) => ({
      host_id: 'h-self',
      host_name: 'mac',
      host_web_url: '',
      host_ws_url: '',
      is_self: true,
      agent_id: 'omp',
      agent_label: 'Oh My Pi',
      session_id: s.session_id,
      title: s.title,
      cwd: '/repo',
      updated_at: 1_700_005_000,
      pinned: false,
      archived: false,
      active_turn: s.active_turn ?? null,
      live_state: s.live_state ?? null,
    })),
    errors: [],
  };
}

Deno.test('P4R2-1: mergeStreamingTextOverlap preserves short repeated tokens while deduplicating multi-chunk replays', () => {
  // Closing markdown code fence must append instead of being swallowed by opening "```ts".
  assert.strictEqual(
    mergeStreamingTextOverlap('```ts\nconst x = 1;\n', '```', ['```']),
    '```ts\nconst x = 1;\n```',
  );
  // Ordinary short tokens occurring earlier in base must NOT be dropped.
  assert.strictEqual(
    mergeStreamingTextOverlap('Check the file foo.ts in the repo', ' the ', [' the ']),
    'Check the file foo.ts in the repo the ',
  );
  assert.strictEqual(
    mergeStreamingTextOverlap('Inspect foo.ts before editing bar.ts and ', 'foo.ts', ['foo.ts']),
    'Inspect foo.ts before editing bar.ts and foo.ts',
  );
  // Single-chunk >=24-char mid-stream token is NOT dropped.
  assert.strictEqual(
    mergeStreamingTextOverlap(
      'Alpha 123456789012345678901234 Omega ',
      '123456789012345678901234',
      ['123456789012345678901234'],
    ),
    'Alpha 123456789012345678901234 Omega 123456789012345678901234',
  );
  // Multi-chunk >=24-char prefix and mid-stream duplicates ARE deduplicated.
  assert.strictEqual(
    mergeStreamingTextOverlap(
      'This is a long prefix duplicate sentence followed by more text.',
      'This is a long prefix duplicate',
      ['This is a long ', 'prefix duplicate'],
    ),
    'This is a long prefix duplicate sentence followed by more text.',
  );
  assert.strictEqual(
    mergeStreamingTextOverlap(
      'Start: this is a long mid-stream duplicate replay segment: end.',
      'this is a long mid-stream duplicate',
      ['this is a long ', 'mid-stream duplicate'],
    ),
    'Start: this is a long mid-stream duplicate replay segment: end.',
  );
});

Deno.test('P4R2-2: overlayLocalLiveState preserves fleet active turns before sync and on fresher payloads, clears on Stop or newer sync', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  let fleetResp = makeFleetPayload([
    {
      session_id: 's-running',
      title: 'Running Session',
      active_turn: { agent_id: 'omp', session_id: 's-running', label: 'Working…' },
      live_state: 'active_turn',
    },
    {
      session_id: 's-other',
      title: 'Other Running',
      active_turn: { agent_id: 'omp', session_id: 's-other', label: 'Thinking…' },
      live_state: 'active_turn',
    },
  ]);
  let activeTurnsResp: unknown[] = [];

  await withBrowserEnv({ document: doc, WebSocket: MockWs }, async () => {
    await withAppHooks(
      {
        renderSessions: () => {},
        updateAgentChipActivity: () => {},
        syncTabStatus: () => {},
        sessionRecencyScore: (s) => (typeof s.updated_at === 'number' ? s.updated_at * 1000 : 0),
      },
      async () => {
        await withApiClient(
          {
            get: <T>(path: string) => {
              if (path.startsWith('/api/fleet/sessions')) return Promise.resolve(fleetResp as T);
              if (path.startsWith('/api/active-turns')) {
                return Promise.resolve(activeTurnsResp as T);
              }
              return Promise.resolve([] as T);
            },
          },
          async () => {
            state.ws = new WebSocket('ws://test');
            state.activeAgentId = 'omp';
            state.agents = [{ id: 'omp', label: 'Oh My Pi' }];
            setUnifiedFilterTab('recent');
            const hasLiveDot = (sid: string): boolean => {
              const row = listEl.children.find((c) => c.dataset?.sessionId === sid);
              return Boolean(row && row.innerHTML.includes('rs-live-dot'));
            };

            // (a) Boot/reconnect before syncActiveTurns() finishes does NOT wipe fleet active turns.
            await refreshUnifiedSessions({ force: true });
            // Even mutating an unrelated session locally before syncActiveTurns must not wipe s-running.
            setSessionActiveTurn('s-unrelated', 'Working…', 'omp');
            clearSessionActiveTurn('s-unrelated');
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(hasLiveDot('s-running'), true);
            assert.strictEqual(hasLiveDot('s-other'), true);

            // (b) Fresher /api/fleet/sessions active turn is NOT wiped by an older idle syncActiveTurns().
            activeTurnsResp = [];
            await syncActiveTurns();
            // After syncActiveTurns() completes, stale fleet live dots clear while rows remain visible in Recent.
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(hasLiveDot('s-running'), false);
            assert.strictEqual(hasLiveDot('s-other'), false);
            assert.strictEqual(listEl.innerHTML.includes('Running Session'), true);

            // Now a fresher fleet payload reports a newly active session while local activeTurns is still idle.
            fleetResp = makeFleetPayload([
              {
                session_id: 's-fresh',
                title: 'Fresh Fleet Turn',
                active_turn: { agent_id: 'omp', session_id: 's-fresh', label: 'Working…' },
                live_state: 'active_turn',
              },
              {
                session_id: 's-peer',
                title: 'Peer Fleet Turn',
                active_turn: { agent_id: 'omp', session_id: 's-peer', label: 'Working…' },
                live_state: 'active_turn',
              },
            ]);
            await refreshUnifiedSessions({ force: true });
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(hasLiveDot('s-fresh'), true);
            assert.strictEqual(hasLiveDot('s-peer'), true);

            // (c1) Stop (clearSessionActiveTurn) immediately clears ONLY the stopped session's live state.
            clearSessionActiveTurn('s-fresh');
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(hasLiveDot('s-fresh'), false);
            assert.strictEqual(hasLiveDot('s-peer'), true);

            // (c2) A newer syncActiveTurns() clears the remaining finished turn's live state immediately.
            activeTurnsResp = [];
            await syncActiveTurns();
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(hasLiveDot('s-peer'), false);

            // Reconnect case: after disconnect/reconnect before new syncActiveTurns, fresh fleet turns are kept.
            handleWsClosed(state.ws);
            state.ws = new WebSocket('ws://test');
            await refreshUnifiedSessions({ force: true });
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.strictEqual(listEl.innerHTML.includes('Fresh Fleet Turn'), true);
            assert.strictEqual(listEl.innerHTML.includes('Peer Fleet Turn'), true);
          },
        );
      },
    );
  });
  resetAllClientState();
});

Deno.test('P4R2-3 & P4R2-4: out-of-order overlapping refreshSessions returns true to both callers and connectAgent closes WS on catch', async () => {
  resetAllClientState();
  resetSessionsUiForTest();
  MockWs.instances = [];
  const connEl = makeMockEl('span', 'rs-conn-status');
  const doc = makeMockDocument({ 'rs-conn-status': connEl });

  const gates = [Promise.withResolvers<unknown>(), Promise.withResolvers<unknown>()];
  let callIdx = 0;

  await withBrowserEnv({ document: doc, WebSocket: MockWs }, async () => {
    await withAppHooks(
      {
        renderSessions: () => {},
        renderTimeline: () => {},
        renderPlanBar: () => {},
        updateJumpLatestBtn: () => {},
        restoreDraft: () => {},
        saveCurrentDraft: () => {},
        saveSessionCache: () => {},
        renderConfigOptions: () => {},
        renderUsagePill: () => {},
        renderSlashPopup: () => {},
        syncComposerActionButton: () => {},
        syncTabStatus: () => {},
        updateAgentChipActivity: () => {},
        refreshAttentionInbox: () => {},
        ttsStop: () => {},
      },
      async () => {
        await withApiClient(
          {
            get: <T>(path: string) => {
              if (path.startsWith('/api/sessions')) {
                const gate = gates[callIdx++];
                return (gate ? gate.promise : Promise.resolve({ sessions: [] })) as Promise<T>;
              }
              return Promise.resolve([] as T);
            },
            rpcCall: <T>(method: string) =>
              method === 'initialize'
                ? Promise.reject(new Error('handshake exploded'))
                : Promise.resolve({} as T),
          },
          async () => {
            // P4R2-3: call #1 starts, call #2 starts and resolves FIRST, then call #1 resolves later.
            state.ws = new WebSocket('ws://test');
            state.activeAgentId = 'agy';
            const p1 = refreshSessions();
            const p2 = refreshSessions();
            gates[1]!.resolve({
              sessions: [{ session_id: 'S2', title: 'Latest' }],
              active_turns: [],
            });
            assert.strictEqual(await p2, true);
            gates[0]!.resolve({
              sessions: [{ session_id: 'S1', title: 'Stale' }],
              active_turns: [],
            });
            assert.strictEqual(await p1, true);
            assert.strictEqual(state.sessions[0]?.sessionId, 'S2');

            // P4R2-4: connectAgent closes OPEN socket in ws.onopen catch block.
            await connectAgent('agy');
            const ws = MockWs.instances[MockWs.instances.length - 1]!;
            assert.strictEqual(ws.readyState, MockWs.OPEN);
            await ws.onopen?.();
            await flushAsync();
            assert.strictEqual(ws.readyState, MockWs.CLOSED);
            assert.ok(connEl.textContent.includes('handshake exploded'));
          },
        );
      },
    );
  });
  resetAllClientState();
});
