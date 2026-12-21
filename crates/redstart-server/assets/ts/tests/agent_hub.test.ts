import { assert, assertStrictEqual } from './assert.ts';
import {
  buildAgentHubPartialUrl,
  closeAgentHub,
  handleAgentHubAction,
  isAgentHubShortcut,
  resetAgentHubForTest,
  submitAgentHubSteer,
} from '@rs/agent_hub';
import { setEnvConfigForTest } from '@rs/dom';
import { appHooks } from '@rs/state';

Deno.test('agent_hub builds filter/session partial URLs and recognizes Alt+A shortcut', () => {
  setEnvConfigForTest({ basePrefix: '/acp', token: '' });
  try {
    assertStrictEqual(
      buildAgentHubPartialUrl('dag', 'sess-1'),
      '/acp/partials/agent-hub?filter=dag&session_id=sess-1',
    );
    assertStrictEqual(
      buildAgentHubPartialUrl('all', null),
      '/acp/partials/agent-hub?filter=all',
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

    const urls = calls.map((c) => `${c.method} ${c.url}`);
    assert(urls.includes('POST /api/agent-hub/fork'));
    assert(urls.includes('POST /api/runs/run-7/wake-dag'));
    assert(urls.includes('POST /api/runs/run-8/rewind-retry'));
    assert(urls.includes('POST /api/agent-hub/cancel'));
  } finally {
    globalThis.fetch = origFetch;
    appHooks.jumpToAgentSession = origJump;
    setEnvConfigForTest(null);
    resetAgentHubForTest();
  }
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
