/// <reference lib="deno.ns" />
import { formatRpcErrorMessage } from '@rs/api';
import { TRANSIENT_BUSY_RE } from '@rs/composer';
import { handleElicitationMessage, respondElicitation } from '@rs/elicitation';
import { clearSessionActiveTurn, setSessionActiveTurn, syncActiveTurns } from '@rs/plan';
import {
  initSessionHandoffUi,
  openHandoffDialog,
  parseSessionHandoffResult,
  resetSessionHandoffForTest,
} from '@rs/session_handoff';
import { refreshSessions, resetSessionsUiForTest, respondPermission } from '@rs/sessions';
import { state } from '@rs/state';
import { tabStatusState } from '@rs/tab_status';
import { bindTimelineScrollTracking, setLiveActivity } from '@rs/timeline';
import type { ElicitationTimelineItem, PermissionTimelineItem } from '@rs/types';
import {
  refreshUnifiedSessions,
  renderUnifiedSessionsInto,
  resetUnifiedMenuForTest,
  setUnifiedFilterTab,
} from '@rs/unified_menu';
import { connectAgent, ensureSessionConnectedForSend } from '@rs/ws';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

class MockWs {
  static readonly OPEN = 1;
  static readonly CLOSED = 3;
  static instances: MockWs[] = [];
  readyState = 1;
  onopen: (() => void | Promise<void>) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  constructor(_url?: string) {
    MockWs.instances.push(this);
  }
  send(_data?: string): void {}
  close(): void {
    this.readyState = 3;
  }
}

Deno.test('P4-3: unified_menu preserves local updated_at/live_state, clears stale active_turn, and renders search snippets', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  await withBrowserEnv({ document: doc, WebSocket: MockWs }, async () => {
    await withAppHooks(
      {
        renderSessions: () => {},
        updateAgentChipActivity: () => {},
        syncTabStatus: () => {},
        sessionRecencyScore: (s) => (typeof s.updated_at === 'number' ? s.updated_at * 1000 : 0),
      },
      async () => {
        await withApiClient(
          {
            get: <T>(path: string) => {
              if (path.startsWith('/api/fleet/sessions')) {
                return Promise.resolve({
                  self_host_id: 'h-self',
                  self_host_name: 'mac',
                  host_count: 1,
                  reachable_hosts: 1,
                  has_multiple_hosts: false,
                  hosts: [{ host_id: 'h-self', host_name: 'mac', is_self: true, reachable: true }],
                  agents: [{ id: 'omp', label: 'Oh My Pi' }],
                  sessions: [
                    {
                      host_id: 'h-self',
                      host_name: 'mac',
                      host_web_url: '',
                      host_ws_url: '',
                      is_self: true,
                      agent_id: 'omp',
                      agent_label: 'Oh My Pi',
                      session_id: 's-finished',
                      title: 'Finished Turn',
                      cwd: '/repo',
                      updated_at: 1_700_005_000,
                      pinned: false,
                      archived: false,
                      active_turn: { agent_id: 'omp', session_id: 's-finished', label: 'Working…' },
                      live_state: 'active_turn',
                    },
                  ],
                  errors: [],
                } as T);
              }
              return Promise.resolve([] as T);
            },
          },
          async () => {
            state.ws = new WebSocket('ws://test');
            state.activeAgentId = 'omp';
            state.agents = [{ id: 'omp', label: 'Oh My Pi' }];
            state.sessions = [
              {
                sessionId: 's-older-local',
                title: 'Ancient Local',
                cwd: '/repo',
                updated_at: 1_600_000_000,
                liveState: 'live_local',
              },
            ];
            await refreshUnifiedSessions({ force: true });
            await syncActiveTurns();
            setUnifiedFilterTab('recent');
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            // Finished turn stays visible in Recent (no longer vanishes!) while its live dot is cleared
            // and Ancient Local remains live at the top above the Recent divider.
            assert.strictEqual(listEl.innerHTML.includes('Finished Turn'), true);
            assert.strictEqual(listEl.innerHTML.includes('Ancient Local'), true);
            const liveGroupIdx = listEl.innerHTML.indexOf('Ancient Local');
            const recentGroupIdx = listEl.innerHTML.indexOf('Finished Turn');
            assert.ok(liveGroupIdx >= 0 && recentGroupIdx > liveGroupIdx);

            state.sessions[0]!.liveState = null;
            setUnifiedFilterTab('all');
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            const idxFinished = listEl.innerHTML.indexOf('Finished Turn');
            const idxAncient = listEl.innerHTML.indexOf('Ancient Local');
            assert.ok(idxFinished >= 0 && idxAncient > idxFinished);

            state.searchQuery = 'needle-in-transcript';
            state.searchSnippets = { 's-finished': '…matched needle-in-transcript here…' };
            renderUnifiedSessionsInto(listEl as unknown as HTMLElement);
            assert.ok(listEl.innerHTML.includes('Finished Turn'));
            assert.ok(listEl.innerHTML.includes('rs-session-snippet'));
            assert.ok(listEl.innerHTML.includes('matched needle-in-transcript here'));
          },
        );
      },
    );
  });
  resetAllClientState();
});

Deno.test('P4-4 & P4-5: catalog fetch failure preserves sessions/avoids startNewSession, multi-prompt deny state, and WS handshake failure', async () => {
  resetAllClientState();
  resetSessionsUiForTest();
  MockWs.instances = [];

  const titleEl = makeMockEl('span', 'rs-session-title');
  const connEl = makeMockEl('span', 'rs-conn-status');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const bannerEl = makeMockEl('div', 'rs-continue-banner');
  const tlEl = makeMockEl('div', 'rs-timeline');
  const doc = makeMockDocument({
    'rs-session-title': titleEl,
    'rs-conn-status': connEl,
    'rs-activity-pill': pillEl,
    'rs-continue-banner': bannerEl,
    'rs-timeline': tlEl,
  });

  let startNewCalls = 0;
  const getImpl = (): Promise<unknown> => Promise.reject(new Error('503 unavailable'));
  let rpcImpl: (m: string) => Promise<unknown> = () =>
    Promise.resolve({ agentInfo: { name: 'ACP' } });

  try {
    await withBrowserEnv({ document: doc, WebSocket: MockWs }, async () => {
      await withAppHooks(
        {
          renderSessions: () => {},
          renderTimeline: () => {},
          renderPlanBar: () => {},
          updateJumpLatestBtn: () => {},
          restoreDraft: () => {},
          saveCurrentDraft: () => {},
          saveSessionCache: () => {},
          renderConfigOptions: () => {},
          renderUsagePill: () => {},
          renderSlashPopup: () => {},
          syncComposerActionButton: () => {},
          syncTabStatus: () => {},
          updateAgentChipActivity: () => {},
          refreshAttentionInbox: () => {},
          ttsStop: () => {},
          setLiveActivity,
          setSessionActiveTurn,
          startNewSession: () => {
            startNewCalls += 1;
            return Promise.resolve('NEW');
          },
        },
        async () => {
          await withApiClient(
            {
              get: <T>() => getImpl().then((v) => v as T),
              post: <T>() => Promise.resolve(null as T | null),
              rpcCall: <T>(m: string) => rpcImpl(m).then((v) => v as T),
            },
            async () => {
              // 1. refreshSessions failure preserves existing state.sessions & state.meta.
              state.ws = new WebSocket('ws://test');
              state.activeAgentId = 'agy';
              state.sessions = [{ sessionId: 'S-KEEP', title: 'Keep Me' }];
              state.meta = {
                'S-KEEP': { session_id: 'S-KEEP', title: 'Keep Me', pinned: true, archived: false },
              };
              const ok = await refreshSessions();
              assert.strictEqual(ok, false);
              assert.strictEqual(state.sessions.length, 1);
              assert.strictEqual(state.sessions[0]?.sessionId, 'S-KEEP');
              assert.strictEqual(state.meta['S-KEEP']?.pinned, true);

              // 2. connectAgent does not call startNewSession when /api/sessions fails.
              startNewCalls = 0;
              await connectAgent('agy');
              const connectWs = MockWs.instances[MockWs.instances.length - 1]!;
              await connectWs.onopen?.();
              await flushAsync();
              assert.strictEqual(startNewCalls, 0);
              assert.ok(pillEl.textContent.includes('Could not load sessions'));

              // 3. P4-5: ensureSessionConnectedForSend closes uninitialized OPEN WS on initialize error.
              state.ws = null;
              state.sessionId = 'S-KEEP';
              rpcImpl = (m) =>
                m === 'initialize'
                  ? Promise.reject(new Error('auth expired'))
                  : Promise.resolve({});
              const reconP = ensureSessionConnectedForSend();
              const failWs = MockWs.instances[MockWs.instances.length - 1]!;
              await failWs.onopen?.();
              assert.strictEqual(await reconP, false);
              assert.strictEqual(failWs.readyState, MockWs.CLOSED);
              assert.ok(connEl.textContent.includes('auth expired'));
              assert.ok(pillEl.textContent.includes('auth expired'));

              // 4. Multi-prompt Deny/Decline preserves needsInput until BOTH perms & elicitations clear, then resumes Working…
              state.ws = new WebSocket('ws://test');
              state.sessionId = 'S-MULTI';
              const perm: PermissionTimelineItem = {
                type: 'permission',
                sessionId: 'S-MULTI',
                requestId: 101,
                title: 'Approve?',
                options: [],
                questions: [],
                resolved: null,
              };
              const elicit: ElicitationTimelineItem = {
                type: 'elicitation',
                sessionId: 'S-MULTI',
                requestId: 102,
                mode: 'form',
                message: 'Pick?',
                elicitationId: 'el-102',
                url: null,
                fields: [],
                resolved: null,
              };
              state.pendingPermissions.set('S-MULTI', [perm]);
              state.pendingElicitations.set('S-MULTI', [elicit]);
              tabStatusState.needsInputSessions.add('S-MULTI');
              setSessionActiveTurn('S-MULTI', 'Waiting for input…', 'agy');
              setLiveActivity('Waiting for input…');

              assert.strictEqual(respondPermission(perm, null), true);
              assert.strictEqual(tabStatusState.needsInputSessions.has('S-MULTI'), true);
              assert.strictEqual(state.activityLabel, 'Waiting for input…');
              assert.strictEqual(state.activeTurns.get('S-MULTI')?.label, 'Waiting for input…');

              assert.strictEqual(respondElicitation(elicit, 'decline'), true);
              assert.strictEqual(tabStatusState.needsInputSessions.has('S-MULTI'), false);
              assert.strictEqual(state.activityLabel, 'Working…');
              assert.strictEqual(state.activeTurns.get('S-MULTI')?.label, 'Working…');

              const perm2: PermissionTimelineItem = { ...perm, requestId: 201, resolved: null };
              const elicit2: ElicitationTimelineItem = {
                ...elicit,
                requestId: 202,
                elicitationId: 'el-202',
                resolved: null,
              };
              state.pendingPermissions.set('S-MULTI', [perm2]);
              state.pendingElicitations.set('S-MULTI', [elicit2]);
              tabStatusState.needsInputSessions.add('S-MULTI');
              handleElicitationMessage({
                method: 'elicitation/complete',
                params: { sessionId: 'S-MULTI', elicitationId: 'el-202' },
              });
              assert.strictEqual(tabStatusState.needsInputSessions.has('S-MULTI'), true);
              clearSessionActiveTurn('S-MULTI');
            },
          );
        },
      );
    });
  } finally {
    clearTimeout(pillEl._rsNoticeTimer as number | undefined);
    resetAllClientState();
  }
});

Deno.test('P4-6: bindTimelineScrollTracking unpins slow 1px/2px upward scroll and only re-pins on content growth', () => {
  resetAllClientState();
  const tl = makeMockEl('div', 'rs-timeline');
  tl.scrollHeight = 1000;
  tl.clientHeight = 500;
  tl.scrollTop = 500;
  const doc = makeMockDocument({ 'rs-timeline': tl });
  let jumpUpdates = 0;

  withBrowserEnv({ document: doc }, () => {
    state.isPinnedToBottom = true;
    state.autoScrollingUntil = 0;
    bindTimelineScrollTracking(() => {
      jumpUpdates += 1;
    });

    tl.scrollTop = 452;
    tl.dispatchEvent({ type: 'scroll' });
    assert.strictEqual(state.isPinnedToBottom, true);
    tl.scrollTop = 451;
    tl.dispatchEvent({ type: 'scroll' });
    assert.strictEqual(state.isPinnedToBottom, false);
    assert.strictEqual(tl.scrollTop, 451);
    assert.strictEqual(jumpUpdates, 1);

    tl.scrollTop = 500;
    tl.dispatchEvent({ type: 'scroll' });
    assert.strictEqual(state.isPinnedToBottom, true);

    state.autoScrollingUntil = 0;
    tl.scrollHeight = 1200;
    tl.dispatchEvent({ type: 'scroll' });
    assert.strictEqual(tl.scrollTop, 1200);
    assert.strictEqual(state.isPinnedToBottom, true);

    state.autoScrollingUntil = 0;
    tl.scrollTop = 700;
    tl.dispatchEvent({ type: 'scroll' });
    tl.dispatchEvent({ type: 'wheel', deltaY: -10 });
    tl.scrollHeight = 1400;
    tl.dispatchEvent({ type: 'scroll' });
    assert.strictEqual(tl.scrollTop, 700);
    assert.strictEqual(state.isPinnedToBottom, false);
  });
  resetAllClientState();
});

Deno.test('P4-7: formatRpcErrorMessage/TRANSIENT_BUSY_RE alignment and session_handoff seeded=false draft prefill', async () => {
  const busyByCode = formatRpcErrorMessage({ code: -32003, message: 'Try again later' });
  assert.ok(busyByCode.includes('session_busy'));
  assert.strictEqual(TRANSIENT_BUSY_RE.test(busyByCode), true);

  const busyByReason = formatRpcErrorMessage({
    code: -32603,
    message: 'Rejected',
    data: { reason: 'session_busy' },
  });
  assert.ok(busyByReason.includes('session_busy'));
  assert.strictEqual(TRANSIENT_BUSY_RE.test(busyByReason), true);

  for (
    const phrase of [
      'busy',
      '  BUSY ',
      'turn is running',
      'session busy',
      'session_busy',
      'agent is busy',
      'currently busy',
      'during cancel',
      'prompt in progress',
      'concurrent session',
    ]
  ) {
    assert.strictEqual(TRANSIENT_BUSY_RE.test(phrase), true, `expected busy match for ${phrase}`);
  }
  assert.strictEqual(TRANSIENT_BUSY_RE.test('Permission denied'), false);

  resetAllClientState();
  resetSessionHandoffForTest();
  const parsed = parseSessionHandoffResult({
    session_id: 's-new-2',
    agent_id: 'claude',
    agent_label: 'Claude',
    cwd: '/repo',
    title: 'Handoff',
    handoff_parent_id: 's-old',
    seeded: false,
    seed_prompt: 'Continue debugging the queue',
  });
  assert.ok(parsed);
  assert.strictEqual(parsed.seeded, false);
  assert.strictEqual(parsed.seed_prompt, 'Continue debugging the queue');

  const dlg = makeMockEl('dialog', 'rs-handoff-dialog');
  const form = makeMockEl('form', 'rs-handoff-form');
  const meta = makeMockEl('div', 'rs-handoff-source-meta');
  const agentsEl = makeMockEl('div', 'rs-handoff-agents');
  const noteInput = makeMockEl('textarea', 'rs-handoff-note-input');
  const statusEl = makeMockEl('div', 'rs-handoff-status');
  const submitBtn = makeMockEl('button', 'rs-handoff-submit');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const doc = makeMockDocument({
    'rs-handoff-dialog': dlg,
    'rs-handoff-form': form,
    'rs-handoff-source-meta': meta,
    'rs-handoff-agents': agentsEl,
    'rs-handoff-note-input': noteInput,
    'rs-handoff-status': statusEl,
    'rs-handoff-submit': submitBtn,
    'rs-activity-pill': pillEl,
  });

  await withBrowserEnv({ document: doc }, async () => {
    await withAppHooks(
      { jumpToAgentSession: () => Promise.resolve() },
      async () => {
        await withApiClient(
          {
            get: <T>(p: string) =>
              p === '/agents'
                ? Promise.resolve({
                  agents: [{ id: 'qwen', label: 'Qwen' }, { id: 'claude', label: 'Claude' }],
                } as T)
                : Promise.resolve({} as T),
            post: <T>() =>
              Promise.resolve({
                session_id: 's-unseeded',
                agent_id: 'claude',
                agent_label: 'Claude',
                cwd: '/repo',
                title: 'Handoff',
                handoff_parent_id: 's-qwen',
                seeded: false,
                seed_prompt: 'Please finish step 3',
              } as T),
          },
          async () => {
            initSessionHandoffUi();
            await openHandoffDialog({ sessionId: 's-qwen', sourceAgentId: 'qwen', cwd: '/repo' });
            form.dispatchEvent({ type: 'submit', preventDefault() {} });
            await flushAsync();
          },
        );
      },
    );
  });

  assert.strictEqual(state.drafts.get('s-unseeded')?.text, 'Please finish step 3');
  assert.ok(pillEl.textContent.includes('auto-send failed'));
  clearTimeout(pillEl._rsNoticeTimer as number | undefined);
  resetAllClientState();
});
