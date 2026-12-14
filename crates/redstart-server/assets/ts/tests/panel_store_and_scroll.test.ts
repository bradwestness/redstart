/// <reference lib="deno.ns" />
import {
  cancelPendingChangesPoll,
  pollChangesOnce,
  resetChangesPollForTest,
} from '@rs/changes_poll';
import { refreshInspector, resetInspectorForTest } from '@rs/inspector';
import {
  dispatchPanelAction,
  evaluateTimelineScrollStep,
  getPanelStoreState,
  PANEL_EFFECT_SLOTS,
  panelEffects,
} from '@rs/panel_store';
import {
  checkForServerUpdate,
  checkForServerUpdateInBackground,
  resetServerUpdateForTest,
} from '@rs/server_update';
import { state } from '@rs/state';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('evaluateTimelineScrollStep: pure scroll-pin state machine handles user scroll-up, auto-window, content growth, and bottom re-pin', () => {
  // 1. Explicit user scroll-up even inside auto-scroll window unpins cleanly.
  const d1 = evaluateTimelineScrollStep(
    { trackTop: 1000, trackHeight: 1500, userUp: true },
    {
      curTop: 700,
      curHeight: 1500,
      clientHeight: 500,
      isPinnedToBottom: true,
      autoScrollingUntil: 5000,
      nowMs: 4900,
    },
  );
  assert.strictEqual(d1.nextPinned, false);
  assert.strictEqual(d1.clearAutoWindow, true);
  assert.strictEqual(d1.clearPendingRaf, true);
  assert.strictEqual(d1.notifyJumpLatest, true);
  assert.deepStrictEqual(d1.nextScroll, { trackTop: 700, trackHeight: 1500, userUp: false });

  // 2. Non-user scroll during auto-scroll window keeps pinned and updates tracking.
  const d2 = evaluateTimelineScrollStep(
    { trackTop: 900, trackHeight: 1400, userUp: false },
    {
      curTop: 850,
      curHeight: 1500,
      clientHeight: 500,
      isPinnedToBottom: true,
      autoScrollingUntil: 5000,
      nowMs: 4900,
    },
  );
  assert.strictEqual(d2.nextPinned, true);
  assert.strictEqual(d2.notifyJumpLatest, false);
  assert.strictEqual(d2.repinBottom, false);
  assert.deepStrictEqual(d2.nextScroll, { trackTop: 850, trackHeight: 1500, userUp: false });

  // 3. Content growth while pinned requests programmatic repin without unpinning.
  const d3 = evaluateTimelineScrollStep(
    { trackTop: 1000, trackHeight: 1500, userUp: false },
    {
      curTop: 1000,
      curHeight: 1800,
      clientHeight: 500,
      isPinnedToBottom: true,
      autoScrollingUntil: 0,
      nowMs: 5000,
    },
  );
  assert.strictEqual(d3.nextPinned, true);
  assert.strictEqual(d3.repinBottom, true);
  assert.strictEqual(d3.notifyJumpLatest, false);

  // 4. Scrolling back within 48px of bottom re-pins and clears unseen count.
  const d4 = evaluateTimelineScrollStep(
    { trackTop: 600, trackHeight: 1500, userUp: true },
    {
      curTop: 960,
      curHeight: 1500,
      clientHeight: 500,
      isPinnedToBottom: false,
      autoScrollingUntil: 0,
      nowMs: 5000,
    },
  );
  assert.strictEqual(d4.nextPinned, true);
  assert.strictEqual(d4.clearUnseen, true);
  assert.strictEqual(d4.notifyJumpLatest, true);
  assert.deepStrictEqual(d4.nextScroll, { trackTop: 960, trackHeight: 1500, userUp: false });

  // 5. Reaching near bottom inside auto-scroll window clears stale userUp so subsequent growth stays pinned.
  const d5 = evaluateTimelineScrollStep(
    { trackTop: 600, trackHeight: 1500, userUp: true },
    {
      curTop: 1000,
      curHeight: 1500,
      clientHeight: 500,
      isPinnedToBottom: true,
      autoScrollingUntil: 6000,
      nowMs: 5100,
    },
  );
  assert.strictEqual(d5.nextPinned, true);
  assert.strictEqual(d5.nextScroll.userUp, false);
});

Deno.test('server_update restart poller: cancellation during res.json() body read never triggers reload', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  resetServerUpdateForTest();
  const realSetTimeout = globalThis.setTimeout;
  const scheduled: Array<() => void> = [];
  let reloadCount = 0;
  let capturedSignal: AbortSignal | undefined;
  const jsonGate = Promise.withResolvers<Record<string, unknown>>();
  const { waitForServerRestartAndReload } = await import('@rs/server_update');

  try {
    await withBrowserEnv(
      {
        document: makeMockDocument({}),
        location: {
          reload: () => {
            reloadCount += 1;
          },
        },
        setTimeout: ((fn: () => void) => {
          scheduled.push(fn);
          return scheduled.length as unknown as ReturnType<typeof setTimeout>;
        }) as typeof setTimeout,
        clearTimeout: (() => {}) as typeof clearTimeout,
        fetch: (_input: RequestInfo | URL, init?: RequestInit) => {
          capturedSignal = init?.signal ?? undefined;
          return Promise.resolve({
            ok: true,
            status: 200,
            json: () => jsonGate.promise,
          } as unknown as Response);
        },
      },
      async () => {
        waitForServerRestartAndReload('0.7.0', '0.8.0');
        assert.strictEqual(scheduled.length, 1);
        scheduled[0]!();
        await new Promise((r) => realSetTimeout(r, 0));
        assert.ok(capturedSignal);
        assert.strictEqual(capturedSignal?.aborted, false);

        // Superseding reset cancels the restart poller while res.json() is suspended.
        resetServerUpdateForTest();
        assert.strictEqual(capturedSignal?.aborted, true);

        // Even if res.json() resolves with the new version afterward, reload must NOT fire.
        jsonGate.resolve({ server_version: '0.8.0' });
        await new Promise((r) => realSetTimeout(r, 0));
        assert.strictEqual(reloadCount, 0);
      },
    );
  } finally {
    resetServerUpdateForTest();
    resetAllClientState();
  }
});

Deno.test('panel_store & panelEffects: inspector /workspace/files, changes_poll, and server_update bg check abort cleanly on supersession', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo-a' });
  resetInspectorForTest();
  resetChangesPollForTest();
  resetServerUpdateForTest();

  const shell = makeMockEl('div', 'rs-shell');
  shell.className = 'rs-shell';
  const body = makeMockEl('div', 'rs-inspector-body');
  const changesPanel = makeMockEl('div', 'rs-inspector-panel-changes');
  changesPanel.className = 'rs-inspector-panel';
  changesPanel.dataset.panel = 'changes';
  body.appendChild(changesPanel);
  const doc = makeMockDocument(
    {
      'rs-shell': shell,
      'rs-inspector-body': body,
      'rs-inspector-panel-changes': changesPanel,
    },
    shell,
  );
  doc.body.appendChild(shell);

  try {
    await withBrowserEnv({ document: doc, innerWidth: 1400 }, async () => {
      await withAppHooks(
        {
          syncActiveNudge: () => {},
          evaluateNudgesSoon: () => {},
        },
        async () => {
          // 1. Rapid refreshInspector across CWD switch aborts first /workspace/files AbortSignal.
          const fileSignals: AbortSignal[] = [];
          const fileGates: Array<PromiseWithResolvers<unknown>> = [];
          await withApiClient(
            {
              get: <T>(path: string, opts?: { signal?: AbortSignal }) => {
                if (path.startsWith('/workspace/files')) {
                  if (opts?.signal) fileSignals.push(opts.signal);
                  const gate = Promise.withResolvers<unknown>();
                  opts?.signal?.addEventListener('abort', () => {
                    gate.reject(new DOMException('Aborted', 'AbortError'));
                  });
                  fileGates.push(gate);
                  return gate.promise as Promise<T>;
                }
                return Promise.resolve({} as T);
              },
            },
            async () => {
              state.cwd = '/repo-a';
              const pA = refreshInspector();
              assert.strictEqual(fileSignals.length, 1);
              assert.strictEqual(fileSignals[0]?.aborted, false);

              state.cwd = '/repo-b';
              const pB = refreshInspector();
              assert.strictEqual(fileSignals.length, 2);
              assert.strictEqual(fileSignals[0]?.aborted, true);
              assert.strictEqual(fileSignals[1]?.aborted, false);

              fileGates[1]!.resolve({ files: ['b.ts'] });
              await Promise.all([pA, pB]);
              assert.deepStrictEqual(state.wsFiles, ['b.ts']);
              assert.strictEqual(state.wsFilesCwd, '/repo-b');
            },
          );

          // 2. cancelPendingChangesPoll aborts CHANGES_POLL slot signal and clears in-flight state.
          const origFetch = globalThis.fetch;
          const pollSignals: AbortSignal[] = [];
          const pollGate = Promise.withResolvers<Response>();
          try {
            globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
              if (init?.signal) pollSignals.push(init.signal);
              return pollGate.promise;
            }) as typeof fetch;

            state.inspectorTab = 'changes';
            state.cwd = '/repo-b';
            const pollP = pollChangesOnce();
            assert.strictEqual(pollSignals.length, 1);
            assert.strictEqual(pollSignals[0]?.aborted, false);
            assert.strictEqual(panelEffects.isInFlight(PANEL_EFFECT_SLOTS.CHANGES_POLL), true);

            cancelPendingChangesPoll();
            assert.strictEqual(pollSignals[0]?.aborted, true);
            assert.strictEqual(panelEffects.isInFlight(PANEL_EFFECT_SLOTS.CHANGES_POLL), false);
            pollGate.resolve(new Response('<div>stale</div>', { status: 200 }));
            assert.strictEqual(await pollP, false);

            // 3. Explicit checkForServerUpdate aborts in-flight background update check signal.
            const bgSignals: AbortSignal[] = [];
            const bgGate = Promise.withResolvers<Response>();
            globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
              const url = String(input);
              if (url.includes('force=1')) {
                return Promise.resolve(
                  new Response(
                    JSON.stringify({
                      eligible: true,
                      current_version: '0.7.0',
                      latest_version: '0.7.0',
                      update_available: false,
                    }),
                    { status: 200, headers: { 'Content-Type': 'application/json' } },
                  ),
                );
              }
              if (init?.signal) bgSignals.push(init.signal);
              return bgGate.promise;
            }) as typeof fetch;

            state.serverHandshake = {
              serverVersion: '0.7.0',
              apiVersion: 1,
              minClientApiVersion: 1,
              legacyUnversioned: false,
              hardIncompatible: false,
              hostOs: 'linux',
              capabilities: ['self_update'],
            };
            const bgP = checkForServerUpdateInBackground();
            assert.strictEqual(bgSignals.length, 1);
            assert.strictEqual(bgSignals[0]?.aborted, false);

            await checkForServerUpdate({ force: true });
            assert.strictEqual(bgSignals[0]?.aborted, true);
            bgGate.resolve(
              new Response(
                JSON.stringify({
                  eligible: true,
                  current_version: '0.7.0',
                  latest_version: '9.9.9',
                  update_available: true,
                  asset_available: true,
                }),
                { status: 200, headers: { 'Content-Type': 'application/json' } },
              ),
            );
            await bgP;
            assert.strictEqual(state.serverUpdateAvailable, false);
          } finally {
            globalThis.fetch = origFetch;
          }

          // 4. panelStore host request seq & abort fencing.
          const s1 = dispatchPanelAction({ type: 'host_request_started' }).host.requestSeq;
          assert.strictEqual(getPanelStoreState().host.inFlight, true);
          dispatchPanelAction({ type: 'host_request_aborted' });
          assert.strictEqual(getPanelStoreState().host.inFlight, false);
          assert.ok(getPanelStoreState().host.requestSeq > s1);
        },
      );
    });
  } finally {
    resetServerUpdateForTest();
    resetChangesPollForTest();
    resetInspectorForTest();
    resetAllClientState();
  }
});
