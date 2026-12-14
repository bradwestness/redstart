/// <reference lib="deno.ns" />
import { selectSession } from '@rs/history';
import { finishTurnForSession, scheduleActiveTurnsPoll, setSessionActiveTurn } from '@rs/plan';
import { getSessionStoreState } from '@rs/session_store';
import { applySessionCatalog } from '@rs/sessions';
import { state } from '@rs/state';
import { setLiveActivity } from '@rs/timeline';
import { prefs, resetPrefsForTest, ttsFeedDelta, ttsState } from '@rs/tts';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

class MockWebSocket {
  static readonly OPEN = 1;
  static readonly CLOSED = 3;
  readyState = 1;
  send(): void {}
}

class MockUtterance {
  text: string;
  rate = 1;
  voice: unknown = null;
  onstart: (() => void) | null = null;
  onend: (() => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(text: string) {
    this.text = text;
  }
}

Deno.test(
  'round-3 selectSession active-turn races, catalog reconciliation, and linear-time TTS buffer',
  async () => {
    resetAllClientState({ basePrefix: '', defaultCwd: '/repo', token: '' });

    const spoken: string[] = [];
    const drained: string[] = [];
    let silentRefreshCalls = 0;

    const shellEl = makeMockEl('div');
    shellEl.dataset.basePrefix = '';
    shellEl.dataset.defaultCwd = '/repo';
    const mockDoc = makeMockDocument({}, shellEl);

    let postImpl: (path: string, body: unknown) => Promise<unknown> = () => Promise.resolve(null);

    try {
      await withBrowserEnv(
        {
          WebSocket: MockWebSocket,
          SpeechSynthesisUtterance: MockUtterance,
          navigator: { language: 'en-US' },
          localStorage: {
            getItem: (k: string) => (k === 'rs_pref_voice_replies' ? '1' : null),
            setItem: () => {},
          },
          document: mockDoc,
          location: {
            protocol: 'http:',
            host: '127.0.0.1:9123',
            hostname: '127.0.0.1',
            origin: 'http://127.0.0.1:9123',
            search: '',
          },
          speechSynthesis: {
            speak: (u: { text: string }) => spoken.push(u.text),
            cancel: () => {},
            getVoices: () => [],
          },
        },
        async () => {
          resetPrefsForTest();
          assert.strictEqual(prefs.voiceReplies, true);

          await withAppHooks(
            {
              apiPost: () => Promise.resolve(null),
              renderSessions: () => {},
              renderConfigOptions: () => {},
              renderPlanBar: () => {},
              updateJumpLatestBtn: () => {},
              restoreDraft: () => {},
              saveCurrentDraft: () => {},
              saveSessionCache: () => {},
              updateAgentChipActivity: () => {},
              renderPendingAttachments: () => {},
              refreshSessions: () => Promise.resolve(),
              syncActiveTurns: () => {},
              updateTopbarCwd: () => {},
              renderTimeline: () => {},
              refreshInspector: () => {},
              syncComposerActionButton: () => {},
              syncTabStatus: () => {},
              renderSlashPopup: () => {},
              renderPromptQueue: () => {},
              fetchSessionQueue: () => {},
              drainPromptQueue: (sid: string) => {
                drained.push(sid);
              },
              refreshCurrentSessionSnapshotSilently: () => {
                silentRefreshCalls += 1;
                return Promise.resolve();
              },
            },
            async () => {
              await withApiClient(
                {
                  get: <T>() => Promise.resolve([] as T),
                  post: <T>(path: string, body: unknown) =>
                    postImpl(path, body) as Promise<T | null>,
                },
                async () => {
                  state.ws = new WebSocket('ws://127.0.0.1:9123/acp');
                  state.activeAgentId = 'agy';

                  // 1. selectSession active-turn race when finishTurnForSession lands mid-/open.
                  setSessionActiveTurn('S2', 'Working…', 'agy');
                  let resolveOpen1!: (v: unknown) => void;
                  postImpl = (p) =>
                    p.includes('/open')
                      ? new Promise((r) => {
                        resolveOpen1 = r;
                      })
                      : Promise.resolve(null);
                  const selP1 = selectSession(
                    { sessionId: 'S2', cwd: '/repo', title: 'S2' },
                    false,
                  );
                  assert.strictEqual(state.isGenerating, true);
                  finishTurnForSession('S2', 'end_turn');
                  assert.strictEqual(state.activeTurns.has('S2'), false);
                  assert.strictEqual(state.isGenerating, false);
                  resolveOpen1({
                    items: [],
                    active_turn: { label: 'Working…', agent_id: 'agy' },
                  });
                  await selP1;
                  assert.strictEqual(state.activeTurns.has('S2'), false);
                  assert.strictEqual(state.isGenerating, false);

                  // 2. selectSession clears stale active turn when snapshot reports active_turn: null.
                  setSessionActiveTurn('S3', 'Stale…', 'agy');
                  postImpl = (p) =>
                    Promise.resolve(p.includes('/open') ? { items: [], active_turn: null } : null);
                  await selectSession({ sessionId: 'S3', cwd: '/repo', title: 'S3' }, false);
                  assert.strictEqual(state.activeTurns.has('S3'), false);
                  assert.strictEqual(state.isGenerating, false);

                  // 3. applySessionCatalog reconciles disappeared remote active turn.
                  silentRefreshCalls = 0;
                  drained.length = 0;
                  state.sessionId = 'S4';
                  state.isReplaying = false;
                  state.localPromptSessions.clear();
                  setSessionActiveTurn('S4', 'Remote working…', 'agy');
                  setLiveActivity('Remote working…');
                  assert.ok(state.activeTurnsTimer != null);
                  applySessionCatalog(
                    { sessions: [{ session_id: 'S4' }], active_turns: [] },
                    'agy',
                    getSessionStoreState().activeTurnsRev,
                  );
                  assert.strictEqual(state.activeTurns.has('S4'), false);
                  assert.strictEqual(state.isGenerating, false);
                  assert.strictEqual(state.activeTurnsTimer, null);
                  assert.strictEqual(silentRefreshCalls, 1);
                  assert.deepStrictEqual(drained, ['S4']);

                  // 4. scheduleActiveTurnsPoll tracks state.isGenerating transitions.
                  state.activeTurns.clear();
                  state.localPromptSessions.clear();
                  state.isGenerating = true;
                  scheduleActiveTurnsPoll();
                  assert.ok(state.activeTurnsTimer != null);
                  state.isGenerating = false;
                  scheduleActiveTurnsPoll();
                  assert.strictEqual(state.activeTurnsTimer, null);

                  // 5. Linear-time bounded TTS buffer & sentence splitting.
                  spoken.length = 0;
                  ttsState.buffer = '';
                  ttsState.inCodeFence = false;
                  ttsState.fenceCarry = '';
                  const t0 = performance.now();
                  let maxBufLen = 0;
                  for (let i = 0; i < 500; i += 1) {
                    ttsFeedDelta(`| row_${i} | val_${i} | status_ok_item |\n`);
                    if (ttsState.buffer.length > maxBufLen) maxBufLen = ttsState.buffer.length;
                  }
                  const elapsedMs = performance.now() - t0;
                  assert.ok(
                    elapsedMs < 300,
                    `ttsFeedDelta must run in linear time, took ${elapsedMs.toFixed(1)}ms`,
                  );
                  assert.ok(
                    maxBufLen <= 8192,
                    `ttsState.buffer must stay bounded <= 8192, saw ${maxBufLen}`,
                  );
                  assert.ok(spoken.length >= 1);

                  spoken.length = 0;
                  ttsState.buffer = '';
                  ttsFeedDelta('Hello world. How are you? ');
                  ttsFeedDelta('A. Short prefix kept. ');
                  assert.deepStrictEqual(spoken, [
                    'Hello world.',
                    'How are you?',
                    'A. Short prefix kept.',
                  ]);
                },
              );
            },
          );
        },
      );
    } finally {
      if (state.activeTurnsTimer !== null) {
        clearTimeout(state.activeTurnsTimer);
        state.activeTurnsTimer = null;
      }
      resetAllClientState();
    }
  },
);
