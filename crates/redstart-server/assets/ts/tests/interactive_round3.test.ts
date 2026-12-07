/// <reference lib="deno.ns" />
import { bindComposerEvents, handleComposerSubmit } from '@rs/composer';
import { handleElicitationMessage, respondElicitation } from '@rs/elicitation';
import { attachPendingPermissions } from '@rs/history';
import { isInteractiveResolved, snapshotPendingInteractiveIds } from '@rs/interactive_state';
import { getActivePendingElicitation, hydratePendingInteractiveFromSnapshot } from '@rs/phase3';
import { trySubmitPendingElicitationFromComposer } from '@rs/phase3_composer';
import { respondPermission } from '@rs/sessions';
import { appendLiveDeltaItems } from '@rs/snapshot_merge';
import { state } from '@rs/state';
import { clearSessionNeedsInput } from '@rs/tab_status';
import { timelineItemKeyAndSig } from '@rs/tool_groups';
import { prefs } from '@rs/tts';
import type { ElicitationTimelineItem, PermissionTimelineItem } from '@rs/types';
import { handleWsMessage } from '@rs/ws_messages';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

interface RpcFrame {
  method?: string;
  params?: { sessionId?: string };
}

Deno.test('round-3 interactive: reused RPC IDs, Stop button cancellation, and offline submit preservation', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = '/repo';
  const promptInputEl = makeMockEl('textarea', 'rs-prompt-input');
  const formEl = makeMockEl('form', 'rs-composer-form');
  const stopBtnEl = makeMockEl('button', 'rs-stop-btn');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  const liveProgressEl = makeMockEl('div', 'rs-live-progress');
  const mockDoc = makeMockDocument(
    {
      'rs-prompt-input': promptInputEl,
      'rs-composer-form': formEl,
      'rs-stop-btn': stopBtnEl,
      'rs-activity-pill': pillEl,
      'rs-live-progress': liveProgressEl,
    },
    shellEl,
  );

  const sentFrames: RpcFrame[] = [];
  const clearedNeedsInput: string[] = [];
  let lastMockWs: MockWs | null = null;

  class MockWs {
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 1;
    constructor(_url?: string) {
      lastMockWs = this;
    }
    send(raw: string) {
      sentFrames.push(JSON.parse(raw) as RpcFrame);
    }
    close() {
      this.readyState = 3;
    }
  }

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: MockWs,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
        matchMedia: () => ({ matches: false }),
      },
      async () => {
        await withAppHooks(
          {
            renderTimeline: () => {},
            renderSessions: () => {},
            renderConfigOptions: () => {},
            renderPlanBar: () => {},
            updateJumpLatestBtn: () => {},
            restoreDraft: () => {},
            saveCurrentDraft: () => {},
            saveSessionCache: () => {},
            updateAgentChipActivity: () => {},
            renderPendingAttachments: () => {},
            refreshInspector: () => {},
            syncComposerActionButton: () => {},
            syncTabStatus: () => {},
            applyPrefsUI: () => {},
            renderSlashPopup: () => {},
            ttsStop: () => {},
            ttsFlush: () => {},
            updateTopbarCwd: () => {},
            clearSessionNeedsInput: (sid: string) => {
              clearedNeedsInput.push(sid);
              clearSessionNeedsInput(sid);
            },
          },
          async () => {
            prefs.busySendMode = 'queue';
            prefs.enterToSend = true;
            prefs.browserNotifications = false;
            prefs.voiceReplies = false;
            prefs.ttsRate = 1.0;

            bindComposerEvents();

            state.ws = new WebSocket('ws://test');
            state.sessionId = 'S1';
            state.activeAgentId = 'agy';

            // 1. Reused elicitation RPC ID 1 must unmark previous resolution & produce distinct keys.
            handleElicitationMessage({
              id: 1,
              method: 'elicitation/create',
              params: {
                sessionId: 'S1',
                mode: 'form',
                message: 'First question',
                elicitationId: 'eid-1',
                requestedSchema: {
                  properties: { ans: { type: 'string' } },
                  required: ['ans'],
                },
              },
            });
            assert.strictEqual(state.items.length, 1);
            const firstElicit = state.items[0];
            assert.ok(firstElicit?.type === 'elicitation');
            assert.strictEqual(respondElicitation(firstElicit, 'accept', { ans: 'v1' }), true);
            assert.strictEqual(isInteractiveResolved('S1', 'e', 1), true);
            assert.strictEqual(isInteractiveResolved('S1', 'eid', 'eid-1'), true);

            handleElicitationMessage({
              id: 1,
              method: 'elicitation/create',
              params: {
                sessionId: 'S1',
                mode: 'form',
                message: 'Second question',
                elicitationId: 'eid-2',
                requestedSchema: {
                  properties: { ans: { type: 'string' } },
                  required: ['ans'],
                },
              },
            });
            assert.strictEqual(isInteractiveResolved('S1', 'e', 1), false);
            assert.strictEqual(state.items.filter((i) => i.type === 'elicitation').length, 2);
            const secondElicit = state.items[1];
            assert.ok(secondElicit?.type === 'elicitation');
            assert.strictEqual(secondElicit.resolved, null);
            const [k0] = timelineItemKeyAndSig(firstElicit, 0, -1);
            const [k1] = timelineItemKeyAndSig(secondElicit, 1, -1);
            assert.notStrictEqual(k0, k1);

            const prunedE = hydratePendingInteractiveFromSnapshot(
              'S1',
              {
                pending_elicitations: [{
                  id: 1,
                  method: 'elicitation/create',
                  params: {
                    sessionId: 'S1',
                    mode: 'form',
                    message: 'Second question',
                    elicitationId: 'eid-2',
                    requestedSchema: {
                      properties: { ans: { type: 'string' } },
                      required: ['ans'],
                    },
                  },
                }],
                pending_permissions: [],
              },
              snapshotPendingInteractiveIds('S1'),
            );
            assert.strictEqual(prunedE.elicits.size, 0);
            assert.strictEqual((state.pendingElicitations.get('S1') ?? []).length, 1);

            // 2. Reused permission RPC ID 1 must unmark previous resolution & hydrate cleanly.
            handleWsMessage(
              JSON.stringify({
                id: 1,
                method: 'session/request_permission',
                params: {
                  sessionId: 'S1',
                  toolCall: { title: 'Run cmd 1' },
                  options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }],
                },
              }),
            );
            const perm1 = state.items.find(
              (i): i is PermissionTimelineItem => i.type === 'permission' && !i.resolved,
            );
            assert.ok(perm1 !== undefined);
            assert.strictEqual(respondPermission(perm1, perm1.options[0] ?? null), true);
            assert.strictEqual(isInteractiveResolved('S1', 'p', 1), true);
            handleWsMessage(
              JSON.stringify({
                id: 1,
                method: 'session/request_permission',
                params: {
                  sessionId: 'S1',
                  toolCall: { title: 'Run cmd 2' },
                  options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }],
                },
              }),
            );
            assert.strictEqual(isInteractiveResolved('S1', 'p', 1), false);
            assert.strictEqual(state.items.filter((i) => i.type === 'permission').length, 2);
            const prunedP = hydratePendingInteractiveFromSnapshot(
              'S1',
              {
                pending_permissions: [{
                  id: 1,
                  params: { toolCall: { title: 'Run cmd 2' }, options: [] },
                }],
                pending_elicitations: [],
              },
              snapshotPendingInteractiveIds('S1'),
            );
            assert.strictEqual(prunedP.perms.size, 0);

            // 3. appendLiveDeltaItems keeps new unresolved permission/elicitation alongside resolved ID 1.
            const resolvedPerm: PermissionTimelineItem = {
              type: 'permission',
              sessionId: 'S1',
              requestId: 1,
              title: 'Run cmd 1',
              options: [],
              questions: [],
              resolved: 'Allow',
            };
            const resolvedElicit: ElicitationTimelineItem = {
              type: 'elicitation',
              sessionId: 'S1',
              requestId: 1,
              mode: 'form',
              message: 'Q1',
              elicitationId: null,
              url: null,
              fields: [],
              resolved: 'Submitted',
            };
            const mergedReused = appendLiveDeltaItems(
              [resolvedPerm, resolvedElicit],
              [
                { ...resolvedPerm, resolved: null },
                { ...resolvedElicit, resolved: null },
              ],
            );
            assert.strictEqual(mergedReused.length, 4);

            // 4. Hydrated permission dedupes against duplicate live session/request_permission frame.
            state.items = [];
            state.pendingPermissions.clear();
            state.pendingElicitations.clear();
            state.resolvedInteractiveIds.clear();
            hydratePendingInteractiveFromSnapshot('S1', {
              pending_permissions: [{
                id: 42,
                params: {
                  toolCall: { title: 'Approve 42' },
                  options: [{ optionId: 'allow', name: 'Allow' }],
                },
              }],
              pending_elicitations: [],
            });
            state.items = attachPendingPermissions(state.items, 'S1');
            assert.strictEqual(state.items.length, 1);
            handleWsMessage(
              JSON.stringify({
                id: 42,
                method: 'session/request_permission',
                params: {
                  sessionId: 'S1',
                  toolCall: { title: 'Approve 42' },
                  options: [{ optionId: 'allow', name: 'Allow' }],
                },
              }),
            );
            assert.strictEqual(
              state.items.filter((i) => i.type === 'permission' && i.requestId === 42).length,
              1,
            );

            // 5. Stop button cancels pending elicitation, emits session/cancel, and clears needsInput.
            state.items = [];
            state.pendingPermissions.clear();
            state.pendingElicitations.clear();
            state.resolvedInteractiveIds.clear();
            clearedNeedsInput.length = 0;
            sentFrames.length = 0;
            handleElicitationMessage({
              id: 55,
              method: 'elicitation/create',
              params: {
                sessionId: 'S1',
                mode: 'form',
                message: 'Need input',
                elicitationId: 'eid-55',
                requestedSchema: {
                  properties: { choice: { type: 'string' } },
                  required: ['choice'],
                },
              },
            });
            assert.ok(getActivePendingElicitation());
            stopBtnEl.click();
            assert.ok(
              sentFrames.some((f) => f.method === 'session/cancel' && f.params?.sessionId === 'S1'),
            );
            const cancelledItem = state.items[0];
            assert.ok(cancelledItem?.type === 'elicitation');
            assert.strictEqual(cancelledItem.resolved, 'Cancelled');
            assert.strictEqual(state.pendingElicitations.get('S1'), undefined);
            assert.ok(clearedNeedsInput.includes('S1'));
            assert.strictEqual(isInteractiveResolved('S1', 'e', 55), true);
            assert.strictEqual(
              trySubmitPendingElicitationFromComposer('brand new prompt', [], []),
              null,
            );

            // 6. Offline submit preserves input, draft, and unresolved elicitation with disconnected notice.
            state.items = [];
            state.pendingPermissions.clear();
            state.pendingElicitations.clear();
            state.resolvedInteractiveIds.clear();
            sentFrames.length = 0;
            handleElicitationMessage({
              id: 70,
              method: 'elicitation/create',
              params: {
                sessionId: 'S1',
                mode: 'form',
                message: 'Answer me',
                requestedSchema: {
                  properties: { note: { type: 'string' } },
                  required: ['note'],
                },
              },
            });
            lastMockWs!.readyState = MockWs.CLOSED;
            promptInputEl.value = 'my important answer';
            state.drafts.set('S1', { text: 'my important answer', images: [], files: [] });
            await handleComposerSubmit(new Event('submit'));
            assert.strictEqual(promptInputEl.value, 'my important answer');
            assert.ok(state.drafts.has('S1'));
            const offlineElicit = state.items[0];
            assert.ok(offlineElicit?.type === 'elicitation');
            assert.strictEqual(offlineElicit.resolved, null);
            assert.strictEqual(sentFrames.length, 0);
            assert.strictEqual(pillEl.hidden, false);
            assert.ok(pillEl.textContent.toLowerCase().includes('disconnected'));

            // 7. Offline permission-with-questions blocks while disconnected, then submits on reconnect.
            state.items = [];
            state.pendingElicitations.clear();
            lastMockWs!.readyState = MockWs.OPEN;
            handleWsMessage(
              JSON.stringify({
                id: 71,
                method: 'session/request_permission',
                params: {
                  sessionId: 'S1',
                  toolCall: {
                    title: 'Ask',
                    rawInput: { questions: [{ question: 'Pick?', options: [{ label: 'Yes' }] }] },
                  },
                  options: [{ optionId: 'allow', name: 'Submit', kind: 'allow_once' }],
                },
              }),
            );
            lastMockWs!.readyState = MockWs.CLOSED;
            promptInputEl.value = 'Yes';
            assert.strictEqual(
              trySubmitPendingElicitationFromComposer('Yes', [], []),
              'blocked',
            );
            const perm71 = state.items[0];
            assert.ok(perm71?.type === 'permission');
            assert.ok(!perm71.resolved);
            lastMockWs!.readyState = MockWs.OPEN;
            assert.strictEqual(
              trySubmitPendingElicitationFromComposer('Yes', [], []),
              'submitted',
            );
            assert.strictEqual(perm71.resolved, 'Yes');
          },
        );
      },
    );
  } finally {
    if (state.activeTurnsTimer !== null) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    if (typeof pillEl._rsNoticeTimer === 'number') {
      clearTimeout(pillEl._rsNoticeTimer);
      pillEl._rsNoticeTimer = undefined;
    }
    resetAllClientState();
  }
});
