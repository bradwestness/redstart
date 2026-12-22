/// <reference lib="deno.ns" />
import { attachBrowserFiles } from '@rs/attachments';
import { dispatchPrompt } from '@rs/composer';
import { startNewSession } from '@rs/history';
import { restoreDraft, saveCurrentDraft, saveDraft, saveSessionCache } from '@rs/plan';
import { editQueuedPrompt, enqueuePrompt } from '@rs/queue';
import { applySessionCatalog } from '@rs/sessions';
import { appHooks, state } from '@rs/state';
import {
  bindTimelineScrollTracking,
  renderTimeline,
  resetTimelineScrollTracking,
  syncTimelinePinnedBottom,
} from '@rs/timeline';
import {
  refreshUnifiedSessions,
  renderUnifiedSessionsInto,
  resetUnifiedMenuForTest,
  setUnifiedFilterTab,
} from '@rs/unified_menu';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('startNewSession surfaces immediately in Live tab and survives catalog sync while drafting', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const titleEl = makeMockEl('span', 'rs-session-title');
  const timelineEl = makeMockEl('div', 'rs-timeline');
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const doc = makeMockDocument({
    'rs-session-list': listEl,
    'rs-session-title': titleEl,
    'rs-timeline': timelineEl,
    'rs-prompt-input': inputEl,
  });

  const fakeWs = {
    readyState: 1,
    send: (_data: string) => {},
  } as unknown as WebSocket;

  await withBrowserEnv(
    {
      document: doc,
      WebSocket: { OPEN: 1 },
      location: { origin: 'http://127.0.0.1:9123', hostname: '127.0.0.1' },
    },
    async () => {
      state.ws = fakeWs;
      state.activeAgentId = 'claude';
      state.agents = [{ id: 'claude', label: 'Claude Code' }];
      state.cwd = '/repo/redstart';

      const fleetPayload = {
        self_host_id: 'self',
        self_host_name: 'workstation',
        host_count: 1,
        reachable_hosts: 1,
        has_multiple_hosts: false,
        hosts: [{ host_id: 'self', host_name: 'workstation', is_self: true, reachable: true }],
        agents: [{ id: 'claude', label: 'Claude Code' }],
        sessions: [
          {
            host_id: 'self',
            host_name: 'workstation',
            host_web_url: '',
            host_ws_url: '',
            is_self: true,
            agent_id: 'claude',
            agent_label: 'Claude Code',
            session_id: 's-old',
            title: 'Old work',
            cwd: '/repo/redstart',
            updated_at: 1700000000,
            pinned: false,
            archived: false,
            live_state: null,
          },
        ],
        errors: [],
      };

      await withApiClient(
        {
          rpcCall: (<T>(method: string) => {
            if (method === 'session/new') {
              return Promise.resolve({ sessionId: 's-brand-new', configOptions: [] } as T);
            }
            return Promise.resolve({} as T);
          }) as typeof import('@rs/api').rpcCall,
          get: (<T>(path: string) => {
            if (path.startsWith('/api/fleet/sessions')) return Promise.resolve(fleetPayload as T);
            if (path.startsWith('/api/sessions')) {
              return Promise.resolve(
                { sessions: [{ session_id: 's-old', title: 'Old work' }], active_turns: [] } as T,
              );
            }
            return Promise.resolve({} as T);
          }) as typeof import('@rs/api').apiGet,
          post: (<T>() => Promise.resolve({} as T)) as typeof import('@rs/api').apiPost,
        },
        async () => {
          setUnifiedFilterTab('recent');
          await refreshUnifiedSessions({ force: true });

          const newId = await startNewSession('/repo/redstart');
          assert.strictEqual(newId, 's-brand-new');

          assert.strictEqual(
            state.sessions.find((s) => s.sessionId === 's-brand-new')?.liveState,
            'live_local',
          );
          assert.ok(renderUnifiedSessionsInto(listEl as unknown as HTMLElement));
          assert.ok(
            listEl.innerHTML.includes('data-session-id="s-brand-new"'),
            `expected new session in Live tab menu, got: ${listEl.innerHTML}`,
          );

          inputEl.value = 'work in progress prompt';
          saveCurrentDraft();
          state.sessionId = 's-old';
          applySessionCatalog(
            { sessions: [{ session_id: 's-old', title: 'Old work' }], active_turns: [] },
            'claude',
          );
          assert.ok(
            state.sessions.some((s) => s.sessionId === 's-brand-new'),
            'drafted new session must survive applySessionCatalog after switching away',
          );
          assert.ok(renderUnifiedSessionsInto(listEl as unknown as HTMLElement));
          assert.ok(
            listEl.innerHTML.includes('data-session-id="s-brand-new"'),
            'drafted new session must stay visible in Live tab after switching away',
          );
        },
      );
    },
  );
  resetAllClientState();
  resetUnifiedMenuForTest();
});

Deno.test('timeline scroll tracking ignores stale scrollTop from previous taller session and stays pinned on async growth', async () => {
  resetAllClientState();
  const tl = makeMockEl('div', 'rs-timeline');
  tl.clientHeight = 600;
  tl.scrollHeight = 9600;
  tl.scrollTop = 9000;
  const doc = makeMockDocument({ 'rs-timeline': tl });
  const origCreate = doc.createElement;
  doc.createElement = (tag: string) => {
    const el = origCreate(tag);
    if (tag.toLowerCase() === 'template') {
      (el as unknown as { content: { children: unknown[] } }).content = { children: [] };
    }
    return el;
  };
  let jumpUpdates = 0;

  await withBrowserEnv(
    {
      document: doc,
      requestAnimationFrame: (cb: (t: number) => void) => {
        cb(16);
        return 1;
      },
      cancelAnimationFrame: () => {},
    },
    () => {
      withAppHooks({
        updateJumpLatestBtn: () => {
          jumpUpdates += 1;
        },
      }, () => {
        state.isPinnedToBottom = true;
        bindTimelineScrollTracking(() => {
          jumpUpdates += 1;
        });

        state.sessionId = 'sess-shorter';
        state.items = [
          { type: 'user', body: 'Short question' },
          { type: 'agent', thought: '', body: 'Short answer' },
        ];
        tl.scrollHeight = 2400;
        tl.scrollTop = 1800;
        renderTimeline(true);
        resetTimelineScrollTracking(tl as unknown as HTMLElement);

        tl.scrollHeight = 2600;
        tl.scrollTop = 1800;
        tl.dispatchEvent({ type: 'scroll' });
        assert.strictEqual(
          state.isPinnedToBottom,
          true,
          'shorter newly opened session must NOT unpin due to stale scrollTop from previous session',
        );

        tl.scrollHeight = 3400;
        tl.dispatchEvent({ type: 'load' });
        assert.strictEqual(tl.scrollTop, 3400);

        tl.scrollHeight = 3900;
        syncTimelinePinnedBottom();
        assert.strictEqual(tl.scrollTop, 3900);

        state.autoScrollingUntil = 0;
        tl.dispatchEvent({ type: 'wheel', deltaY: -120 });
        tl.scrollTop = 1200;
        tl.dispatchEvent({ type: 'scroll' });
        assert.strictEqual(state.isPinnedToBottom, false, 'explicit user wheel-up must unpin');
        assert.ok(jumpUpdates > 0);

        state.isReplaying = true;
        state.sessionCache.clear();
        saveSessionCache();
        assert.strictEqual(state.sessionCache.size, 0, 'must not cache mid-replay scroll position');
        appHooks.syncTimelinePinnedBottom();
      });
    },
  );
  resetAllClientState();
});

Deno.test('drafts are agent-scoped, prune whitespace-only text, and enforce LRU cap without leaking across agents', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const doc = makeMockDocument({
    'rs-session-list': listEl,
    'rs-prompt-input': inputEl,
  });

  await withBrowserEnv(
    {
      document: doc,
      WebSocket: { OPEN: 1 },
      location: { origin: 'http://127.0.0.1:9123', hostname: '127.0.0.1' },
    },
    () => {
      state.activeAgentId = 'claude';
      state.agents = [
        { id: 'claude', label: 'Claude Code' },
        { id: 'codex', label: 'Codex' },
      ];
      state.sessionId = 's-claude-draft';

      // Whitespace-only text with no attachments must not create a draft.
      inputEl.value = '   \n\t  ';
      saveCurrentDraft();
      assert.strictEqual(state.drafts.has('s-claude-draft'), false);

      // Non-empty draft records activeAgentId.
      inputEl.value = 'claude wip draft';
      saveCurrentDraft();
      assert.strictEqual(state.drafts.get('s-claude-draft')?.agentId, 'claude');

      // Switching to codex clears state.sessions; codex catalog sync must NOT resurrect claude's draft.
      state.activeAgentId = 'codex';
      state.sessionId = 's-codex-1';
      state.sessions = [];
      applySessionCatalog(
        { sessions: [{ session_id: 's-codex-1', title: 'Codex session' }], active_turns: [] },
        'codex',
      );
      assert.strictEqual(
        state.sessions.some((s) => s.sessionId === 's-claude-draft'),
        false,
        'claude draft must not leak into codex sessions',
      );

      // Switching back to claude restores preservation of claude's draft on claude's catalog sync.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-other';
      state.sessions = [];
      applySessionCatalog(
        { sessions: [{ session_id: 's-claude-other', title: 'Claude other' }], active_turns: [] },
        'claude',
      );
      assert.strictEqual(
        state.sessions.some((s) => s.sessionId === 's-claude-draft'),
        true,
        'claude draft must still be preserved when syncing claude catalog',
      );

      // LRU eviction caps state.drafts at 20 entries and refreshes touched entries.
      state.drafts.clear();
      for (let i = 0; i < 20; i += 1) {
        saveDraft(`s-${i}`, { text: `draft ${i}`, images: [], files: [], agentId: 'claude' });
      }
      // Refresh s-0 so s-1 becomes the oldest.
      saveDraft('s-0', { text: 'refreshed 0', images: [], files: [], agentId: 'claude' });
      for (let i = 20; i < 25; i += 1) {
        saveDraft(`s-${i}`, { text: `draft ${i}`, images: [], files: [], agentId: 'claude' });
      }
      assert.strictEqual(state.drafts.size, 20);
      assert.strictEqual(
        state.drafts.has('s-0'),
        true,
        'recently refreshed draft must survive LRU',
      );
      for (let i = 1; i <= 5; i += 1) {
        assert.strictEqual(state.drafts.has(`s-${i}`), false, `s-${i} should be evicted by LRU`);
      }
      assert.strictEqual(state.drafts.has('s-24'), true);
    },
  );
  resetAllClientState();
  resetUnifiedMenuForTest();
});

Deno.test('async draft restoration preserves origin agentId across agent switches without leaking', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const inputEl = makeMockEl('textarea', 'rs-prompt-input');
  const timelineEl = makeMockEl('div', 'rs-timeline');
  const doc = makeMockDocument({
    'rs-session-list': listEl,
    'rs-prompt-input': inputEl,
    'rs-timeline': timelineEl,
  });

  const switchToCodex = (): void => {
    state.activeAgentId = 'codex';
    state.sessionId = 's-codex-1';
    state.sessions = [];
  };
  const assertNoCodexLeak = (sid: string, label: string): void => {
    applySessionCatalog(
      { sessions: [{ session_id: 's-codex-1', title: 'Codex' }], active_turns: [] },
      'codex',
    );
    assert.strictEqual(
      state.sessions.some((s) => s.sessionId === sid),
      false,
      `${label}: claude session ${sid} must not leak into codex catalog`,
    );
  };

  await withBrowserEnv(
    {
      document: doc,
      WebSocket: { OPEN: 1 },
      location: { origin: 'http://127.0.0.1:9123', hostname: '127.0.0.1' },
      fetch: ((_url: unknown, init?: { method?: string }) => {
        if (init?.method === 'DELETE') {
          switchToCodex();
          return Promise.resolve({
            ok: true,
            status: 200,
            text: () => Promise.resolve(JSON.stringify({ text: 'Edited queued prompt' })),
          });
        }
        return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve('{}') });
      }) as typeof fetch,
    },
    async () => {
      state.agents = [
        { id: 'claude', label: 'Claude Code' },
        { id: 'codex', label: 'Codex' },
      ];

      // 1. dispatchPrompt fails ensureSessionConnectedForSend after switching to codex.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-conn';
      await withAppHooks(
        {
          ensureSessionConnectedForSend: () => {
            switchToCodex();
            return Promise.resolve(false);
          },
        },
        async () => {
          await dispatchPrompt({ text: 'Refactor auth' });
        },
      );
      assert.strictEqual(state.drafts.get('s-claude-conn')?.agentId, 'claude');
      assert.strictEqual(state.drafts.get('s-claude-conn')?.text, 'Refactor auth');
      assertNoCodexLeak('s-claude-conn', 'ensureSessionConnectedForSend failure');
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-conn';
      restoreDraft('s-claude-conn');
      assert.strictEqual(inputEl.value, 'Refactor auth');

      // 2. dispatchPrompt hits transient busy error after switching to codex.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-busy';
      state.drafts.clear();
      await withAppHooks(
        { ensureSessionConnectedForSend: () => Promise.resolve(true) },
        async () => {
          await withApiClient(
            {
              rpcCall: (<T>() => {
                switchToCodex();
                return Promise.reject(new Error('session is busy')) as Promise<T>;
              }) as typeof import('@rs/api').rpcCall,
            },
            async () => {
              await dispatchPrompt({ text: 'Retry busy prompt' });
            },
          );
        },
      );
      assert.strictEqual(state.drafts.get('s-claude-busy')?.agentId, 'claude');
      assert.strictEqual(state.drafts.get('s-claude-busy')?.text, 'Retry busy prompt');
      assertNoCodexLeak('s-claude-busy', 'transient busy rollback');

      // 3. enqueuePrompt fails POST /api/queue after switching to codex.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-enq';
      state.drafts.clear();
      await withApiClient(
        {
          post: (<T>() => {
            switchToCodex();
            return Promise.reject(new Error('network down')) as Promise<T>;
          }) as typeof import('@rs/api').apiPost,
        },
        async () => {
          await enqueuePrompt('s-claude-enq', { text: 'Queued prompt rollback' });
        },
      );
      assert.strictEqual(state.drafts.get('s-claude-enq')?.agentId, 'claude');
      assert.strictEqual(state.drafts.get('s-claude-enq')?.text, 'Queued prompt rollback');
      assertNoCodexLeak('s-claude-enq', 'enqueuePrompt failure');

      // 4. editQueuedPrompt resolves DELETE after switching to codex.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-edit';
      state.drafts.clear();
      state.promptQueues.set('s-claude-edit', [
        {
          id: '42',
          text: 'Edited queued prompt',
          displayLabel: 'Edited queued prompt',
          images: [],
          files: [],
        },
      ]);
      await editQueuedPrompt('s-claude-edit', '42');
      assert.strictEqual(state.drafts.get('s-claude-edit')?.agentId, 'claude');
      assert.strictEqual(state.drafts.get('s-claude-edit')?.text, 'Edited queued prompt');
      assertNoCodexLeak('s-claude-edit', 'editQueuedPrompt after switch');
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-edit';
      restoreDraft('s-claude-edit');
      assert.strictEqual(inputEl.value, 'Edited queued prompt');

      // 5. attachBrowserFiles updates an unscoped draft using captured origin agentId.
      state.activeAgentId = 'claude';
      state.sessionId = 's-claude-attach';
      state.drafts.clear();
      state.drafts.set('s-claude-attach', { text: 'existing', images: [], files: [] });
      let triggerOnload: (() => void) | null = null;
      await withBrowserEnv(
        {
          FileReader: class {
            result: string | null = 'hello file';
            onload: (() => void) | null = null;
            readAsText(): void {
              triggerOnload = () => this.onload?.();
            }
          },
        },
        () => {
          attachBrowserFiles([
            { name: 'notes.txt', type: 'text/plain', size: 10 } as unknown as File,
          ]);
          switchToCodex();
          triggerOnload?.();
        },
      );
      assert.strictEqual(state.drafts.get('s-claude-attach')?.agentId, 'claude');
      assert.strictEqual(state.drafts.get('s-claude-attach')?.files.length, 1);
      assertNoCodexLeak('s-claude-attach', 'attachBrowserFiles unscoped prev draft');
    },
  );
  resetAllClientState();
  resetUnifiedMenuForTest();
});
