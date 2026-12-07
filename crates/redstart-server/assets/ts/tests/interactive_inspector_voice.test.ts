/// <reference lib="deno.ns" />
import { startNewSession } from '@rs/history';
import { refreshInspector } from '@rs/inspector';
import { state } from '@rs/state';
import { isUnansweredAskQuestionWebTool, timelineItemKeyAndSig } from '@rs/tool_groups';
import { clearToolMediaBlobCache } from '@rs/tool_media';
import { patchToolDetailsNode } from '@rs/tools';
import { prefs } from '@rs/tts';
import type { ElicitationTimelineItem, ToolTimelineItem } from '@rs/types';
import { bindVoicePagehide, pttState, startPtt } from '@rs/voice';
import { ensureSessionConnectedForSend } from '@rs/ws';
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

interface RecorderInstance {
  state: string;
  mimeType: string;
  onstop?: () => void;
  onerror?: () => void;
  start: (ms?: number) => void;
  stop: () => void;
}

Deno.test('ask_question, tool media upgrade, startNewSession, inspector races, WS reconnect, and voice cleanup', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/orig' });
  const mediaLoads: string[] = [];
  const winListeners: Record<string, Array<() => void>> = {};
  let wsConstructed = 0;
  let ttsCancelled = 0;
  let trackStopped = 0;
  let recorderStartArg: unknown = null;
  let lastRecorder: RecorderInstance | null = null;
  let lastMockWs: MockWs | null = null;

  class MockWs {
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 0;
    onopen: (() => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;
    constructor(_url?: string) {
      wsConstructed += 1;
      lastMockWs = this;
    }
    close() {
      this.readyState = 3;
    }
    send(_data?: string) {}
  }

  class MockMediaRecorder implements RecorderInstance {
    state = 'recording';
    mimeType = 'audio/webm';
    onstop?: () => void;
    onerror?: () => void;
    constructor() {
      lastRecorder = this;
    }
    start(ms?: number) {
      recorderStartArg = ms;
    }
    stop() {
      this.state = 'inactive';
      if (this.onstop) this.onstop();
    }
  }

  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = '/orig';
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const inspectorBody = makeMockEl('div', 'rs-inspector-body');
  const changesPanel = makeMockEl('div', 'rs-inspector-panel-changes');
  changesPanel.className = 'rs-inspector-panel';
  changesPanel.dataset.panel = 'changes';
  const filesPanel = makeMockEl('div', 'rs-inspector-panel-files');
  filesPanel.className = 'rs-inspector-panel';
  filesPanel.dataset.panel = 'files';
  const historyPanel = makeMockEl('div', 'rs-inspector-panel-history');
  historyPanel.className = 'rs-inspector-panel';
  historyPanel.dataset.panel = 'history';
  const hostPanel = makeMockEl('div', 'rs-inspector-panel-host');
  hostPanel.className = 'rs-inspector-panel';
  hostPanel.dataset.panel = 'host';
  inspectorBody.append(changesPanel, filesPanel, historyPanel, hostPanel);

  const mockDoc = makeMockDocument(
    {
      'rs-activity-pill': pillEl,
      'rs-inspector-body': inspectorBody,
      'rs-inspector-panel-changes': changesPanel,
      'rs-inspector-panel-files': filesPanel,
      'rs-inspector-panel-history': historyPanel,
      'rs-inspector-panel-host': hostPanel,
      'rs-prompt-input': makeMockEl('textarea', 'rs-prompt-input'),
      'rs-conn-status': makeMockEl('span', 'rs-conn-status'),
      'rs-continue-banner': makeMockEl('div', 'rs-continue-banner'),
      'rs-continue-msg': makeMockEl('span', 'rs-continue-msg'),
    },
    shellEl,
  );

  let liveElicit: ElicitationTimelineItem | null = null;
  let getHandler: (url: string) => Promise<unknown> = () => Promise.resolve({ files: [] });
  let rpcHandler: (
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<unknown> = () => Promise.resolve({});

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: MockWs,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
        htmx: { trigger: () => {}, ajax: () => Promise.resolve() },
        addEventListener: (ev: string, fn: () => void) => {
          (winListeners[ev] ??= []).push(fn);
        },
        navigator: {
          language: 'en-US',
          mediaDevices: {
            getUserMedia: () =>
              Promise.resolve({
                getTracks: () => [{
                  onended: null,
                  stop: () => {
                    trackStopped += 1;
                  },
                }],
              }),
          },
        },
        MediaRecorder: MockMediaRecorder,
        SpeechSynthesisUtterance: class {},
        speechSynthesis: {
          getVoices: () => [],
          cancel: () => {
            ttsCancelled += 1;
          },
        },
        fetch: (input: string | URL) => {
          const rawUrl = String(input);
          const qIdx = rawUrl.indexOf('?');
          if (qIdx >= 0) {
            const pathParam = new URLSearchParams(rawUrl.slice(qIdx + 1)).get('path');
            if (pathParam) mediaLoads.push(pathParam);
          }
          return Promise.resolve({
            ok: true,
            status: 200,
            blob: () => Promise.resolve(new Blob(['png'], { type: 'image/png' })),
          });
        },
      },
      async () => {
        await withAppHooks(
          {
            getActivePendingElicitation: () => liveElicit,
            saveCurrentDraft: () => {},
            saveSessionCache: () => {},
            renderPlanBar: () => {},
            updateJumpLatestBtn: () => {},
            restoreDraft: () => {},
            renderConfigOptions: () => {},
            renderTimeline: () => {},
            refreshSessions: () => Promise.resolve(),
            renderPendingAttachments: () => {},
            renderSlashPopup: () => {},
            syncComposerActionButton: () => {},
          },
          async () => {
            await withApiClient(
              {
                get: <T>(url: string) => getHandler(url).then((v) => v as T),
                post: <T>(_url: string, _body: unknown) => Promise.resolve(null as T | null),
                rpcCall: <T>(method: string, params?: Record<string, unknown>) =>
                  rpcHandler(method, params).then((v) => v as T),
              },
              async () => {
                bindVoicePagehide();

                // 1. ask_question tool suppressed when active pending elicitation exists.
                const qTool: ToolTimelineItem = {
                  type: 'tool',
                  toolCallId: 'q1',
                  title: 'ask_question',
                  kind: '',
                  status: 'in_progress',
                  detail: '',
                  rawObj: { questions: [{ question: 'Pick?', options: ['A'] }] },
                };
                const [, sigBefore] = timelineItemKeyAndSig(qTool, 1, 0);
                assert.strictEqual(isUnansweredAskQuestionWebTool(qTool, 1, 0), true);
                liveElicit = {
                  type: 'elicitation',
                  sessionId: null,
                  requestId: 5,
                  mode: 'form',
                  message: '',
                  elicitationId: null,
                  url: null,
                  fields: [],
                  resolved: null,
                };
                const [, sigAfter] = timelineItemKeyAndSig(qTool, 1, 0);
                assert.notStrictEqual(sigBefore, sigAfter);
                assert.strictEqual(isUnansweredAskQuestionWebTool(qTool, 1, 0), false);

                // 2. patchToolDetailsNode upgrades open text tool card to media preview slot.
                state.cwd = '/orig';
                const details = document.createElement('details');
                patchToolDetailsNode(
                  details,
                  {
                    type: 'tool',
                    toolCallId: 'img1',
                    title: 'Read file',
                    kind: 'read',
                    status: 'in_progress',
                    detail: '',
                  },
                  0,
                  null,
                  false,
                  true,
                );
                const initialBody = details.querySelector(':scope > .rs-tool-body');
                assert.ok(initialBody !== null);
                details.open = true;
                details.dispatchEvent(new Event('toggle'));
                patchToolDetailsNode(
                  details,
                  {
                    type: 'tool',
                    toolCallId: 'img1',
                    title: 'Read shot.png',
                    kind: 'read',
                    status: 'completed',
                    detail: 'Showing binary file of type image/png',
                  },
                  0,
                  null,
                  false,
                  true,
                );
                await flushAsync();
                assert.strictEqual(details.querySelector(':scope > .rs-tool-body'), null);
                assert.strictEqual(initialBody.parentNode, null);
                assert.deepStrictEqual(mediaLoads, ['shot.png']);

                // 3. startNewSession failure preserves cwd and surfaces transient notice.
                state.cwd = '/orig';
                state.ws = new WebSocket('ws://test');
                lastMockWs!.readyState = MockWs.OPEN;
                rpcHandler = () => Promise.reject(new Error('Directory does not exist'));
                assert.strictEqual(await startNewSession('/bad/path'), null);
                assert.strictEqual(state.cwd, '/orig');
                assert.strictEqual(pillEl.hidden, false);
                assert.ok(pillEl.textContent.includes('Directory does not exist'));
                if (typeof pillEl._rsNoticeTimer === 'number') {
                  clearTimeout(pillEl._rsNoticeTimer);
                  pillEl._rsNoticeTimer = undefined;
                }

                // 4. refreshInspector ignores stale cwd files and rejects stale HTMX swap seq.
                let resolveSlowFiles!: (v: { files: string[] }) => void;
                state.cwd = '/repo-a';
                state.historyPath = 'src/old.rs';
                getHandler = (u) =>
                  u.includes('repo-a')
                    ? new Promise((r) => {
                      resolveSlowFiles = r;
                    })
                    : Promise.resolve({ files: ['b.rs'] });
                const pA = refreshInspector();
                state.cwd = '/repo-b';
                await refreshInspector();
                assert.strictEqual(state.historyPath, null);
                assert.deepStrictEqual(state.wsFiles, ['b.rs']);
                resolveSlowFiles({ files: ['stale-a.rs'] });
                await pA;
                assert.deepStrictEqual(state.wsFiles, ['b.rs']);

                let prevented = false;
                const swapEv = {
                  type: 'htmx:beforeSwap',
                  detail: {
                    target: changesPanel,
                    xhr: { _rsPanelSeq: 1 },
                    shouldSwap: true,
                  },
                  preventDefault: () => {
                    prevented = true;
                  },
                };
                inspectorBody.dispatchEvent(swapEv);
                assert.strictEqual(swapEv.detail.shouldSwap, false);
                assert.strictEqual(prevented, true);

                // 5. ensureSessionConnectedForSend awaits openSessionPromise and deduplicates reconnects.
                let resolveOpen!: () => void;
                state.ws = new WebSocket('ws://test');
                lastMockWs!.readyState = MockWs.OPEN;
                state.sessionId = 's1';
                state.isReplaying = true;
                state.openSessionPromise = new Promise<void>((r) => {
                  resolveOpen = r;
                });
                const pWait = ensureSessionConnectedForSend();
                let settledEarly = false;
                void pWait.then(() => {
                  settledEarly = true;
                });
                await Promise.resolve();
                assert.strictEqual(settledEarly, false);
                state.isReplaying = false;
                resolveOpen();
                assert.strictEqual(await pWait, true);

                wsConstructed = 0;
                lastMockWs!.readyState = MockWs.CLOSED;
                state.isReplaying = true;
                const r1 = ensureSessionConnectedForSend();
                const r2 = ensureSessionConnectedForSend();
                assert.strictEqual(wsConstructed, 1);
                assert.strictEqual(state.isReplaying, false);
                lastMockWs!.onclose?.();
                assert.deepStrictEqual(await Promise.all([r1, r2]), [false, false]);

                // 6. Voice raw-audio MediaRecorder starts with 1000ms timeslice, cleans up on error & pagehide.
                prefs.pttRawAudio = true;
                startPtt();
                await flushAsync();
                assert.strictEqual(recorderStartArg, 1000);
                lastRecorder!.onerror?.();
                assert.strictEqual(pttState.active, false);
                assert.ok(trackStopped >= 1);
                (winListeners.pagehide ?? []).forEach((fn) => fn());
                assert.ok(ttsCancelled >= 1);
              },
            );
          },
        );
      },
    );
  } finally {
    clearToolMediaBlobCache();
    if (typeof pillEl._rsNoticeTimer === 'number') {
      clearTimeout(pillEl._rsNoticeTimer);
      pillEl._rsNoticeTimer = undefined;
    }
    resetAllClientState();
  }
});
