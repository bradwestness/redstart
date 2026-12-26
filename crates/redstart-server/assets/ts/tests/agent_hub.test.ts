import { assert, assertStrictEqual } from './assert.ts';
import {
  buildAgentHubPartialUrl,
  closeAgentHub,
  handleAgentHubAction,
  isAgentHubShortcut,
  refreshAgentHubPartial,
  renderAgentHubLoadingShimmer,
  resetAgentHubForTest,
  submitAgentHubSteer,
} from '@rs/agent_hub';
import { makeMockDocument, makeMockEl, withBrowserEnv } from './test_env.ts';
import { setEnvConfigForTest } from '@rs/dom';
import {
  applyCombinedAttentionBadge,
  hasRemoteOnlyAttention,
  parseFleetInboxSummary,
  refreshFleetAttentionBadge,
  resetFleetAttentionBadgeForTest,
} from '@rs/fleet_attention_badge';
import { appHooks } from '@rs/state';

Deno.test('agent_hub builds filter/scope/session partial URLs and recognizes Alt+A shortcut', () => {
  setEnvConfigForTest({ basePrefix: '/acp', token: '' });
  try {
    assertStrictEqual(
      buildAgentHubPartialUrl('dag', 'sess-1'),
      '/acp/partials/agent-hub?filter=dag&scope=all&session_id=sess-1',
    );
    assertStrictEqual(
      buildAgentHubPartialUrl('all', null, 'local'),
      '/acp/partials/agent-hub?filter=all&scope=local',
    );
    assertStrictEqual(
      isAgentHubShortcut({
        altKey: true,
        ctrlKey: false,
        metaKey: false,
        shiftKey: false,
        isComposing: false,
        code: 'KeyA',
        key: 'a',
      } as KeyboardEvent),
      true,
    );
    assertStrictEqual(
      isAgentHubShortcut({
        altKey: false,
        ctrlKey: true,
        metaKey: false,
        shiftKey: false,
        isComposing: false,
        code: 'KeyA',
        key: 'a',
      } as KeyboardEvent),
      false,
    );
  } finally {
    setEnvConfigForTest(null);
    resetAgentHubForTest();
  }
});

Deno.test('agent_hub dispatches jump, fork, wake-dag, rewind-retry, and cancel actions', async () => {
  setEnvConfigForTest({ basePrefix: '', token: 'tok-123' });
  const origFetch = globalThis.fetch;
  const origJump = appHooks.jumpToAgentSession;
  const calls: Array<{ url: string; method: string; body?: string }> = [];
  const jumps: Array<{ agent: string | null; sid: string }> = [];

  appHooks.jumpToAgentSession = (agent, rec) => {
    jumps.push({ agent, sid: rec.sessionId });
    return Promise.resolve();
  };
  globalThis.fetch = ((input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    calls.push({
      url,
      method: init?.method ?? 'GET',
      body: typeof init?.body === 'string' ? init.body : undefined,
    });
    if (url.endsWith('/api/agent-hub/fork')) {
      return Promise.resolve(
        new Response(
          JSON.stringify({ ok: true, session_id: 'fork-99', agent_id: 'omp' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      );
    }
    return Promise.resolve(
      new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
  }) as typeof fetch;

  try {
    assert(await handleAgentHubAction('jump', { sessionId: 's-1', agentId: 'omp' }));
    assertStrictEqual(jumps.length, 1);
    assertStrictEqual(jumps[0]?.sid, 's-1');

    assert(await handleAgentHubAction('fork', { sessionId: 's-1', agentId: 'omp', cwd: '/work' }));
    assertStrictEqual(jumps.length, 2);
    assertStrictEqual(jumps[1]?.sid, 'fork-99');

    assert(await handleAgentHubAction('wake-dag', { runId: 'run-7' }));
    assert(await handleAgentHubAction('rewind-retry', { runId: 'run-8' }));
    assert(await handleAgentHubAction('cancel', { runId: 'run-9', sessionId: 's-1' }));
    assert(await handleAgentHubAction('wake-dag', { runId: 'run-10', hostId: 'peer-gpu' }));
    assert(await handleAgentHubAction('rewind-retry', { runId: 'run-11', hostId: 'peer-gpu' }));

    const urls = calls.map((c) => `${c.method} ${c.url}`);
    assert(urls.includes('POST /api/agent-hub/fork'));
    assert(urls.includes('POST /api/runs/run-7/wake-dag'));
    assert(urls.includes('POST /api/runs/run-8/rewind-retry'));
    assert(urls.includes('POST /api/agent-hub/cancel'));
    assert(urls.includes('POST /api/agent-hub/run-action'));
  } finally {
    globalThis.fetch = origFetch;
    appHooks.jumpToAgentSession = origJump;
    setEnvConfigForTest(null);
    resetAgentHubForTest();
  }
});

Deno.test('fleet_attention_badge folds remote blocking items into topbar badge and detects remote-only attention', async () => {
  resetFleetAttentionBadgeForTest();
  const badge = makeMockEl('span', 'rs-inbox-badge');
  const btn = makeMockEl('button', 'rs-inbox-btn');
  const doc = makeMockDocument({ 'rs-inbox-badge': badge, 'rs-inbox-btn': btn });
  const origFetch = globalThis.fetch;
  globalThis.fetch = (() =>
    Promise.resolve(
      new Response(
        JSON.stringify({
          host_count: 2,
          items: [
            { is_self: true, kind: 'unread_turn' },
            { is_self: false, kind: 'permission' },
            { is_self: false, kind: 'unread_turn' },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )) as typeof fetch;

  await withBrowserEnv({ document: doc }, async () => {
    try {
      const parsed = parseFleetInboxSummary({
        host_count: 2,
        items: [{ is_self: false, kind: 'permission' }],
      });
      assertStrictEqual(parsed.remoteTotal, 1);
      assertStrictEqual(parsed.remoteBlocking, 1);

      applyCombinedAttentionBadge({ total: 0, blocking: 0, unread: 0 });
      await refreshFleetAttentionBadge(true);
      assertStrictEqual(badge.hidden, false);
      assertStrictEqual(badge.textContent, '2');
      assert(badge.classList.contains('is-blocking'));
      assert(btn.title.includes('2 hosts'));
      assertStrictEqual(hasRemoteOnlyAttention(), true);
    } finally {
      globalThis.fetch = origFetch;
      resetFleetAttentionBadgeForTest();
    }
  });
});

Deno.test('fleet_attention_badge deduplicates items and queues trailing forced refresh during in-flight poll', async () => {
  resetFleetAttentionBadgeForTest();
  const badge = makeMockEl('span', 'rs-inbox-badge');
  const btn = makeMockEl('button', 'rs-inbox-btn');
  const doc = makeMockDocument({ 'rs-inbox-badge': badge, 'rs-inbox-btn': btn });
  const origFetch = globalThis.fetch;

  let fetchCalls = 0;
  let resolveFirst!: (resp: Response) => void;
  globalThis.fetch = (() => {
    fetchCalls += 1;
    if (fetchCalls === 1) {
      return new Promise<Response>((resolve) => {
        resolveFirst = resolve;
      });
    }
    return Promise.resolve(
      new Response(
        JSON.stringify({
          host_count: 2,
          items: [
            { host_id: 'gpu', id: 'p-1', is_self: false, kind: 'permission' },
            { host_id: 'gpu', id: 'p-1', is_self: false, kind: 'permission' },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );
  }) as typeof fetch;

  await withBrowserEnv({ document: doc }, async () => {
    try {
      const deduped = parseFleetInboxSummary({
        host_count: 2,
        items: [
          { host_id: 'gpu', id: 'perm-1', is_self: false, kind: 'permission' },
          { host_id: 'gpu', id: 'perm-1', is_self: false, kind: 'permission' },
          { host_id: 'gpu', id: 'unread-1', is_self: false, kind: 'unread_turn' },
        ],
      });
      assertStrictEqual(deduped.remoteTotal, 2);
      assertStrictEqual(deduped.remoteBlocking, 1);
      assertStrictEqual(deduped.remoteUnread, 1);

      applyCombinedAttentionBadge({ total: 0, blocking: 0, unread: 0 });
      const firstPromise = refreshFleetAttentionBadge(true);
      // Forced refresh while poll #1 is in flight must queue a trailing fetch instead of dropping.
      const forcedWhileInFlight = refreshFleetAttentionBadge(true);
      assertStrictEqual(fetchCalls, 1);

      resolveFirst(
        new Response(
          JSON.stringify({
            host_count: 2,
            items: [
              { host_id: 'gpu', id: 'stale-1', is_self: false, kind: 'permission' },
              { host_id: 'gpu', id: 'stale-2', is_self: false, kind: 'unread_turn' },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      );
      const summary = await forcedWhileInFlight;
      await firstPromise;
      assertStrictEqual(fetchCalls, 2);
      assertStrictEqual(summary.remoteTotal, 1);
      assertStrictEqual(summary.remoteBlocking, 1);
      assertStrictEqual(badge.textContent, '1');
    } finally {
      globalThis.fetch = origFetch;
      resetFleetAttentionBadgeForTest();
    }
  });
});

Deno.test('agent_hub fences stale fork completion after modal close or jump and deduplicates submits', async () => {
  setEnvConfigForTest({ basePrefix: '', token: 'tok-123' });
  const origFetch = globalThis.fetch;
  const origJump = appHooks.jumpToAgentSession;
  const jumps: Array<{ agent: string | null; sid: string }> = [];
  let forkCalls = 0;
  let steerCalls = 0;
  let resolveFork!: (resp: Response) => void;
  let resolveSteer!: (resp: Response) => void;

  appHooks.jumpToAgentSession = (agent, rec) => {
    jumps.push({ agent, sid: rec.sessionId });
    return Promise.resolve();
  };
  globalThis.fetch = ((input: string | URL | Request) => {
    const url = String(input);
    if (url.endsWith('/api/agent-hub/fork')) {
      forkCalls++;
      return new Promise<Response>((resolve) => {
        resolveFork = resolve;
      });
    }
    if (url.endsWith('/api/agent-hub/steer')) {
      steerCalls++;
      return new Promise<Response>((resolve) => {
        resolveSteer = resolve;
      });
    }
    return Promise.resolve(new Response(JSON.stringify({ ok: true }), { status: 200 }));
  }) as typeof fetch;

  try {
    // 1. Start fork and attempt duplicate click while in flight -> only 1 POST issued.
    const forkAttrs = new Map<string, string>();
    const forkBtn = {
      disabled: false,
      setAttribute(k: string, v: string) {
        forkAttrs.set(k, v);
      },
      removeAttribute(k: string) {
        forkAttrs.delete(k);
      },
    } as unknown as HTMLButtonElement;

    const p1 = handleAgentHubAction('fork', { sessionId: 's-a', agentId: 'omp' }, forkBtn);
    const p2 = handleAgentHubAction('fork', { sessionId: 's-a', agentId: 'omp' }, forkBtn);
    assertStrictEqual(await p2, false);
    assertStrictEqual(forkCalls, 1);
    assertStrictEqual(forkBtn.disabled, true);

    // Close modal (or jump elsewhere) before fork resolves -> stale fork must NOT hijack jump.
    closeAgentHub();
    resolveFork(
      new Response(JSON.stringify({ ok: true, session_id: 'fork-stale', agent_id: 'omp' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    await p1;
    assertStrictEqual(jumps.length, 0);
    assertStrictEqual(forkBtn.disabled, false);

    // 2. Duplicate steer submit on the same form while in flight -> only 1 POST issued.
    const submitBtn = {
      disabled: false,
      setAttribute() {},
      removeAttribute() {},
    } as unknown as HTMLButtonElement;
    const inputEl = { value: 'focus on tests' } as HTMLInputElement;
    const form = {
      hidden: false,
      dataset: { hubSteerForm: 'session:s-a', sessionId: 's-a', agentId: 'omp' },
      querySelector(sel: string) {
        if (sel === '.rs-hub-steer-input') return inputEl;
        if (sel === 'button[type="submit"]') return submitBtn;
        return null;
      },
    } as unknown as HTMLFormElement;

    const s1 = submitAgentHubSteer(form);
    const s2 = submitAgentHubSteer(form);
    assertStrictEqual(await s2, false);
    assertStrictEqual(steerCalls, 1);
    assertStrictEqual(submitBtn.disabled, true);

    resolveSteer(
      new Response(JSON.stringify({ ok: true, mode: 'steered' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    assertStrictEqual(await s1, true);
    assertStrictEqual(submitBtn.disabled, false);
    assertStrictEqual(inputEl.value, '');
  } finally {
    globalThis.fetch = origFetch;
    appHooks.jumpToAgentSession = origJump;
    setEnvConfigForTest(null);
    resetAgentHubForTest();
  }
});

Deno.test(
  'agent_hub renders accessible loading shimmer on initial load and toggles is-loading on refresh',
  async () => {
    const shimmer = renderAgentHubLoadingShimmer();
    assert(shimmer.includes('class="rs-hub-shimmer"'));
    assert(shimmer.includes('role="status"'));
    assert(shimmer.includes('aria-label="Loading Agent Hub"'));
    assert(shimmer.includes('rs-hub-shimmer-row'));

    const body = makeMockEl('div', 'rs-agent-hub-body');
    const doc = makeMockDocument({ 'rs-agent-hub-body': body });
    const origFetch = globalThis.fetch;
    let resolveFetch!: (resp: Response) => void;
    globalThis.fetch = (() =>
      new Promise<Response>((resolve) => {
        resolveFetch = resolve;
      })) as typeof fetch;

    setEnvConfigForTest({ basePrefix: '', token: '' });
    try {
      await withBrowserEnv({ document: doc }, async () => {
        resetAgentHubForTest();
        const p1 = refreshAgentHubPartial('all');
        assert(body.innerHTML.includes('rs-hub-shimmer'));
        assertStrictEqual(body.classList.contains('is-loading'), true);

        resolveFetch(
          new Response(
            '<div class="rs-agent-hub-content" data-active-count="2">loaded</div>',
            { status: 200, headers: { 'Content-Type': 'text/html' } },
          ),
        );
        assertStrictEqual(await p1, true);
        assertStrictEqual(body.classList.contains('is-loading'), false);
        assert(body.innerHTML.includes('loaded'));

        // Simulate existing rendered content: second refresh preserves DOM and toggles is-loading.
        const existing = makeMockEl('div');
        existing.classList.add('rs-agent-hub-content');
        body.appendChild(existing);
        const p2 = refreshAgentHubPartial('active');
        assertStrictEqual(body.classList.contains('is-loading'), true);
        assert(!body.innerHTML.includes('rs-hub-shimmer'));

        resolveFetch(
          new Response(
            '<div class="rs-agent-hub-content" data-active-count="1">refreshed</div>',
            { status: 200, headers: { 'Content-Type': 'text/html' } },
          ),
        );
        assertStrictEqual(await p2, true);
        assertStrictEqual(body.classList.contains('is-loading'), false);
      });
    } finally {
      globalThis.fetch = origFetch;
      setEnvConfigForTest(null);
      resetAgentHubForTest();
    }
  },
);

Deno.test(
  'agent_hub refreshes partial on failed cancel so stale folded run_id is cleared',
  async () => {
    const body = makeMockEl('div', 'rs-agent-hub-body');
    const feedback = makeMockEl('div', 'rs-agent-hub-feedback');
    const dlg = makeMockEl('dialog', 'rs-agent-hub-dialog') as unknown as HTMLDialogElement & {
      open: boolean;
    };
    dlg.open = true;
    const doc = makeMockDocument({
      'rs-agent-hub-body': body,
      'rs-agent-hub-feedback': feedback,
      'rs-agent-hub-dialog': dlg as unknown as ReturnType<typeof makeMockEl>,
    });

    const origFetch = globalThis.fetch;
    const seenUrls: string[] = [];
    globalThis.fetch = ((input: string | URL | Request) => {
      const url = typeof input === 'string'
        ? input
        : input instanceof URL
        ? input.toString()
        : input.url;
      seenUrls.push(url);
      if (url.includes('/api/agent-hub/cancel')) {
        return Promise.resolve(
          new Response(JSON.stringify({ error: 'run already completed' }), {
            status: 409,
            headers: { 'Content-Type': 'application/json' },
          }),
        );
      }
      return Promise.resolve(
        new Response('<div class="rs-agent-hub-content" data-active-count="0">fresh</div>', {
          status: 200,
          headers: { 'Content-Type': 'text/html' },
        }),
      );
    }) as typeof fetch;

    setEnvConfigForTest({ basePrefix: '', token: '' });
    try {
      await withBrowserEnv({ document: doc }, async () => {
        resetAgentHubForTest();
        const ok = await handleAgentHubAction('cancel', {
          sessionId: 'sess-1',
          runId: 'run-stale',
        });
        assertStrictEqual(ok, false);
        // Allow microtask refresh to settle.
        await new Promise((r) => setTimeout(r, 10));
        assert(seenUrls.some((u) => u.includes('/api/agent-hub/cancel')));
        assert(
          seenUrls.some((u) => u.includes('/partials/agent-hub')),
          `expected failed cancel to trigger partial refresh, got: ${seenUrls.join(', ')}`,
        );
      });
    } finally {
      globalThis.fetch = origFetch;
      setEnvConfigForTest(null);
      resetAgentHubForTest();
    }
  },
);
