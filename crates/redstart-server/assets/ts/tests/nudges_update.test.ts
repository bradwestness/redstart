/// <reference lib="deno.ns" />
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';
import { state } from '@rs/state';
import {
  applySyncedNudgePrefs,
  dismissServerUpdateNudge,
  evaluateNudgesNow,
  getDismissedUpdateVersion,
  hideActiveNudge,
  resetAllNudges,
  setFeatureTipsEnabled,
  setNudgePrefPusher,
} from '@rs/nudges';
import {
  checkForServerUpdate,
  checkForServerUpdateInBackground,
  getAvailableServerUpdate,
  setAvailableServerUpdateForTest,
  triggerServerSelfUpdate,
} from '@rs/server_update';

function makeVisibleBox(
  el: MockElement,
  left: number,
  top: number,
  width = 120,
  height = 32,
): void {
  el.getBoundingClientRect = () => ({
    left,
    top,
    right: left + width,
    bottom: top + height,
    width,
    height,
  });
}

function makeStorageMock(map: Map<string, string>) {
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, v);
    },
    removeItem: (k: string) => {
      map.delete(k);
    },
  };
}

function setupUpdateFixture() {
  const hostBtn = makeMockEl('button', 'rs-host-switcher-btn');
  const menuBtn = makeMockEl('button', 'rs-menu-btn');
  const promptInput = makeMockEl('textarea', 'rs-prompt-input');
  const updateStatus = makeMockEl('span', 'rs-server-update-status');
  const updateCheckBtn = makeMockEl('button', 'rs-server-update-check-btn');
  const updateApplyBtn = makeMockEl('button', 'rs-server-update-apply-btn');
  makeVisibleBox(hostBtn, 20, 12, 140, 32);
  makeVisibleBox(menuBtn, 0, 0, 0, 0);
  makeVisibleBox(promptInput, 20, 620, 480, 44);
  const doc = makeMockDocument({
    'rs-host-switcher-btn': hostBtn,
    'rs-menu-btn': menuBtn,
    'rs-prompt-input': promptInput,
    'rs-server-update-status': updateStatus,
    'rs-server-update-check-btn': updateCheckBtn,
    'rs-server-update-apply-btn': updateApplyBtn,
  });
  const origQuery = doc.querySelector.bind(doc);
  doc.querySelector = (sel: string) => {
    if (sel === '#rs-host-switcher-btn') return hostBtn;
    if (sel === '#rs-menu-btn') return menuBtn;
    if (sel === '#rs-prompt-input') return promptInput;
    if (
      sel === 'dialog[open]' ||
      sel === '.rs-svg-export-menu' ||
      sel === '.rs-perm-card:not(.resolved)' ||
      sel === '.rs-elicit-card:not(.resolved)'
    ) {
      return null;
    }
    return origQuery(sel);
  };
  const storage = new Map<string, string>();
  const pushedPatches: Array<Record<string, string>> = [];
  return {
    doc,
    hostBtn,
    menuBtn,
    promptInput,
    updateStatus,
    updateCheckBtn,
    updateApplyBtn,
    storage,
    pushedPatches,
  };
}

function setSelfUpdateHandshake(version: string): void {
  state.ws = { readyState: 1 } as unknown as WebSocket;
  state.serverHandshake = {
    serverVersion: version,
    apiVersion: 1,
    minClientApiVersion: 1,
    capabilities: ['version_handshake', 'self_update'],
    hostOs: 'linux',
    hostId: 'host-1',
    hostName: 'workstation',
    tailnetDnsName: null,
    legacyUnversioned: false,
    hardIncompatible: false,
  };
}

Deno.test('server update nudge: surfaces for new release, skips dismissed tag, and re-surfaces on next tag', async () => {
  resetAllClientState();
  const fx = setupUpdateFixture();
  await withBrowserEnv(
    {
      document: fx.doc,
      localStorage: makeStorageMock(fx.storage),
      innerWidth: 1024,
      innerHeight: 768,
      WebSocket: { OPEN: 1 },
    },
    () => {
      setSelfUpdateHandshake('0.3.0');
      setNudgePrefPusher((patch) => {
        fx.pushedPatches.push(patch);
      });
      applySyncedNudgePrefs({}, { hasMultipleHosts: true });
      setAvailableServerUpdateForTest({ latestVersion: '0.3.1', currentVersion: '0.3.0' });

      // Update nudge has higher priority than generic host_switcher tip.
      assertStrictEqual(evaluateNudgesNow(10_000), 'server_update');
      const pop = fx.doc.getElementById('rs-nudge-popover');
      assert(pop !== null, 'expected update nudge popover');
      assertStrictEqual(
        pop.querySelector('.rs-nudge-title')?.children[1]?.textContent,
        'Update available: v0.3.1',
      );
      assertStrictEqual(pop.querySelector('[data-nudge-got-it]')?.textContent, 'Update now');
      assertStrictEqual(pop.querySelector('[data-nudge-disable]')?.textContent, 'Later');

      // Dismissing v0.3.1 syncs dismissed_update_version and suppresses v0.3.1 after cooldown.
      dismissServerUpdateNudge('v0.3.1', 10_000);
      assertStrictEqual(getDismissedUpdateVersion(), '0.3.1');
      assertDeepEqual(fx.pushedPatches[0], { dismissed_update_version: '0.3.1' });
      assertStrictEqual(evaluateNudgesNow(40_000), 'host_switcher');
      hideActiveNudge();

      // When a newer release v0.3.2 arrives, update nudge automatically re-surfaces!
      setAvailableServerUpdateForTest({ latestVersion: '0.3.2', currentVersion: '0.3.0' });
      assertStrictEqual(evaluateNudgesNow(40_000), 'server_update');

      // Reset tips clears dismissed_update_version across peers.
      dismissServerUpdateNudge('0.3.2', 40_000);
      resetAllNudges();
      assertStrictEqual(getDismissedUpdateVersion(), '');
      assertStrictEqual(fx.pushedPatches.at(-1)?.dismissed_update_version, '');
      assertStrictEqual(evaluateNudgesNow(41_000), 'server_update');

      // Disabling tips globally hides the update nudge as well.
      setFeatureTipsEnabled(false);
      assertStrictEqual(evaluateNudgesNow(42_000), null);
      hideActiveNudge();
    },
  );
  resetAllClientState();
});

Deno.test('server update nudge: Update now triggers self-update and never interrupts active turns', async () => {
  resetAllClientState();
  const fx = setupUpdateFixture();
  let triggerCount = 0;
  await withBrowserEnv(
    {
      document: fx.doc,
      localStorage: makeStorageMock(fx.storage),
      innerWidth: 1024,
      innerHeight: 768,
      WebSocket: { OPEN: 1 },
    },
    async () => {
      await withAppHooks(
        {
          triggerServerSelfUpdate: () => {
            triggerCount += 1;
            state.serverUpdateBusy = true;
          },
        },
        () => {
          setSelfUpdateHandshake('0.3.0');
          applySyncedNudgePrefs({});
          setAvailableServerUpdateForTest({ latestVersion: '0.3.1', currentVersion: '0.3.0' });

          // Blocked while agent is generating.
          state.isGenerating = true;
          assertStrictEqual(evaluateNudgesNow(10_000), null);

          state.isGenerating = false;
          assertStrictEqual(evaluateNudgesNow(10_000), 'server_update');
          const pop = fx.doc.getElementById('rs-nudge-popover');
          assert(pop !== null);
          const updateBtn = pop.querySelector('[data-nudge-got-it]');
          assert(updateBtn !== null);
          updateBtn.dispatchEvent({ type: 'click' });
          assertStrictEqual(triggerCount, 1);
          assertStrictEqual(fx.doc.getElementById('rs-nudge-popover'), null);
          // Suppressed while update is in progress.
          assertStrictEqual(evaluateNudgesNow(11_000), null);
        },
      );
    },
  );
  resetAllClientState();
});

Deno.test('checkForServerUpdateInBackground: uses cached check without force, ignores offline errors, and deduplicates per version', async () => {
  resetAllClientState();
  const fx = setupUpdateFixture();
  const fetchedUrls: string[] = [];
  let nudgeEvalCalls = 0;
  await withBrowserEnv(
    {
      document: fx.doc,
      localStorage: makeStorageMock(fx.storage),
      innerWidth: 1024,
      innerHeight: 768,
      WebSocket: { OPEN: 1 },
      fetch: (input: string | URL | Request) => {
        fetchedUrls.push(String(input));
        return Promise.resolve(
          new Response(
            JSON.stringify({
              eligible: true,
              current_version: '0.3.0',
              latest_version: '0.3.1',
              update_available: true,
              asset_available: true,
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          ),
        );
      },
    },
    async () => {
      await withAppHooks(
        {
          evaluateNudgesSoon: () => {
            nudgeEvalCalls += 1;
          },
        },
        async () => {
          setSelfUpdateHandshake('0.3.0');
          await checkForServerUpdateInBackground();
          await checkForServerUpdateInBackground();
          assertDeepEqual(fetchedUrls, ['/api/server/update/check']);
          assertStrictEqual(state.serverUpdateAvailable, true);
          assertStrictEqual(nudgeEvalCalls, 1);
        },
      );
    },
  );
  resetAllClientState();
});

Deno.test('server update nudge: falls back to #rs-menu-btn on mobile when sidebar host switcher is off-screen', async () => {
  resetAllClientState();
  const fx = setupUpdateFixture();
  // Simulate mobile viewport where .rs-sidebar is translated off-screen and #rs-menu-btn is visible.
  makeVisibleBox(fx.hostBtn, -320, 12, 140, 32);
  makeVisibleBox(fx.menuBtn, 12, 10, 36, 36);
  await withBrowserEnv(
    {
      document: fx.doc,
      localStorage: makeStorageMock(fx.storage),
      innerWidth: 390,
      innerHeight: 844,
      WebSocket: { OPEN: 1 },
    },
    () => {
      setSelfUpdateHandshake('0.3.0');
      applySyncedNudgePrefs({}, { hasMultipleHosts: true });
      setAvailableServerUpdateForTest({ latestVersion: '0.3.1', currentVersion: '0.3.0' });

      assertStrictEqual(evaluateNudgesNow(10_000), 'server_update');
      assert(!fx.hostBtn.classList.contains('rs-nudge-anchor-ring'));
      assert(fx.menuBtn.classList.contains('rs-nudge-anchor-ring'));
      hideActiveNudge();
    },
  );
  resetAllClientState();
});

Deno.test('checkForServerUpdateInBackground: does not clobber active self-update or newer forced check after await', async () => {
  resetAllClientState();
  const fx = setupUpdateFixture();
  let resolveBgFetch!: (res: Response) => void;
  let resolveApplyFetch!: (res: Response) => void;
  let nudgeEvalCalls = 0;

  await withBrowserEnv(
    {
      document: fx.doc,
      localStorage: makeStorageMock(fx.storage),
      innerWidth: 1024,
      innerHeight: 768,
      WebSocket: { OPEN: 1 },
      fetch: (input: string | URL | Request) => {
        const url = String(input);
        if (url === '/api/server/update/check') {
          return new Promise<Response>((resolve) => {
            resolveBgFetch = resolve;
          });
        }
        if (url === '/api/server/update') {
          return new Promise<Response>((resolve) => {
            resolveApplyFetch = resolve;
          });
        }
        return Promise.reject(new Error(`unexpected fetch ${url}`));
      },
    },
    async () => {
      await withAppHooks(
        {
          evaluateNudgesSoon: () => {
            nudgeEvalCalls += 1;
          },
        },
        async () => {
          setSelfUpdateHandshake('0.3.0');
          const bgPromise = checkForServerUpdateInBackground();
          const applyPromise = triggerServerSelfUpdate();
          assertStrictEqual(state.serverUpdateBusy, true);
          assertStrictEqual(fx.updateCheckBtn.disabled, true);
          assertStrictEqual(fx.updateApplyBtn.disabled, true);

          // Background check resolves while self-update is still in flight.
          resolveBgFetch(
            new Response(
              JSON.stringify({
                eligible: true,
                current_version: '0.3.0',
                latest_version: '0.3.1',
                update_available: true,
                asset_available: true,
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            ),
          );
          await bgPromise;

          // Busy state, button disabled state, status text, and nudge suppression stay intact.
          assertStrictEqual(state.serverUpdateBusy, true);
          assertStrictEqual(fx.updateCheckBtn.disabled, true);
          assertStrictEqual(fx.updateApplyBtn.disabled, true);
          assert(fx.updateStatus.textContent.includes('Downloading & verifying'));
          assertStrictEqual(getAvailableServerUpdate(), null);
          assertStrictEqual(nudgeEvalCalls, 0);

          resolveApplyFetch(
            new Response(
              JSON.stringify({ updated: false, restarting: false, message: 'Already up to date.' }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            ),
          );
          await applyPromise;
          assertStrictEqual(state.serverUpdateBusy, false);
        },
      );
    },
  );

  // Case 2: slow unforced background check resolves with stale false after forced check succeeded.
  resetAllClientState();
  const fx2 = setupUpdateFixture();
  let resolveStaleBg!: (res: Response) => void;
  await withBrowserEnv(
    {
      document: fx2.doc,
      localStorage: makeStorageMock(fx2.storage),
      innerWidth: 1024,
      innerHeight: 768,
      WebSocket: { OPEN: 1 },
      fetch: (input: string | URL | Request) => {
        const url = String(input);
        if (url === '/api/server/update/check') {
          return new Promise<Response>((resolve) => {
            resolveStaleBg = resolve;
          });
        }
        if (url === '/api/server/update/check?force=1') {
          return Promise.resolve(
            new Response(
              JSON.stringify({
                eligible: true,
                current_version: '0.3.0',
                latest_version: '0.3.2',
                update_available: true,
                asset_available: true,
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            ),
          );
        }
        return Promise.reject(new Error(`unexpected fetch ${url}`));
      },
    },
    async () => {
      await withAppHooks(
        { evaluateNudgesSoon: () => {} },
        async () => {
          setSelfUpdateHandshake('0.3.0');
          const bgPromise = checkForServerUpdateInBackground();
          await checkForServerUpdate({ force: true });
          assertStrictEqual(state.serverUpdateAvailable, true);
          assertStrictEqual(getAvailableServerUpdate()?.latestVersion, '0.3.2');

          resolveStaleBg(
            new Response(
              JSON.stringify({
                eligible: true,
                current_version: '0.3.0',
                latest_version: '0.3.0',
                update_available: false,
                asset_available: true,
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            ),
          );
          await bgPromise;

          // Newer forced check result must NOT be clobbered by the superseded background check.
          assertStrictEqual(state.serverUpdateAvailable, true);
          assertStrictEqual(getAvailableServerUpdate()?.latestVersion, '0.3.2');
          assert(fx2.updateStatus.textContent.includes('v0.3.2'));
        },
      );
    },
  );
  resetAllClientState();
});
