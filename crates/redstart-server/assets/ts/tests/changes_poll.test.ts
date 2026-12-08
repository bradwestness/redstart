import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl } from './mock_dom.ts';
import { resetAllClientState, withBrowserEnv } from './test_env.ts';
import {
  isChangesPanelVisible,
  pollChangesOnce,
  resetChangesPollForTest,
  setChangesPollSyncHandler,
  trackChangesEtag,
} from '@rs/changes_poll';
import { resetGitActionsStateForTest } from '@rs/git_actions';
import {
  ensureInspectorPanels,
  loadHtmxPanel,
  resetInspectorForTest,
  syncGitStatusFromChangesDom,
} from '@rs/inspector';
import { state } from '@rs/state';

Deno.test('changes_poll: skips 304 Not Modified without DOM swap and updates on 200 OK with new ETag', async () => {
  resetAllClientState();
  resetGitActionsStateForTest();
  resetChangesPollForTest();

  const shell = makeMockEl('div', 'rs-shell');
  shell.className = 'rs-shell';
  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  panel.innerHTML = '<div class="initial">initial</div>';
  const branchPill = makeMockEl('span', 'rs-branch-pill');
  const body = makeMockEl('div', 'rs-inspector-body');
  body.appendChild(panel);
  const doc = makeMockDocument({
    'rs-shell': shell,
    'rs-inspector-body': body,
    'rs-inspector-panel-changes': panel,
    'rs-branch-pill': branchPill,
  });
  doc.body.appendChild(shell);
  doc.body.appendChild(branchPill);

  state.cwd = '/repos/demo';
  state.inspectorTab = 'changes';

  const seenIfNoneMatch: Array<string | null> = [];
  let responseMode: '304' | '200' = '304';
  let syncCalls = 0;

  const origFetch = globalThis.fetch;
  setChangesPollSyncHandler(() => {
    syncCalls += 1;
  });

  await withBrowserEnv({ document: doc, innerWidth: 1400 }, async () => {
    try {
      globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
        const hdrs = (init?.headers ?? {}) as Record<string, string>;
        seenIfNoneMatch.push(hdrs['If-None-Match'] ?? null);
        if (responseMode === '304') {
          return Promise.resolve(
            new Response(null, { status: 304, headers: { ETag: 'W/"etag-1"' } }),
          );
        }
        return Promise.resolve(
          new Response('<div class="updated">changed</div>', {
            status: 200,
            headers: { ETag: 'W/"etag-2"' },
          }),
        );
      }) as typeof fetch;

      assert(isChangesPanelVisible(), 'changes panel should be visible on desktop');

      // Seed ETag and verify 304 causes zero DOM swap and zero sync callback.
      trackChangesEtag('/repos/demo', 'W/"etag-1"');
      const changed304 = await pollChangesOnce();
      assertStrictEqual(changed304, false);
      assertStrictEqual(seenIfNoneMatch[0], 'W/"etag-1"');
      assertStrictEqual(syncCalls, 0);
      assertStrictEqual(panel.innerHTML, '<div class="initial">initial</div>');

      // When server returns 200 OK with a fresh ETag, DOM swaps and next poll sends new ETag.
      responseMode = '200';
      const changed200 = await pollChangesOnce();
      assertStrictEqual(changed200, true);
      assertStrictEqual(syncCalls, 1);
      assert(panel.innerHTML.includes('changed'));

      responseMode = '304';
      await pollChangesOnce();
      assertStrictEqual(seenIfNoneMatch[2], 'W/"etag-2"');

      // Hidden tab or other inspector tab disables polling.
      state.inspectorTab = 'files';
      assertStrictEqual(isChangesPanelVisible(), false);
      assertStrictEqual(await pollChangesOnce(), false);
    } finally {
      globalThis.fetch = origFetch;
      setChangesPollSyncHandler(syncGitStatusFromChangesDom);
      resetChangesPollForTest();
      resetGitActionsStateForTest();
    }
  });
});

Deno.test('changes_poll: bidirectional race guards with same-cwd HTMX refresh prevent stale overwrites', async () => {
  resetAllClientState();
  resetInspectorForTest();
  resetGitActionsStateForTest();
  resetChangesPollForTest();

  const shell = makeMockEl('div', 'rs-shell');
  shell.className = 'rs-shell';
  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  panel.className = 'rs-inspector-panel';
  panel.dataset.panel = 'changes';
  panel.innerHTML = '<div class="initial">initial</div>';
  const branchPill = makeMockEl('span', 'rs-branch-pill');
  const body = makeMockEl('div', 'rs-inspector-body');
  body.appendChild(panel);
  const doc = makeMockDocument({
    'rs-shell': shell,
    'rs-inspector-body': body,
    'rs-inspector-panel-changes': panel,
    'rs-branch-pill': branchPill,
  });
  doc.body.appendChild(shell);
  doc.body.appendChild(body);
  doc.body.appendChild(branchPill);

  state.cwd = '/repos/demo';
  state.inspectorTab = 'changes';

  let resolvePoll1: ((res: Response) => void) | null = null;
  let poll1Aborted = false;
  let fetchCalls = 0;
  const seenIfNoneMatch: Array<string | null> = [];
  let mode: 'deferred' | 'polled200' | '304' = 'deferred';

  const origFetch = globalThis.fetch;
  const fakeHtmx = {
    trigger: () => {},
    ajax: () => Promise.resolve(),
  };

  await withBrowserEnv({ document: doc, innerWidth: 1400, htmx: fakeHtmx }, async () => {
    try {
      globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
        fetchCalls += 1;
        const hdrs = (init?.headers ?? {}) as Record<string, string>;
        seenIfNoneMatch.push(hdrs['If-None-Match'] ?? null);
        if (mode === 'deferred') {
          init?.signal?.addEventListener('abort', () => {
            poll1Aborted = true;
          });
          return new Promise<Response>((resolve) => {
            resolvePoll1 = resolve;
          });
        }
        if (mode === 'polled200') {
          return Promise.resolve(
            new Response('<div class="polled-fresh">polled-fresh</div>', {
              status: 200,
              headers: { ETag: 'W/"polled-2"' },
            }),
          );
        }
        return Promise.resolve(
          new Response(null, { status: 304, headers: { ETag: 'W/"fresh-htmx"' } }),
        );
      }) as typeof fetch;

      ensureInspectorPanels();

      // 1. Start a slow conditional poll, then trigger same-cwd HTMX refresh before it resolves.
      const poll1Promise = pollChangesOnce();
      assert(resolvePoll1 !== null, 'initial poll fetch started');

      loadHtmxPanel('changes');
      assert(poll1Aborted, 'same-cwd loadHtmxPanel("changes") aborts in-flight poll');

      // Simulate HTMX completing with fresh DOM and ETag.
      const freshXhr = {
        getResponseHeader: (k: string) => (k.toLowerCase() === 'etag' ? 'W/"fresh-htmx"' : null),
      };
      body.dispatchEvent({
        type: 'htmx:beforeRequest',
        detail: { target: panel, xhr: freshXhr },
      });
      panel.innerHTML = '<div class="fresh-htmx">fresh-htmx</div>';
      body.dispatchEvent({
        type: 'htmx:afterSwap',
        detail: { target: panel, xhr: freshXhr },
      });

      // Stale poll1 now resolves with 200 OK; it MUST be ignored and leave DOM & ETag intact.
      resolvePoll1!(
        new Response('<div class="stale-poll">stale-poll</div>', {
          status: 200,
          headers: { ETag: 'W/"stale-poll"' },
        }),
      );
      const poll1Applied = await poll1Promise;
      assertStrictEqual(poll1Applied, false);
      assert(
        panel.innerHTML.includes('fresh-htmx') && !panel.innerHTML.includes('stale-poll'),
        'stale poll response must not overwrite newer HTMX DOM',
      );

      // Next poll must carry the fresh HTMX ETag, not the discarded stale ETag.
      mode = '304';
      await pollChangesOnce();
      assertStrictEqual(seenIfNoneMatch[1], 'W/"fresh-htmx"');

      // 2. Active HTMX XHR (readyState !== 4) prevents starting a redundant poll.
      let abortedCount = 0;
      panel['htmx-internal-data'] = {
        xhr: {
          readyState: 1,
          abort: () => {
            abortedCount += 1;
          },
        },
      };
      const callsBeforeBusy = fetchCalls;
      assertStrictEqual(await pollChangesOnce(), false);
      assertStrictEqual(fetchCalls, callsBeforeBusy, 'poll skipped while HTMX XHR is active');
      delete panel['htmx-internal-data'];

      // 3. Reverse direction: older HTMX XHR resolving AFTER a newer 200 OK poll must be rejected.
      loadHtmxPanel('changes');
      const staleHtmxXhr = {
        getResponseHeader: (k: string) => (k.toLowerCase() === 'etag' ? 'W/"old-htmx"' : null),
      };
      body.dispatchEvent({
        type: 'htmx:beforeRequest',
        detail: { target: panel, xhr: staleHtmxXhr },
      });
      mode = 'polled200';
      const polledOk = await pollChangesOnce();
      assertStrictEqual(polledOk, true);
      assert(panel.innerHTML.includes('polled-fresh'), 'newer 200 OK poll updated DOM');

      const staleSwapDetail = { target: panel, xhr: staleHtmxXhr, shouldSwap: true };
      body.dispatchEvent({
        type: 'htmx:beforeSwap',
        detail: staleSwapDetail,
        preventDefault: () => {},
      });
      assertStrictEqual(
        staleSwapDetail.shouldSwap,
        false,
        'stale HTMX XHR must be blocked from swapping over newer polled DOM',
      );
      body.dispatchEvent({
        type: 'htmx:afterSwap',
        detail: { target: panel, xhr: staleHtmxXhr },
      });

      mode = '304';
      await pollChangesOnce();
      assertStrictEqual(
        seenIfNoneMatch[seenIfNoneMatch.length - 1],
        'W/"polled-2"',
        'stale HTMX afterSwap must not overwrite newer polled ETag',
      );
      assertStrictEqual(abortedCount, 0);
    } finally {
      globalThis.fetch = origFetch;
      setChangesPollSyncHandler(syncGitStatusFromChangesDom);
      resetInspectorForTest();
      resetChangesPollForTest();
      resetGitActionsStateForTest();
    }
  });
});
