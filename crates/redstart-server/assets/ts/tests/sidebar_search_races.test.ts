import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';
import { initMultiHostScopes } from '@rs/multi_host_scopes';
import { setSessionFilter } from '@rs/sessions';
import { bindLocalSidebarSearch } from '@rs/sidebar_search';
import { appHooks, state } from '@rs/state';

Deno.test('stale in-flight /api/fleet/search response is rejected when user edits query during 220ms debounce', async () => {
  resetAllClientState();
  const inp = makeMockEl('input', 'rs-search-input');
  const remoteList = makeMockEl('div', 'rs-remote-search-list');
  remoteList.hidden = true;
  const doc = makeMockDocument({
    'rs-search-input': inp,
    'rs-remote-search-list': remoteList,
  });
  const timers: Array<{ id: number; fn: () => void; cleared: boolean }> = [];
  let resolveFirst: ((val: unknown) => void) | null = null;
  let resolveSecond: ((val: unknown) => void) | null = null;
  const requestedPaths: string[] = [];
  const origRender = appHooks.renderSessions;
  appHooks.renderSessions = () => {};

  await withBrowserEnv({
    document: doc,
    setTimeout: ((fn: () => void) => {
      const entry = { id: timers.length + 1, fn, cleared: false };
      timers.push(entry);
      return entry.id;
    }) as typeof setTimeout,
    clearTimeout: ((id: number) => {
      const t = timers.find((x) => x.id === id);
      if (t) t.cleared = true;
    }) as typeof clearTimeout,
  }, async () => {
    try {
      await withApiClient({
        get: <T>(path: string) => {
          requestedPaths.push(path);
          return new Promise<T>((resolve) => {
            if (path.includes('q=fo&')) resolveFirst = resolve as (v: unknown) => void;
            else resolveSecond = resolve as (v: unknown) => void;
          });
        },
      }, async () => {
        state.filter = 'recent';
        initMultiHostScopes();

        // 1. User types "fo" and debounce fires -> /api/fleet/search?q=fo is in flight.
        inp.value = 'fo';
        state.searchQuery = 'fo';
        inp.dispatchEvent({ type: 'input' });
        const firstTimer = timers.find((t) => !t.cleared);
        assert(firstTimer !== undefined);
        firstTimer.fn();
        assertStrictEqual(requestedPaths.length, 1);
        assert(resolveFirst !== null);

        // 2. While "fo" is in flight, user types "foob" (220ms debounce has not fired yet).
        inp.value = 'foob';
        state.searchQuery = 'foob';
        inp.dispatchEvent({ type: 'input' });

        // 3. Stale "fo" response resolves BEFORE "foob" debounce fires; it MUST be ignored.
        resolveFirst!({
          searched_hosts: 2,
          hits: [
            {
              host_id: 'self',
              host_name: 'ws',
              host_web_url: 'https://ws.ts.net',
              is_self: true,
              session_id: 'stale-s1',
              snippet: 'stale fo snippet',
            },
            {
              host_id: 'gpu',
              host_name: 'gpu-box',
              host_web_url: 'https://gpu.ts.net',
              is_self: false,
              session_id: 'stale-remote',
              snippet: 'stale remote fo',
            },
          ],
        });
        await Promise.resolve();
        await Promise.resolve();

        assertStrictEqual(state.searchSnippets['stale-s1'], undefined);
        assertStrictEqual(remoteList.hidden, true);
        assertStrictEqual(remoteList.innerHTML, '');

        // 4. Now "foob" debounce fires and its response populates snippets and remote hits.
        const secondTimer = timers[timers.length - 1];
        assert(secondTimer !== undefined && !secondTimer.cleared);
        secondTimer.fn();
        assert(resolveSecond !== null);
        resolveSecond!({
          searched_hosts: 2,
          hits: [
            {
              host_id: 'self',
              host_name: 'ws',
              host_web_url: 'https://ws.ts.net',
              is_self: true,
              session_id: 'fresh-s2',
              snippet: 'fresh foob snippet',
            },
          ],
        });
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(state.searchSnippets['fresh-s2'], 'fresh foob snippet');
      });
    } finally {
      appHooks.renderSessions = origRender;
    }
  });
});

Deno.test('sidebar search clears stale snippets across >=2-char edits, failed searches, and tab switches', async () => {
  resetAllClientState();
  const inp = makeMockEl('input', 'rs-search-input');
  const remoteList = makeMockEl('div', 'rs-remote-search-list');
  remoteList.hidden = true;
  const doc = makeMockDocument({
    'rs-search-input': inp,
    'rs-remote-search-list': remoteList,
  });
  const timers: Array<{ id: number; fn: () => void; cleared: boolean }> = [];
  const requestedPaths: string[] = [];
  let resolvePinnedLocal: ((val: unknown) => void) | null = null;
  let failAll = false;
  const origRender = appHooks.renderSessions;
  appHooks.renderSessions = () => {};

  await withBrowserEnv({
    document: doc,
    setTimeout: ((fn: () => void) => {
      const entry = { id: timers.length + 1, fn, cleared: false };
      timers.push(entry);
      return entry.id;
    }) as typeof setTimeout,
    clearTimeout: ((id: number) => {
      const t = timers.find((x) => x.id === id);
      if (t) t.cleared = true;
    }) as typeof clearTimeout,
  }, async () => {
    try {
      await withApiClient({
        get: <T>(path: string) => {
          requestedPaths.push(path);
          if (failAll) return Promise.reject(new Error('500'));
          if (path.startsWith('/api/fleet/search?q=alpha')) {
            return Promise.resolve({
              searched_hosts: 2,
              hits: [{
                host_id: 'self',
                host_name: 'ws',
                host_web_url: 'https://ws.ts.net',
                is_self: true,
                session_id: 's-alpha',
                snippet: 'alpha snippet',
              }],
            } as T);
          }
          if (path.startsWith('/api/search?q=needle')) {
            return new Promise<T>((resolve) => {
              resolvePinnedLocal = resolve as (v: unknown) => void;
            });
          }
          if (path.startsWith('/api/search?q=beta')) {
            return Promise.resolve([
              { session_id: 's-pinned-beta', snippet: 'pinned beta snippet' },
            ] as T);
          }
          return Promise.resolve({ searched_hosts: 2, hits: [] } as T);
        },
      }, async () => {
        state.filter = 'recent';
        initMultiHostScopes();
        const disposeLocal = bindLocalSidebarSearch();
        try {
          // 1. Search "alpha" on Recent -> populates snippet.
          inp.value = 'alpha';
          inp.dispatchEvent({ type: 'input' });
          timers[timers.length - 1]!.fn();
          await Promise.resolve();
          await Promise.resolve();
          assertStrictEqual(state.searchSnippets['s-alpha'], 'alpha snippet');

          // 2. Edit query to "beta" (>= 2 chars): stale "alpha" snippet MUST clear immediately.
          inp.value = 'beta';
          inp.dispatchEvent({ type: 'input' });
          assertStrictEqual(state.searchSnippets['s-alpha'], undefined);
          assertStrictEqual(Object.keys(state.searchSnippets).length, 0);

          // 3. Switch Recent -> Pinned BEFORE the 220ms fleet debounce fires:
          //    fleet timer is cancelled and local /api/search?q=beta runs immediately.
          setSessionFilter('pinned');
          await Promise.resolve();
          await Promise.resolve();
          assert(requestedPaths.includes('/api/search?q=beta'));
          assertStrictEqual(state.searchSnippets['s-pinned-beta'], 'pinned beta snippet');

          // 4. On Pinned, type "needle", fire local /api/search?q=needle, then switch to Recent
          //    BEFORE /api/search?q=needle resolves -> late local response MUST NOT overwrite state.
          inp.value = 'needle';
          inp.dispatchEvent({ type: 'input' });
          assertStrictEqual(Object.keys(state.searchSnippets).length, 0);
          const pinnedTimer = timers[timers.length - 1]!;
          assert(!pinnedTimer.cleared);
          pinnedTimer.fn();
          assert(resolvePinnedLocal !== null);

          setSessionFilter('recent');
          await Promise.resolve();
          await Promise.resolve();

          resolvePinnedLocal!([{ session_id: 'stale-pinned', snippet: 'late pinned needle' }]);
          await Promise.resolve();
          await Promise.resolve();
          assertStrictEqual(state.searchSnippets['stale-pinned'], undefined);

          // 5. If both /api/fleet/search and fallback /api/search reject, snippets remain empty.
          state.searchSnippets = { 'pre-existing': 'should be cleared' };
          failAll = true;
          inp.value = 'broken';
          inp.dispatchEvent({ type: 'input' });
          timers[timers.length - 1]!.fn();
          await Promise.resolve();
          await Promise.resolve();
          await Promise.resolve();
          assertStrictEqual(Object.keys(state.searchSnippets).length, 0);
        } finally {
          disposeLocal();
        }
      });
    } finally {
      appHooks.renderSessions = origRender;
    }
  });
});
