/// <reference lib="deno.ns" />
import {
  getUnifiedPayload,
  handleUnifiedRowSelection,
  refreshUnifiedSessions,
  renderUnifiedSessionsInto,
  resetUnifiedMenuForTest,
  setUnifiedFilterTab,
  updateRemoteSessionMeta,
} from '@rs/unified_menu';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('remote unified rows render pin/archive actions (without local-only actions) and proxy via /api/fleet/sessions/meta', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });
  const listDom = listEl as unknown as HTMLElement;

  class FakeElement {
    closest(sel: string): unknown {
      return sel.includes('pin') ? {} : null;
    }
  }
  const posted: Array<{ path: string; body: unknown }> = [];
  await withBrowserEnv({ document: doc, Element: FakeElement }, async () => {
    await withApiClient({
      get: (<T>() =>
        Promise.resolve({
          self_host_id: 'self-host',
          self_host_name: 'bazzite',
          host_count: 2,
          reachable_hosts: 2,
          has_multiple_hosts: true,
          hosts: [
            { host_id: 'self-host', host_name: 'bazzite', is_self: true, reachable: true },
            { host_id: 'peer-win', host_name: 'ML-J1QVPM2FW9', is_self: false, reachable: true },
          ],
          agents: [{ id: 'omp', label: 'Oh My Pi' }],
          sessions: [{
            host_id: 'peer-win',
            host_name: 'ML-J1QVPM2FW9',
            host_web_url: 'https://win.ts.net',
            host_ws_url: 'wss://win.ts.net/ws',
            is_self: false,
            agent_id: 'omp',
            agent_label: 'Oh My Pi',
            session_id: 'remote-long-1',
            title: 'CREDIT: Merge PR #88 and refactor RedstartViewModel into smaller pieces',
            cwd: '/repo/redstart',
            updated_at: 1_700_000_000,
            pinned: false,
            archived: false,
            live_state: 'live_local',
          }],
          errors: [],
        } as T)) as typeof import('@rs/api').apiGet,
      post: (<T>(path: string, body?: unknown) => {
        posted.push({ path, body });
        return Promise.resolve({
          session_id: 'remote-long-1',
          pinned: true,
          archived: false,
          updated_at: 1_700_000_100,
        } as T);
      }) as typeof import('@rs/api').apiPost,
    }, async () => {
      await refreshUnifiedSessions({ force: true });
      assert.strictEqual(renderUnifiedSessionsInto(listDom), true);
      assert.ok(
        listEl.innerHTML.includes('data-host-id="peer-win"'),
        `expected data-host-id on remote row: ${listEl.innerHTML}`,
      );
      assert.ok(
        listEl.innerHTML.includes('data-action="pin"') &&
          listEl.innerHTML.includes('data-action="archive"'),
        `expected pin/archive actions on remote row: ${listEl.innerHTML}`,
      );
      assert.ok(
        !listEl.innerHTML.includes('data-action="handoff"') &&
          !listEl.innerHTML.includes('data-action="teleport"'),
        `remote row must not render local-only handoff/teleport: ${listEl.innerHTML}`,
      );

      const ok = await updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      assert.strictEqual(ok, true);
      assert.strictEqual(posted.length, 1);
      assert.strictEqual(posted[0]?.path, '/api/fleet/sessions/meta');
      const reqBody = posted[0]?.body as Record<string, unknown>;
      assert.strictEqual(reqBody.host_id, 'peer-win');
      assert.strictEqual(reqBody.session_id, 'remote-long-1');
      assert.strictEqual(reqBody.pinned, true);

      const fakeRow = makeMockEl('div');
      fakeRow.dataset = {
        unified: '1',
        hostId: 'peer-win',
        sessionId: 'remote-long-1',
        isSelf: '0',
        pinned: '1',
        archived: '0',
      };
      const fakePinBtn = new FakeElement();
      let stopped = false;
      const handled = handleUnifiedRowSelection(fakeRow as unknown as HTMLElement, {
        target: fakePinBtn,
        stopPropagation: () => {
          stopped = true;
        },
      } as unknown as Event);
      assert.strictEqual(handled, true);
      assert.strictEqual(stopped, true);
    });
  });
  resetAllClientState();
  resetUnifiedMenuForTest();
});

function makeDeferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeRemotePayload(meta: { pinned?: boolean; archived?: boolean } = {}) {
  return {
    self_host_id: 'self-host',
    self_host_name: 'bazzite',
    host_count: 2,
    reachable_hosts: 2,
    has_multiple_hosts: true,
    hosts: [
      { host_id: 'self-host', host_name: 'bazzite', is_self: true, reachable: true },
      { host_id: 'peer-win', host_name: 'ML-J1QVPM2FW9', is_self: false, reachable: true },
    ],
    agents: [{ id: 'omp', label: 'Oh My Pi' }],
    sessions: [{
      host_id: 'peer-win',
      host_name: 'ML-J1QVPM2FW9',
      host_web_url: 'https://win.ts.net',
      host_ws_url: 'wss://win.ts.net/ws',
      is_self: false,
      agent_id: 'omp',
      agent_label: 'Oh My Pi',
      session_id: 'remote-long-1',
      title: 'Remote Session',
      cwd: '/repo/redstart',
      updated_at: 1_700_000_000,
      pinned: meta.pinned ?? false,
      archived: meta.archived ?? false,
      live_state: 'live_local',
    }],
    errors: [],
  };
}

Deno.test('remote session meta updates serialize per session so pin then archive cannot clobber', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  const posted: Array<Record<string, unknown>> = [];
  const gates = [makeDeferred<unknown>(), makeDeferred<unknown>()];
  const serverMeta = { pinned: false, archived: false };
  let getCount = 0;

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient({
      get: (<T>() => {
        getCount += 1;
        return Promise.resolve(makeRemotePayload(serverMeta) as T);
      }) as typeof import('@rs/api').apiGet,
      post: (<T>(_path: string, body?: unknown) => {
        const idx = posted.length;
        posted.push((body ?? {}) as Record<string, unknown>);
        return (gates[idx]?.promise ?? Promise.resolve({})) as Promise<T>;
      }) as typeof import('@rs/api').apiPost,
    }, async () => {
      await refreshUnifiedSessions({ force: true });
      assert.strictEqual(getCount, 1);

      const p1 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      await Promise.resolve();
      assert.strictEqual(posted.length, 1);
      assert.strictEqual(posted[0]?.pinned, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, false);

      // Fire archive while pin is still in flight: must queue behind pin, not race on the wire.
      const p2 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { archived: true });
      await Promise.resolve();
      assert.strictEqual(posted.length, 1, 'second mutation must wait for first to finish');
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);

      // Resolve pin with stale archived=false: must NOT clobber archived or trigger intermediate GET.
      serverMeta.pinned = true;
      gates[0]!.resolve({
        session_id: 'remote-long-1',
        pinned: true,
        archived: false,
        updated_at: 1_700_000_100,
      });
      assert.strictEqual(await p1, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, true);
      assert.strictEqual(
        getUnifiedPayload()?.sessions[0]?.archived,
        true,
        'older pin response must not overwrite queued archive=true back to false',
      );
      assert.strictEqual(getCount, 1, 'intermediate response must not trigger forced GET');

      // Second request should now be in flight on the wire.
      await Promise.resolve();
      assert.strictEqual(posted.length, 2);
      assert.strictEqual(posted[1]?.archived, true);

      serverMeta.archived = true;
      gates[1]!.resolve({
        session_id: 'remote-long-1',
        pinned: true,
        archived: true,
        updated_at: 1_700_000_200,
      });
      assert.strictEqual(await p2, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);
      assert.strictEqual(getCount, 2, 'latest mutation triggers final forced GET');
    });
  });

  resetAllClientState();
  resetUnifiedMenuForTest();
});

Deno.test('remote session meta handles rapid same-field toggles without flicker and rolls back on failure', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  const gates = [makeDeferred<unknown>(), makeDeferred<unknown>(), makeDeferred<unknown>()];
  const posted: Array<Record<string, unknown>> = [];

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient({
      get: (<T>() => Promise.resolve(makeRemotePayload() as T)) as typeof import('@rs/api').apiGet,
      post: (<T>(_path: string, body?: unknown) => {
        const idx = posted.length;
        posted.push((body ?? {}) as Record<string, unknown>);
        return (gates[idx]?.promise ?? Promise.resolve({})) as Promise<T>;
      }) as typeof import('@rs/api').apiPost,
    }, async () => {
      await refreshUnifiedSessions({ force: true });

      const pinOn = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      const pinOff = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: false });
      await Promise.resolve();
      assert.strictEqual(posted.length, 1);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, false);

      // Older pin=true resolves (omitting archived): must not flicker pinned back to true.
      gates[0]!.resolve({ session_id: 'remote-long-1', pinned: true, updated_at: 1_700_000_100 });
      assert.strictEqual(await pinOn, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, false);

      await Promise.resolve();
      assert.strictEqual(posted.length, 2);
      assert.strictEqual(posted[1]?.pinned, false);
      gates[1]!.resolve({
        session_id: 'remote-long-1',
        pinned: false,
        archived: false,
        updated_at: 1_700_000_200,
      });
      assert.strictEqual(await pinOff, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.pinned, false);

      // Failed archive mutation rolls back optimistic archived=true to false.
      const failArch = updateRemoteSessionMeta('peer-win', 'remote-long-1', { archived: true });
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);
      gates[2]!.reject(new Error('HTTP 502'));
      assert.strictEqual(await failArch, false);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, false);
    });
  });

  resetAllClientState();
  resetUnifiedMenuForTest();
});

Deno.test('concurrent fleet GET overlays pending remote patches and defers refresh until all keys settle', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  const serverMeta = { r1: false, r2: false };
  const makeTwoSessionPayload = () => {
    const base = makeRemotePayload();
    const s1 = { ...base.sessions[0]!, session_id: 'remote-1', archived: serverMeta.r1 };
    const s2 = { ...base.sessions[0]!, session_id: 'remote-2', archived: serverMeta.r2 };
    return { ...base, sessions: [s1, s2] };
  };

  const gates = [makeDeferred<unknown>(), makeDeferred<unknown>()];
  let postIdx = 0;
  let getCount = 0;

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient({
      get: (<T>() => {
        getCount += 1;
        return Promise.resolve(makeTwoSessionPayload() as T);
      }) as typeof import('@rs/api').apiGet,
      post: (<T>() =>
        (gates[postIdx++]?.promise ?? Promise.resolve({})) as Promise<
          T
        >) as typeof import('@rs/api').apiPost,
    }, async () => {
      await refreshUnifiedSessions({ force: true });
      assert.strictEqual(getCount, 1);

      const p1 = updateRemoteSessionMeta('peer-win', 'remote-1', { archived: true });
      const p2 = updateRemoteSessionMeta('peer-win', 'remote-2', { archived: true });
      await Promise.resolve();
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[1]?.archived, true);

      // A concurrent GET (e.g. local mutation, WS event, or Show archived toggle) returns stale
      // archived=false while both POSTs are still in flight: pending overrides must hold.
      await refreshUnifiedSessions({ force: true });
      assert.strictEqual(getCount, 2);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[1]?.archived, true);

      // Completing remote-1 while remote-2 is still in flight must NOT trigger an early GET.
      serverMeta.r1 = true;
      gates[0]!.resolve({ session_id: 'remote-1', pinned: false, archived: true });
      assert.strictEqual(await p1, true);
      assert.strictEqual(getCount, 2, 'must defer forced GET while sibling remote key is pending');
      assert.strictEqual(getUnifiedPayload()?.sessions[1]?.archived, true);

      // Completing remote-2 empties the queue and triggers the final reconciling GET.
      serverMeta.r2 = true;
      gates[1]!.resolve({ session_id: 'remote-2', pinned: false, archived: true });
      assert.strictEqual(await p2, true);
      assert.strictEqual(getCount, 3);
      assert.strictEqual(getUnifiedPayload()?.sessions[0]?.archived, true);
      assert.strictEqual(getUnifiedPayload()?.sessions[1]?.archived, true);
    });
  });

  resetAllClientState();
  resetUnifiedMenuForTest();
});

Deno.test('queued same-field rollback restores last server-confirmed state instead of unconfirmed optimistic value', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  const gates = [
    makeDeferred<unknown>(),
    makeDeferred<unknown>(),
    makeDeferred<unknown>(),
    makeDeferred<unknown>(),
    makeDeferred<unknown>(),
  ];
  let postIdx = 0;
  let allowGet = true;

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient({
      get: (<T>() =>
        allowGet
          ? Promise.resolve(makeRemotePayload({ pinned: false }) as T)
          : Promise.reject(new Error('offline'))) as typeof import('@rs/api').apiGet,
      post: (<T>() =>
        (gates[postIdx++]?.promise ?? Promise.resolve({})) as Promise<
          T
        >) as typeof import('@rs/api').apiPost,
    }, async () => {
      await refreshUnifiedSessions({ force: true });
      allowGet = false;

      // Case A: start false -> M1(true) fails, M2(false) fails -> must end at confirmed false.
      const m1 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      const m2 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: false });
      gates[0]!.reject(new Error('HTTP 502'));
      assert.strictEqual(await m1, false);
      gates[1]!.reject(new Error('HTTP 502'));
      assert.strictEqual(await m2, false);
      assert.strictEqual(
        getUnifiedPayload()?.sessions[0]?.pinned,
        false,
        'double failure must roll back to confirmed false, not unconfirmed M1 true',
      );

      // Case B: start false -> M3(true) succeeds, M4(false) fails, M5(true) fails -> confirmed true.
      const m3 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      const m4 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: false });
      const m5 = updateRemoteSessionMeta('peer-win', 'remote-long-1', { pinned: true });
      gates[2]!.resolve({ session_id: 'remote-long-1', pinned: true, archived: false });
      assert.strictEqual(await m3, true);
      gates[3]!.reject(new Error('HTTP 502'));
      assert.strictEqual(await m4, false);
      gates[4]!.reject(new Error('HTTP 502'));
      assert.strictEqual(await m5, false);
      assert.strictEqual(
        getUnifiedPayload()?.sessions[0]?.pinned,
        true,
        'subsequent failures must roll back to M3 confirmed true, not unconfirmed M4 false',
      );
    });
  });

  resetAllClientState();
  resetUnifiedMenuForTest();
});
