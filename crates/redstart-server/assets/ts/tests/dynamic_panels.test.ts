/// <reference lib="deno.ns" />
import {
  bindDynamicPanelsEvents,
  handlePanelsChangedAction,
  requestDynamicPanelsPartial,
  resetDynamicPanelsForTest,
  setPanelsBadgeCount,
  syncDynamicPanelsForSession,
  syncDynamicPanelsLivePolling,
} from '@rs/dynamic_panels';
import { ensureInspectorPanels, switchInspectorTab } from '@rs/inspector';
import { getPanelStoreState } from '@rs/panel_store';
import { state } from '@rs/state';
import { syncWorkspaceToggleIcon } from '@rs/ui';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('setPanelsBadgeCount toggles badge visibility and text cleanly', async () => {
  resetAllClientState();
  resetDynamicPanelsForTest();
  const badge = makeMockEl('span', 'rs-panels-tab-badge');
  const doc = makeMockDocument({ 'rs-panels-tab-badge': badge });

  await withBrowserEnv({ document: doc }, () => {
    setPanelsBadgeCount(3);
    assert.strictEqual(badge.textContent, '3');
    assert.strictEqual(badge.hidden, false);

    setPanelsBadgeCount(0);
    assert.strictEqual(badge.textContent, '');
    assert.strictEqual(badge.hidden, true);
  });
});

Deno.test(
  'handlePanelsChangedAction auto-opens Panels tab on first upsert for active session',
  async () => {
    resetAllClientState();
    resetDynamicPanelsForTest();
    state.sessionId = 'sess-active';
    state.cwd = '/tmp/repo';
    state.inspectorTab = 'changes';

    const panel = makeMockEl('div', 'rs-inspector-panel-panels');
    const doc = makeMockDocument({ 'rs-inspector-panel-panels': panel });
    const htmxCalls: Array<{ method: string; url: string }> = [];
    let openedInspector = false;
    let switchedTab = '';

    await withBrowserEnv(
      {
        document: doc,
        htmx: {
          trigger: () => {},
          ajax: (method: string, url: string) => {
            htmxCalls.push({ method, url });
          },
        },
      },
      async () => {
        await withAppHooks(
          {
            openWorkspaceInspector: () => {
              openedInspector = true;
            },
            switchInspectorTab: (tab: string) => {
              switchedTab = tab;
              state.inspectorTab = tab;
            },
          },
          () => {
            // Unrelated session is ignored.
            handlePanelsChangedAction({
              action: 'panels_changed',
              session_id: 'sess-other',
              panel_id: 'p1',
              reason: 'upserted',
            });
            assert.strictEqual(openedInspector, false);
            assert.strictEqual(htmxCalls.length, 0);

            // Active session first upsert opens inspector, switches to panels, and fetches partial.
            handlePanelsChangedAction({
              action: 'panels_changed',
              session_id: 'sess-active',
              panel_id: 'p1',
              reason: 'upserted',
            });
            assert.strictEqual(openedInspector, true);
            assert.strictEqual(switchedTab, 'panels');
            assert.strictEqual(htmxCalls.length, 1);
            assert.strictEqual(htmxCalls[0]?.method, 'GET');
            assert.ok(htmxCalls[0]?.url.includes('/partials/panels?session_id=sess-active'));
            assert.ok(getPanelStoreState().inspectorSeq.panels >= 1);
          },
        );
      },
    );
  },
);

Deno.test('syncDynamicPanelsForSession updates badge count when Panels tab is inactive', async () => {
  resetAllClientState();
  resetDynamicPanelsForTest();
  state.sessionId = 'sess-2';
  state.cwd = '/tmp/repo';
  state.inspectorTab = 'changes';

  const badge = makeMockEl('span', 'rs-panels-tab-badge');
  const doc = makeMockDocument({ 'rs-panels-tab-badge': badge });

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient(
      {
        get: <T = unknown>(path: string): Promise<T> => {
          assert.ok(path.startsWith('/api/sessions/sess-2/panels'));
          return Promise.resolve({ session_id: 'sess-2', count: 2, panels: [] } as T);
        },
      },
      async () => {
        await syncDynamicPanelsForSession();
      },
    );
    assert.strictEqual(badge.textContent, '2');
    assert.strictEqual(badge.hidden, false);
  });

  // Also ensure requestDynamicPanelsPartial no-ops safely without htmx.
  await withBrowserEnv({ document: doc }, () => {
    requestDynamicPanelsPartial(true);
  });
});

Deno.test(
  'live panel polling forces refresh, skips while typing/in-flight, and stops when drawer closes',
  async () => {
    resetAllClientState();
    resetDynamicPanelsForTest();
    state.sessionId = 'sess-live';
    state.cwd = '/tmp/repo';
    state.inspectorTab = 'panels';

    const shell = makeMockEl('div');
    shell.classList.add('rs-shell');
    const panel = makeMockEl('div', 'rs-inspector-panel-panels');
    const badge = makeMockEl('span', 'rs-panels-tab-badge');
    badge.hidden = true;
    const deck = makeMockEl('div');
    deck.classList.add('rs-panels-deck');
    deck.dataset.panelsSessionId = 'sess-live';
    deck.dataset.panelsCount = '1';
    deck.dataset.panelsRefreshSecs = '5';
    const textInput = makeMockEl('input');
    textInput.classList.add('rs-panel-text-input');
    deck.appendChild(textInput);
    panel.appendChild(deck);

    const doc = makeMockDocument(
      {
        'rs-inspector-panel-panels': panel,
        'rs-panels-tab-badge': badge,
      },
      shell,
    );
    doc.visibilityState = 'visible';

    const htmxCalls: string[] = [];
    let intervalCb: (() => void) | null = null;
    let clearedCount = 0;

    await withBrowserEnv(
      {
        document: doc,
        innerWidth: 1440,
        setInterval: (cb: () => void) => {
          intervalCb = cb;
          return 77;
        },
        clearInterval: () => {
          clearedCount += 1;
          intervalCb = null;
        },
        htmx: {
          trigger: () => {},
          ajax: (_method: string, url: string) => {
            htmxCalls.push(url);
          },
        },
      },
      () => {
        bindDynamicPanelsEvents();
        requestDynamicPanelsPartial(true);
        assert.strictEqual(htmxCalls.length, 1);
        // Sig is not committed until htmx:afterSwap succeeds.
        assert.strictEqual(state.inspectorPanelSigs.panels || '', '');

        // Simulate successful HTMX swap committing sig and starting live polling.
        panel.dispatchEvent({ type: 'htmx:afterSwap', detail: { target: panel } });
        assert.ok((state.inspectorPanelSigs.panels || '').includes('sess-live'));
        assert.strictEqual(badge.textContent, '1');
        assert.ok(intervalCb !== null);

        // Live poll tick forces refresh even though sig matches.
        intervalCb!();
        assert.strictEqual(htmxCalls.length, 2);

        // Skip tick while user is typing in .rs-panel-text-input.
        doc.activeElement = textInput;
        intervalCb!();
        assert.strictEqual(htmxCalls.length, 2);
        doc.activeElement = null;

        // Skip tick while a panels XHR is still in flight.
        panel.dispatchEvent({ type: 'htmx:beforeRequest', detail: { target: panel } });
        intervalCb!();
        assert.strictEqual(htmxCalls.length, 2);
        panel.dispatchEvent({ type: 'htmx:afterRequest', detail: { target: panel } });

        // Closing the desktop inspector drawer via syncWorkspaceToggleIcon stops polling.
        shell.classList.add('hide-inspector');
        syncWorkspaceToggleIcon();
        assert.strictEqual(intervalCb, null);
        assert.ok(clearedCount >= 1);

        // Re-opening drawer restarts polling.
        shell.classList.remove('hide-inspector');
        syncDynamicPanelsLivePolling();
        assert.ok(intervalCb !== null);
      },
    );
  },
);

Deno.test(
  'rejects stale same-cwd panels XHR swap and serializes background badge fetches',
  async () => {
    resetAllClientState();
    resetDynamicPanelsForTest();
    state.sessionId = 'sess-A';
    state.cwd = '/tmp/same-repo';
    state.inspectorTab = 'panels';

    const body = makeMockEl('div', 'rs-inspector-body');
    const panelsEl = makeMockEl('div', 'rs-inspector-panel-panels');
    panelsEl.classList.add('rs-inspector-panel');
    panelsEl.dataset.panel = 'panels';
    body.appendChild(panelsEl);
    const badge = makeMockEl('span', 'rs-panels-tab-badge');
    badge.hidden = true;
    const doc = makeMockDocument({
      'rs-inspector-body': body,
      'rs-inspector-panel-panels': panelsEl,
      'rs-panels-tab-badge': badge,
    });

    const abortedXhrs: string[] = [];
    const pendingResolvers: Array<(v: unknown) => void> = [];

    await withBrowserEnv(
      {
        document: doc,
        htmx: {
          trigger: () => {},
          ajax: () => {},
        },
      },
      async () => {
        ensureInspectorPanels();
        bindDynamicPanelsEvents();

        // Start a request for Session A and record its XHR via htmx:beforeRequest.
        requestDynamicPanelsPartial(true);
        const xhrA: {
          readyState: number;
          abort: () => void;
          _rsPanelSeq?: number;
          _rsPanelCwd?: string;
          _rsPanelSessionId?: string;
        } = {
          readyState: 1,
          abort: () => abortedXhrs.push('xhrA'),
        };
        panelsEl['htmx-internal-data'] = { xhr: xhrA };
        body.dispatchEvent({
          type: 'htmx:beforeRequest',
          detail: { target: panelsEl, xhr: xhrA },
        });
        assert.strictEqual(xhrA._rsPanelSessionId, 'sess-A');

        // Switch away to Changes tab and switch to Session B in the SAME cwd.
        switchInspectorTab('changes');
        assert.ok(abortedXhrs.includes('xhrA'));
        state.sessionId = 'sess-B';

        await withApiClient(
          {
            get: <T = unknown>(): Promise<T> =>
              new Promise<T>((resolve) => {
                pendingResolvers.push((v) => resolve(v as T));
              }),
          },
          async () => {
            // Overlap two background badge fetches for Session B (first slow=9, second fast=1).
            const first = syncDynamicPanelsForSession();
            const second = syncDynamicPanelsForSession();

            // Late XHR from Session A tries to swap into panels: must be rejected.
            const swapDetail: {
              target: unknown;
              xhr: unknown;
              shouldSwap: boolean;
            } = { target: panelsEl, xhr: xhrA, shouldSwap: true };
            let prevented = false;
            body.dispatchEvent({
              type: 'htmx:beforeSwap',
              detail: swapDetail,
              preventDefault: () => {
                prevented = true;
              },
            });
            assert.strictEqual(swapDetail.shouldSwap, false);
            assert.strictEqual(prevented, true);

            // Even if afterSwap fires with Session A's deck DOM, badge must not be overwritten.
            const staleDeck = makeMockEl('div');
            staleDeck.classList.add('rs-panels-deck');
            staleDeck.dataset.panelsSessionId = 'sess-A';
            staleDeck.dataset.panelsCount = '3';
            panelsEl.appendChild(staleDeck);
            panelsEl.dispatchEvent({ type: 'htmx:afterSwap', detail: { target: panelsEl } });
            assert.strictEqual(badge.textContent, '');
            assert.strictEqual(badge.hidden, true);

            // Second (newer) fetch resolves with count 1 first, then first (stale) resolves with 9.
            pendingResolvers[1]?.({ session_id: 'sess-B', count: 1, panels: [] });
            await second;
            assert.strictEqual(badge.textContent, '1');

            pendingResolvers[0]?.({ session_id: 'sess-B', count: 9, panels: [] });
            await first;
            assert.strictEqual(badge.textContent, '1');
          },
        );
      },
    );
  },
);

Deno.test(
  'panel input form focuses empty input and clears value after successful submission',
  async () => {
    resetAllClientState();
    resetDynamicPanelsForTest();
    state.sessionId = 'sess-submit';
    state.cwd = '/tmp/repo';

    const panelsEl = makeMockEl('div', 'rs-inspector-panel-panels');
    const form = makeMockEl('form');
    form.classList.add('rs-panel-input-form');
    form.dataset.panelId = 'feature-showcase';
    form.dataset.panelActionId = 'panel-feedback';
    const input = makeMockEl('input');
    input.classList.add('rs-panel-text-input');
    input.value = '   ';
    const submitBtn = makeMockEl('button');
    submitBtn.type = 'submit';
    submitBtn.setAttribute('type', 'submit');
    form.appendChild(input);
    form.appendChild(submitBtn);
    panelsEl.appendChild(form);

    const doc = makeMockDocument({ 'rs-inspector-panel-panels': panelsEl });
    const posted: Array<{ path: string; body: unknown }> = [];

    await withBrowserEnv({ document: doc }, async () => {
      bindDynamicPanelsEvents();
      await withApiClient(
        {
          post: <T = unknown>(path: string, body?: unknown): Promise<T> => {
            posted.push({ path, body });
            return Promise.resolve({ ok: true, mode: 'enqueued' } as T);
          },
        },
        async () => {
          let prevented = false;
          panelsEl.dispatchEvent({
            type: 'submit',
            target: form,
            preventDefault: () => {
              prevented = true;
            },
          });
          await new Promise((r) => setTimeout(r, 0));
          assert.strictEqual(prevented, true);
          assert.strictEqual(input.focused, true);
          assert.strictEqual(posted.length, 0);

          input.value = '  hello from web  ';
          panelsEl.dispatchEvent({ type: 'input', target: input });
          assert.strictEqual(submitBtn.hasAttribute('disabled'), false);
          panelsEl.dispatchEvent({
            type: 'submit',
            target: form,
            preventDefault: () => {},
          });
          await new Promise((r) => setTimeout(r, 0));
          assert.strictEqual(posted.length, 1);
          assert.ok(posted[0]?.path.includes('/panels/feature-showcase/action'));
          assert.deepStrictEqual(posted[0]?.body, {
            kind: 'invoke_action',
            action_id: 'panel-feedback',
            value: 'hello from web',
            agent_id: undefined,
            cwd: '/tmp/repo',
          });
          assert.strictEqual(input.value, '');
          assert.strictEqual(submitBtn.hasAttribute('disabled'), true);
        },
      );
    });
  },
);
