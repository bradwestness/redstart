import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';
import { initMultiHostScopes } from '@rs/multi_host_scopes';
import { state } from '@rs/state';

Deno.test('sidebar cross-host search gates to All (recent) tab, respects host/agent chips, and formats UUID titles', async () => {
  resetAllClientState();
  const inp = makeMockEl('input', 'rs-search-input');
  const remoteList = makeMockEl('div', 'rs-remote-search-list');
  remoteList.hidden = true;
  const hostChips = makeMockEl('div', 'rs-filter-host-chips');
  const selfChip = makeMockEl('button');
  selfChip.setAttribute('data-host-id', 'mac');
  selfChip.setAttribute('data-is-self', '1');
  const peerChip = makeMockEl('button');
  peerChip.setAttribute('data-host-id', 'bazzite');
  hostChips.append(selfChip, peerChip);
  const tabChip = makeMockEl('button');
  tabChip.setAttribute('data-filter', 'recent');
  const doc = makeMockDocument({
    'rs-search-input': inp,
    'rs-remote-search-list': remoteList,
    'rs-filter-host-chips': hostChips,
  });
  const uuid = '3ab8c54b-d008-48d4-8867-111122223333';
  const timers: Array<() => void> = [];
  let apiCalls = 0;

  await withBrowserEnv({
    document: doc,
    setTimeout: ((fn: () => void) => {
      timers.push(fn);
      return timers.length;
    }) as typeof setTimeout,
    clearTimeout: (() => {}) as typeof clearTimeout,
  }, async () => {
    await withApiClient({
      get: <T>() => {
        apiCalls += 1;
        return Promise.resolve({
          searched_hosts: 2,
          hits: [{
            host_id: 'bazzite',
            host_name: 'bazzite',
            host_web_url: 'https://bazzite.ts.net',
            is_self: false,
            session_id: uuid,
            agent_id: 'codex',
            session_title: null,
            cwd: '/home/brad/source/statusline',
            snippet: 'check statusline',
          }],
        } as T);
      },
    }, async () => {
      state.filter = 'live';
      initMultiHostScopes();
      inp.value = 'statusline';
      inp.dispatchEvent({ type: 'input' });
      assertStrictEqual(timers.length, 0);
      assertStrictEqual(apiCalls, 0);
      assertStrictEqual(remoteList.hidden, true);

      // Switching to All tab (wire value 'recent') enables cross-host search and formats UUID via cwd.
      state.filter = 'recent';
      doc.dispatchEvent({ type: 'click', target: tabChip });
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      assertStrictEqual(apiCalls, 1);
      assertStrictEqual(remoteList.hidden, false);
      assert(remoteList.innerHTML.includes('statusline'));
      assert(!remoteList.innerHTML.includes(`>${uuid}<`));

      // Selecting self host filter hides remote hits even when onclick rebuilds/detaches the chip container.
      const detachedSelf = makeMockEl('button');
      detachedSelf.setAttribute('data-host-id', 'mac');
      detachedSelf.setAttribute('data-is-self', '1');
      detachedSelf.classList.add('active');
      // Verify capture-phase click runs while selfChip is still attached, then rebuilds container before microtask runs.
      doc.dispatchEvent({ type: 'click', target: selfChip });
      hostChips.innerHTML = '';
      hostChips.append(detachedSelf, peerChip);
      await Promise.resolve();
      await Promise.resolve();
      assertStrictEqual(remoteList.hidden, true);
    });
  });
});

Deno.test('attention All Hosts POST completion refreshes fleet and local attention badges', async () => {
  resetAllClientState();
  const { resetFleetAttentionBadgeForTest } = await import('@rs/fleet_attention_badge');
  const { appHooks } = await import('@rs/state');
  resetFleetAttentionBadgeForTest();

  const bar = makeMockEl('div', 'rs-attention-scope-bar');
  const localBody = makeMockEl('div', 'rs-attention-popover-body');
  const allBody = makeMockEl('div', 'rs-attention-all-hosts-body');
  const pop = makeMockEl('div', 'rs-attention-popover');
  const doc = makeMockDocument({
    'rs-attention-scope-bar': bar,
    'rs-attention-popover-body': localBody,
    'rs-attention-all-hosts-body': allBody,
    'rs-attention-popover': pop,
  });

  let fleetGetCalls = 0;
  let localRefreshCalls = 0;
  const origLocalRefresh = appHooks.refreshAttentionInbox;
  appHooks.refreshAttentionInbox = () => {
    localRefreshCalls += 1;
  };

  await withBrowserEnv({ document: doc }, async () => {
    try {
      await withApiClient({
        get: <T>(path: string) => {
          if (path === '/api/fleet/inbox') fleetGetCalls += 1;
          return Promise.resolve({ host_count: 2, items: [] } as T);
        },
      }, async () => {
        initMultiHostScopes();
        await Promise.resolve();
        await Promise.resolve();
        const baselineFleetCalls = fleetGetCalls;

        // GET completion should NOT trigger an extra forced refresh.
        pop.dispatchEvent({
          type: 'htmx:afterRequest',
          detail: { target: allBody, requestConfig: { verb: 'get' } },
        });
        await Promise.resolve();
        assertStrictEqual(fleetGetCalls, baselineFleetCalls);
        assertStrictEqual(localRefreshCalls, 0);

        // POST completion on All Hosts attention body MUST force-refresh both badges.
        pop.dispatchEvent({
          type: 'htmx:afterRequest',
          detail: { target: allBody, requestConfig: { verb: 'post' } },
        });
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(fleetGetCalls, baselineFleetCalls + 1);
        assertStrictEqual(localRefreshCalls, 1);
      });
    } finally {
      appHooks.refreshAttentionInbox = origLocalRefresh;
      resetFleetAttentionBadgeForTest();
    }
  });
});
