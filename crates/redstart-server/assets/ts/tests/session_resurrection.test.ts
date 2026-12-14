/// <reference lib="deno.ns" />
import {
  handleElicitationMessage,
  parseElicitationRequestFrame,
  respondElicitation,
  trackPendingElicitation,
} from '@rs/elicitation';
import { refreshCurrentSessionSnapshotSilently, selectSession, startNewSession } from '@rs/history';
import {
  getActivePendingElicitation,
  handleInteractiveResolvedUpdate,
  hydratePendingInteractiveFromSnapshot,
} from '@rs/phase3';
import { dispatchSessionAction } from '@rs/session_store';
import { respondPermission } from '@rs/sessions';
import { state } from '@rs/state';
import type { PermissionTimelineItem } from '@rs/types';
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

Deno.test('round-2 new session failures and interactive card resurrection prevention', async () => {
  const shellEl = makeMockEl('div');
  shellEl.dataset = { basePrefix: '', defaultCwd: '/repo' };
  const sessionTitleEl = makeMockEl('span', 'rs-session-title');
  const timelineEl = makeMockEl('div', 'rs-timeline');
  const liveProgressEl = makeMockEl('div', 'rs-live-progress');
  const promptInputEl = makeMockEl('textarea', 'rs-prompt-input');
  const mockDoc = makeMockDocument(
    {
      'rs-session-title': sessionTitleEl,
      'rs-timeline': timelineEl,
      'rs-live-progress': liveProgressEl,
      'rs-prompt-input': promptInputEl,
    },
    shellEl,
  );

  let renderTimelineCalls = 0;
  let refreshInspectorCalls = 0;
  const sentFrames: unknown[] = [];

  class FakeWebSocket {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSING = 2;
    static readonly CLOSED = 3;
    url: string;
    readyState = FakeWebSocket.OPEN;

    constructor(url: string) {
      this.url = url;
    }

    send(data: string): void {
      sentFrames.push(JSON.parse(data));
    }

    close(): void {
      this.readyState = FakeWebSocket.CLOSED;
    }
  }

  let getImpl: (path: string) => Promise<unknown> = () => Promise.resolve(null);
  let postImpl: (path: string) => Promise<unknown> = () => Promise.resolve(null);
  let rpcImpl: (method: string, params?: Record<string, unknown>) => Promise<unknown> = () =>
    Promise.resolve(null);

  resetAllClientState();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: FakeWebSocket,
        location: {
          protocol: 'http:',
          host: '127.0.0.1:9123',
          hostname: '127.0.0.1',
          origin: 'http://127.0.0.1:9123',
          search: '',
        },
      },
      async () => {
        await withAppHooks(
          {
            renderSessions: () => {},
            renderConfigOptions: () => {},
            renderPlanBar: () => {},
            updateJumpLatestBtn: () => {
              renderTimelineCalls += 1;
            },
            restoreDraft: () => {},
            saveCurrentDraft: () => {},
            saveSessionCache: () => {},
            updateAgentChipActivity: () => {},
            updateTopbarCwd: () => {},
            renderPendingAttachments: () => {},
            renderSlashPopup: () => {},
            syncComposerActionButton: () => {},
            syncTabStatus: () => {},
            fetchSessionQueue: () => {},
            refreshInspector: () => {
              refreshInspectorCalls += 1;
            },
          },
          async () => {
            await withApiClient(
              {
                get: <T = unknown>(path: string): Promise<T> =>
                  getImpl(path).then((val) => val as T),
                post: <T = unknown>(path: string): Promise<T | null> =>
                  postImpl(path).then((val) => val as T | null),
                rpcCall: <T = unknown>(
                  method: string,
                  params?: Record<string, unknown>,
                ): Promise<T> => rpcImpl(method, params).then((val) => val as T),
              },
              async () => {
                let resolveOpen!: (v: unknown) => void;
                state.ws = new WebSocket('ws://test');
                postImpl = (path) =>
                  path.includes('/open')
                    ? new Promise((r) => {
                      resolveOpen = r;
                    })
                    : Promise.resolve(null);
                rpcImpl = () => Promise.reject(new Error('Bad cwd'));

                const openP = selectSession(
                  { sessionId: 'S1', cwd: '/repo', title: 'One' },
                  false,
                );
                assert.strictEqual(state.isReplaying, true);
                assert.strictEqual(await startNewSession('/bad/dir'), null);
                resolveOpen({ items: [{ kind: 'user', body: 'hi' }] });
                await openP;
                assert.strictEqual(state.isReplaying, false);
                assert.strictEqual(state.replayBuffer, null);
                assert.strictEqual(state.items.length, 1);

                state.sessionId = null;
                state.isReplaying = true;
                sessionTitleEl.textContent = 'Loading…';
                renderTimelineCalls = 0;
                rpcImpl = () => Promise.resolve({});
                assert.strictEqual(await startNewSession('/repo'), null);
                assert.strictEqual(state.isReplaying, false);
                assert.notStrictEqual(sessionTitleEl.textContent, 'Loading…');
                assert.ok(renderTimelineCalls >= 1);

                let resolveRefresh!: (v: unknown) => void;
                rpcImpl = () => Promise.resolve({ sessionId: 'S-new' });
                getImpl = () =>
                  new Promise((r) => {
                    resolveRefresh = r;
                  });
                renderTimelineCalls = 0;
                refreshInspectorCalls = 0;
                const newP = startNewSession('/repo');
                await flushAsync();
                dispatchSessionAction({ type: 'session_transition_started' });
                resolveRefresh({ sessions: [] });
                assert.strictEqual(await newP, 'S-new');
                assert.strictEqual(renderTimelineCalls, 0);
                assert.strictEqual(refreshInspectorCalls, 0);

                state.sessionId = 'S1';
                state.isReplaying = false;
                state.items = [];
                const elicitItem = parseElicitationRequestFrame(
                  {
                    id: 99,
                    method: 'elicitation/create',
                    params: {
                      sessionId: 'S1',
                      mode: 'form',
                      message: 'Pick one',
                      elicitationId: 'el-99',
                      requestedSchema: { properties: { x: { type: 'string' } } },
                    },
                  },
                  'S1',
                );
                assert.ok(elicitItem);
                trackPendingElicitation('S1', elicitItem);
                state.items.push(elicitItem);

                let resolveSnap!: (v: unknown) => void;
                getImpl = () =>
                  new Promise((r) => {
                    resolveSnap = r;
                  });
                const snapP = refreshCurrentSessionSnapshotSilently();
                respondElicitation(elicitItem, 'accept', { x: 'ok' });
                assert.strictEqual(getActivePendingElicitation(), null);
                resolveSnap({
                  items: [{ kind: 'user', body: 'hi' }],
                  pending_elicitations: [{
                    id: 99,
                    method: 'elicitation/create',
                    params: {
                      sessionId: 'S1',
                      mode: 'form',
                      message: 'Pick one',
                      elicitationId: 'el-99',
                      requestedSchema: { properties: { x: { type: 'string' } } },
                    },
                  }],
                  pending_permissions: [],
                });
                await snapP;
                assert.strictEqual(getActivePendingElicitation(), null);
                assert.strictEqual(state.pendingElicitations.get('S1'), undefined);

                sentFrames.length = 0;
                const permItem: PermissionTimelineItem = {
                  type: 'permission',
                  sessionId: 'S1',
                  requestId: 77,
                  title: 'Run tool',
                  options: [{ optionId: 'allow', name: 'Allow' }],
                  questions: [],
                };
                state.pendingPermissions.set('S1', [permItem]);
                const firstOpt = permItem.options[0];
                assert.ok(firstOpt);
                respondPermission(permItem, firstOpt);
                respondPermission(permItem, firstOpt);
                assert.strictEqual(sentFrames.length, 1);
                hydratePendingInteractiveFromSnapshot('S1', {
                  pending_permissions: [{
                    id: 77,
                    params: { toolCall: { title: 'Run tool' }, options: [] },
                  }],
                  pending_elicitations: [],
                });
                assert.strictEqual(state.pendingPermissions.get('S1'), undefined);

                handleInteractiveResolvedUpdate('S1', { requestId: 88, kind: 'permission' });
                handleElicitationMessage({
                  method: 'elicitation/complete',
                  params: { sessionId: 'S1', elicitationId: 'el-101' },
                });
                hydratePendingInteractiveFromSnapshot('S1', {
                  pending_permissions: [{
                    id: 88,
                    params: { toolCall: { title: 'Remote' }, options: [] },
                  }],
                  pending_elicitations: [{
                    id: 101,
                    method: 'elicitation/create',
                    params: { sessionId: 'S1', elicitationId: 'el-101', message: 'Done' },
                  }],
                });
                assert.strictEqual(state.pendingPermissions.get('S1'), undefined);
                assert.strictEqual(state.pendingElicitations.get('S1'), undefined);
                if (state.activeTurnsTimer !== null) {
                  clearTimeout(state.activeTurnsTimer);
                  state.activeTurnsTimer = null;
                }
              },
            );
          },
        );
      },
    );
  } finally {
    resetAllClientState();
  }
});
