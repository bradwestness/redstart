import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';
import {
  formatCliResumeCommand,
  resetExternalCliBannerForTest,
  syncExternalCliBanner,
} from '@rs/external_cli_banner';
import { selectSession } from '@rs/history';
import { saveSessionCache } from '@rs/plan';
import { getSessionStoreState } from '@rs/session_store';
import { state } from '@rs/state';
import { hasAnyActiveStreamReveal, resolveSmoothedAgentBody } from '@rs/stream_smooth';
import { renderTimeline } from '@rs/timeline';

Deno.test('formatCliResumeCommand maps local agents, rejects remote/control chars, and shell-quotes', () => {
  assertStrictEqual(
    formatCliResumeCommand('agy', 'da9d34bc-c98d-454a-a48f-4ead4304b0c9'),
    'agy -r da9d34bc-c98d-454a-a48f-4ead4304b0c9',
  );
  assertStrictEqual(formatCliResumeCommand('OMP', 'sess_123'), 'omp -r sess_123');
  assertStrictEqual(formatCliResumeCommand('claude', 'abc-123'), 'claude --resume abc-123');
  assertStrictEqual(
    formatCliResumeCommand('claude-agent-acp', 'abc-123'),
    'claude --resume abc-123',
  );
  assertStrictEqual(formatCliResumeCommand('codex-acp', 'thread_9'), 'codex resume thread_9');
  assertStrictEqual(formatCliResumeCommand('gemini', 'gem-1'), 'gemini --resume gem-1');
  assertStrictEqual(formatCliResumeCommand('qwen', 'q-42'), 'qwen --resume q-42');
  assertStrictEqual(formatCliResumeCommand('opencode', 'oc:7'), 'opencode -s oc:7');
  assertStrictEqual(
    formatCliResumeCommand('goose', 'g-1'),
    'goose session --resume --name g-1',
  );

  assertStrictEqual(formatCliResumeCommand('remote_gpu_agy_1a2b', 's1'), null);
  assertStrictEqual(formatCliResumeCommand('custom-agent', 's1'), null);
  assertStrictEqual(formatCliResumeCommand('', 's1'), null);
  assertStrictEqual(formatCliResumeCommand('agy', '   '), null);
  assertStrictEqual(formatCliResumeCommand('agy', 's1\nrm -rf /'), null);
  assertStrictEqual(formatCliResumeCommand('agy', 's1\rwhoami'), null);
  assertStrictEqual(formatCliResumeCommand('agy', 's1\u2028evil'), null);
  assertStrictEqual(formatCliResumeCommand('agy', 's1\u202Eevil'), null);
  assertStrictEqual(formatCliResumeCommand('claude', '--dangerously-skip-permissions'), null);
  assertStrictEqual(
    formatCliResumeCommand('codex', '--dangerously-bypass-approvals-and-sandbox'),
    null,
  );
  assertStrictEqual(formatCliResumeCommand('gemini', '--yolo'), null);
  assertStrictEqual(formatCliResumeCommand('agy', '-r'), null);
  assertStrictEqual(formatCliResumeCommand('agy', 'a'.repeat(257)), null);

  assertStrictEqual(
    formatCliResumeCommand('agy', 'foo bar; rm -rf /'),
    "agy -r 'foo bar; rm -rf /'",
  );
  assertStrictEqual(
    formatCliResumeCommand('omp', "it's$(evil)"),
    "omp -r 'it'\\''s$(evil)'",
  );
});

Deno.test('external CLI ownership banner shows for live_external, copies resume cmd, refreshes, and hides on dismiss or local prompt', async () => {
  resetAllClientState();
  resetExternalCliBannerForTest();

  const banner = makeMockEl('div', 'rs-external-cli-banner');
  banner.hidden = true;
  const refreshBtn = makeMockEl('button', 'rs-ext-cli-refresh-btn');
  const copyBtn = makeMockEl('button', 'rs-ext-cli-copy-btn');
  copyBtn.hidden = true;
  const dismissBtn = makeMockEl('button', 'rs-ext-cli-dismiss-btn');

  let copiedText = '';
  let snapshotRefreshed = 0;
  let sessionsRefreshed = 0;

  const doc = makeMockDocument({
    'rs-external-cli-banner': banner,
    'rs-ext-cli-refresh-btn': refreshBtn,
    'rs-ext-cli-copy-btn': copyBtn,
    'rs-ext-cli-dismiss-btn': dismissBtn,
  });

  await withBrowserEnv(
    {
      document: doc,
      navigator: {
        clipboard: {
          writeText: (text: string) => {
            copiedText = text;
            return Promise.resolve();
          },
        },
      },
    },
    () =>
      withAppHooks(
        {
          refreshCurrentSessionSnapshotSilently: () => {
            snapshotRefreshed += 1;
            return Promise.resolve();
          },
          refreshSessions: () => {
            sessionsRefreshed += 1;
            return Promise.resolve(true);
          },
        },
        async () => {
          state.activeAgentId = 'omp';
          state.sessionId = 'ext-1';
          state.sessions = [{ sessionId: 'ext-1', liveState: 'live_external', cwd: '/repo' }];

          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, false, 'banner must show for live_external session');
          assertStrictEqual(copyBtn.hidden, false, 'copy resume button must show for omp');
          assertStrictEqual(copyBtn.dataset.resumeCmd, 'omp -r ext-1');

          copyBtn.dispatchEvent({ type: 'click', target: copyBtn });
          await Promise.resolve();
          assertStrictEqual(
            copiedText,
            'omp -r ext-1',
            'copy button must copy formatted CLI resume command',
          );

          refreshBtn.dispatchEvent({ type: 'click', target: refreshBtn });
          await Promise.resolve();
          assertStrictEqual(snapshotRefreshed, 1, 'refresh button must reload snapshot');
          assertStrictEqual(sessionsRefreshed, 1, 'refresh button must refresh sessions');

          // Sending a prompt in Redstart hides the warning banner for this session.
          state.localPromptSessions.set('ext-1', 1);
          syncExternalCliBanner();
          assertStrictEqual(
            banner.hidden,
            true,
            'banner must hide once user sends a local prompt',
          );

          // Clearing localPromptSessions shows it again; active generation hides it.
          state.localPromptSessions.delete('ext-1');
          state.isGenerating = true;
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, true, 'banner must hide while generating');
          state.isGenerating = false;
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, false);

          // Switching from ext-1 (just copied) to ext-2 must reset Copied label immediately.
          copyBtn.dispatchEvent({ type: 'click', target: copyBtn });
          await Promise.resolve();
          assert(copyBtn.innerHTML.includes('Copied'));
          state.sessionId = 'ext-1b';
          state.sessions.push({ sessionId: 'ext-1b', liveState: 'live_external', cwd: '/repo' });
          syncExternalCliBanner();
          assert(
            !copyBtn.innerHTML.includes('Copied'),
            'switching external sessions must clear stale Copied state',
          );
          assertStrictEqual(copyBtn.dataset.resumeCmd, 'omp -r ext-1b');

          // Explicit idle state in state.sessions must override stale unifiedPayload live_external.
          state.sessionId = 'ext-1';
          state.sessions[0] = { sessionId: 'ext-1', liveState: 'idle', cwd: '/repo' };
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, true, 'explicit idle state must hide banner');
          state.sessions[0] = { sessionId: 'ext-1', liveState: 'live_external', cwd: '/repo' };
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, false);

          dismissBtn.dispatchEvent({ type: 'click', target: dismissBtn });
          assertStrictEqual(banner.hidden, true, 'dismiss button must hide banner');
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, true, 'dismissed session stays hidden on re-sync');

          // Remote tunnel agent hides copy button while still warning about live_external.
          state.activeAgentId = 'remote_gpu_omp_1a2b';
          state.sessionId = 'ext-2';
          state.sessions.push({ sessionId: 'ext-2', liveState: 'live_external', cwd: '/repo' });
          syncExternalCliBanner();
          assertStrictEqual(banner.hidden, false);
          assertStrictEqual(
            copyBtn.hidden,
            true,
            'remote agent must hide local terminal resume button',
          );
          resetExternalCliBannerForTest();
        },
      ),
  );
});

Deno.test('seeded stream_smooth does not re-stream already-seen paragraphs on session switch and still paces new deltas', async () => {
  resetAllClientState();
  const rafs: Array<FrameRequestCallback> = [];
  await withBrowserEnv(
    {
      requestAnimationFrame: (cb: FrameRequestCallback) => {
        rafs.push(cb);
        return rafs.length;
      },
      cancelAnimationFrame: () => {},
      performance: { now: () => 1000 },
    },
    () => {
      const existing =
        'First paragraph already seen before switching sessions. Second sentence also already seen.';
      const seeded = resolveSmoothedAgentBody('s1:a:1', existing, true, () => {}, existing.length);
      assertStrictEqual(
        seeded.renderedBody,
        existing,
        'seeded streaming mount must show 100% of existing text immediately',
      );
      assertStrictEqual(
        rafs.length,
        0,
        'seeded mount with no new backlog must not schedule typewriter rAF',
      );
      assertStrictEqual(hasAnyActiveStreamReveal(), false);

      // New live tokens appended afterward still glide smoothly instead of snapping back to 0.
      const extended = `${existing} Newly streamed delta words arriving live over WebSocket.`;
      const next = resolveSmoothedAgentBody('s1:a:1', extended, true, () => {});
      assertStrictEqual(
        next.renderedBody,
        existing,
        'new delta starts smoothly from seeded offset, not char 0',
      );
      assert(rafs.length > 0, 'new live delta schedules smooth reveal rAF');

      // Surrogate pair boundary alignment: index 4 splits '🚀' in 'Hi 🚀 world', must step back to 3.
      const emojiText = 'Hi 🚀 world';
      const aligned = resolveSmoothedAgentBody('s2:a:1', emojiText, true, () => {}, 4);
      assertStrictEqual(aligned.renderedBody, 'Hi ', 'seed must not split UTF-16 surrogate pair');
    },
  );
});

Deno.test('selectSession does not re-stream cached active turn and restores saved scroll position + post-layout rAF', async () => {
  resetAllClientState();
  const tl = makeMockEl('div', 'rs-timeline');
  tl.clientHeight = 500;
  tl.scrollHeight = 2000;
  tl.scrollTop = 640;

  const doc = makeMockDocument({
    'rs-timeline': tl,
    'rs-session-title': makeMockEl('strong', 'rs-session-title'),
    'rs-live-progress': makeMockEl('div', 'rs-live-progress'),
    'rs-jump-latest-btn': makeMockEl('button', 'rs-jump-latest-btn'),
  });
  const origCreate = doc.createElement;
  doc.createElement = (tag: string) => {
    const el = origCreate(tag);
    if (tag.toLowerCase() === 'template') {
      Object.assign(el, { content: { children: [] } });
    }
    return el;
  };

  const rafQueue = new Map<number, FrameRequestCallback>();
  let nextRafId = 1;
  let cancelledRafs = 0;

  await withBrowserEnv(
    {
      document: doc,
      requestAnimationFrame: (cb: FrameRequestCallback) => {
        const id = nextRafId++;
        rafQueue.set(id, cb);
        return id;
      },
      cancelAnimationFrame: (id: number) => {
        if (rafQueue.delete(id)) cancelledRafs += 1;
      },
    },
    () =>
      withApiClient(
        {
          get: <T>() => Promise.resolve({} as T),
          post: <T>(path: string) => {
            if (path.includes('/open')) {
              return Promise.resolve({
                cwd: '/repo',
                loaded_from_agent: true,
                items: [
                  { kind: 'user', body: 'Hello' },
                  {
                    kind: 'agent',
                    body: 'Already seen paragraph one.\n\nAlready seen paragraph two.',
                  },
                ],
                active_turn: { agent_id: 'agy', session_id: 's-active', label: 'Responding…' },
              } as T);
            }
            return Promise.resolve({} as T);
          },
        },
        async () => {
          state.ws = { readyState: 1 } as WebSocket;
          state.activeAgentId = 'agy';
          state.sessionId = 's-active';
          state.isPinnedToBottom = false;
          state.items = [
            { type: 'user', body: 'Hello' },
            {
              type: 'agent',
              thought: '',
              body: 'Already seen paragraph one.\n\nAlready seen paragraph two.',
            },
          ];
          renderTimeline(true);
          tl.scrollTop = 640;
          saveSessionCache();

          const saved = state.sessionCache.get('s-active');
          assert(
            Boolean(saved && saved.scrollTop === 640 && saved.isPinnedToBottom === false),
            'cache must retain scrollTop',
          );

          // Switch away then switch back while an active turn is marked for s-active.
          state.sessionId = 's-other';
          state.isPinnedToBottom = true;
          tl.scrollTop = 1500;
          state.activeTurns.set('s-active', {
            agent_id: 'agy',
            session_id: 's-active',
            label: 'Responding…',
          });
          rafQueue.clear();
          cancelledRafs = 0;

          const loadBefore = getSessionStoreState().loadGen;
          await selectSession({ sessionId: 's-active', cwd: '/repo', title: 'Active' }, false);
          assert(getSessionStoreState().loadGen > loadBefore);

          // Must NOT have started a typewriter re-stream from char 0.
          assertStrictEqual(
            hasAnyActiveStreamReveal(),
            false,
            'switching back to cached active session must not re-stream existing text',
          );
          // Must have preserved unpinned scrollTop cleanly without being wiped to 1500 or 0.
          assertStrictEqual(state.isPinnedToBottom, false);
          assertStrictEqual(
            tl.scrollTop,
            640,
            'unpinned scrollTop must be restored cleanly on session switch',
          );
          // Post-layout rAF must remain scheduled (not cancelled by resetTimelineScrollTracking!).
          assert(
            rafQueue.size >= 1,
            'post-layout scroll restore rAF must stay armed after cached switch',
          );
          assertStrictEqual(
            cancelledRafs,
            0,
            'resetTimelineScrollTracking must run before renderTimeline, not cancel its rAF',
          );

          // Flush post-layout rAF and confirm scrollTop remains 640.
          for (const cb of Array.from(rafQueue.values())) cb(16);
          assertStrictEqual(tl.scrollTop, 640);
        },
      ),
  );
});
