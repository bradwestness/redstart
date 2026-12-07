/// <reference lib="deno.ns" />
import { executeLocalSlashCommand } from '@rs/commands';
import { dispatchPrompt } from '@rs/composer';
import { handleElicitationMessage, respondElicitation } from '@rs/elicitation';
import { selectSession } from '@rs/history';
import { isInteractiveResolved } from '@rs/interactive_state';
import { getActivePendingElicitation, handleInteractiveResolvedUpdate } from '@rs/phase3';
import { finishTurnForSession, setSessionActiveTurn } from '@rs/plan';
import { respondPermission } from '@rs/sessions';
import { state } from '@rs/state';
import { computeTabStatus, hasPendingInputForSession, tabStatusState } from '@rs/tab_status';
import { setLiveActivity } from '@rs/timeline';
import { prefs } from '@rs/tts';
import type {
  ElicitationTimelineItem,
  PermissionTimelineItem,
  SessionCacheEntry,
  TimelineItem,
} from '@rs/types';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

interface RpcFrame {
  method?: string;
  params?: { sessionId?: string };
}

interface TestCtx {
  promptInputEl: MockElement;
  pillEl: MockElement;
  sentFrames: RpcFrame[];
  queueFetchCalls: number;
  syncActiveTurnsCalls: number;
  startedNewCwd: string | null;
  postHandler: (path: string, body: unknown) => Promise<unknown>;
  rpcHandler: (method: string) => Promise<unknown>;
}

const makeElicit = (
  sessionId: string,
  requestId: number,
  elicitationId: string,
  message: string,
  mode: 'form' | 'url' = 'form',
): ElicitationTimelineItem => ({
  type: 'elicitation',
  sessionId,
  requestId,
  elicitationId,
  message,
  mode,
  url: null,
  fields: [],
  resolved: null,
});

const makeCacheEntry = (items: TimelineItem[]): SessionCacheEntry => ({
  items,
  planSteps: [],
  configOptions: [],
  usage: null,
  scrollTop: 0,
  isPinnedToBottom: true,
  expandedDetails: [],
  expandedTopLevelDetails: [],
});

const resolvedOf = (it: TimelineItem | undefined): string | null | undefined =>
  it && (it.type === 'permission' || it.type === 'elicitation' || it.type === 'auth_required')
    ? (it.resolved ?? null)
    : undefined;

const hasOpen = (type: 'permission' | 'elicitation'): boolean =>
  state.items.some((i) => i.type === type && !i.resolved);

const deferOpen = (ctx: TestCtx): (v: unknown) => void => {
  let resolve!: (v: unknown) => void;
  ctx.postHandler = (p) =>
    p.includes('/open') ? new Promise((r) => (resolve = r)) : Promise.resolve(null);
  return (v) => resolve(v);
};

const makePerm = (
  sessionId: string,
  requestId: number,
  title: string,
  options: PermissionTimelineItem['options'] = [],
): PermissionTimelineItem => ({
  type: 'permission',
  sessionId,
  requestId,
  title,
  options,
  questions: [],
  resolved: null,
});

function seedElicitPair(sid: string, otherSid: string, item: ElicitationTimelineItem): void {
  const other = { ...item, sessionId: otherSid, message: 'Other Q?' };
  state.sessionCache.set(sid, makeCacheEntry([item]));
  state.sessionCache.set(otherSid, makeCacheEntry([other]));
  state.pendingElicitations.set(sid, [{ ...item }]);
  state.pendingElicitations.set(otherSid, [{ ...other }]);
}

async function runRound4Suite(ctx: TestCtx): Promise<void> {
  const { promptInputEl, pillEl, sentFrames } = ctx;
  Object.assign(prefs, {
    busySendMode: 'queue',
    enterToSend: true,
    browserNotifications: false,
    voiceReplies: false,
    ttsRate: 1.0,
  });
  state.ws = new WebSocket('ws://test');
  state.activeAgentId = 'agy';
  state.cwd = '/repo';

  // 1. Active turn with pending elicitation cancelled on prompt completion.
  state.sessionId = 'A';
  state.items = [];
  let resolvePrompt!: (v: { stopReason: string }) => void;
  ctx.rpcHandler = (m) =>
    m === 'session/prompt' ? new Promise((r) => (resolvePrompt = r)) : Promise.resolve({});
  const promptPromise = dispatchPrompt({ text: 'Run task' });
  await flushAsync();
  handleElicitationMessage({
    method: 'elicitation/create',
    id: 41,
    params: {
      sessionId: 'A',
      elicitationId: 'el-41',
      message: 'Pick option',
      mode: 'form',
      requestedSchema: {
        type: 'object',
        properties: { opt: { type: 'string' } },
        required: ['opt'],
      },
    },
  });
  assert.ok(getActivePendingElicitation());
  assert.strictEqual(computeTabStatus().status, 'attention');
  finishTurnForSession('A', 'cancelled');
  resolvePrompt({ stopReason: 'cancelled' });
  await promptPromise;
  assert.strictEqual(state.pendingElicitations.has('A'), false);
  assert.strictEqual(getActivePendingElicitation(), null);
  assert.strictEqual(resolvedOf(state.items.find((i) => i.type === 'elicitation')), 'Cancelled');
  assert.strictEqual(computeTabStatus().status, 'idle');

  // 2. Background session B perm & elicitation cancelled cleanly.
  state.sessionId = 'A';
  const bgPerm = makePerm('B', 52, 'Run?');
  const bgElicit = makeElicit('B', 53, 'el-53', 'Need input');
  state.pendingPermissions.set('B', [bgPerm]);
  state.pendingElicitations.set('B', [bgElicit]);
  state.sessionCache.set('B', makeCacheEntry([{ ...bgPerm }, { ...bgElicit }]));
  tabStatusState.needsInputSessions.add('B');
  setSessionActiveTurn('B', 'Waiting for input…', 'agy');
  finishTurnForSession('B', 'cancelled');
  assert.strictEqual(state.pendingPermissions.has('B'), false);
  assert.strictEqual(state.pendingElicitations.has('B'), false);
  assert.strictEqual(hasPendingInputForSession('B'), false);
  assert.strictEqual(resolvedOf(state.sessionCache.get('B')!.items[0]), 'Cancelled');
  assert.strictEqual(resolvedOf(state.sessionCache.get('B')!.items[1]), 'Cancelled');

  // 3. /clear slash command cancels pending elicitation & starts new session.
  sentFrames.length = 0;
  state.sessionId = 'C';
  state.items = [{ type: 'user', body: 'hi' }];
  handleElicitationMessage({
    method: 'elicitation/create',
    id: 61,
    params: {
      sessionId: 'C',
      elicitationId: 'el-61',
      message: 'Wait?',
      mode: 'form',
      requestedSchema: { type: 'object', properties: { x: { type: 'string' } } },
    },
  });
  await executeLocalSlashCommand('/clear');
  assert.ok(sentFrames.some((f) => f.method === 'session/cancel' && f.params?.sessionId === 'C'));
  assert.strictEqual(state.pendingElicitations.has('C'), false);
  assert.strictEqual(state.activeTurns.has('C'), false);
  assert.strictEqual(hasPendingInputForSession('C'), false);
  assert.strictEqual(ctx.startedNewCwd, '/repo');

  // 4. Replay-scoped handleInteractiveResolvedUpdate isolates S2 from S1.
  state.resolvedInteractiveIds.clear();
  state.pendingElicitations.clear();
  state.pendingPermissions.clear();
  state.sessionCache.clear();
  const cachedElicit = makeElicit('S1', 7, 'el-7', 'Q?');
  seedElicitPair('S1', 'S2', cachedElicit);
  const resolveOpen = deferOpen(ctx);
  setSessionActiveTurn('S1', 'Waiting for input…', 'agy');
  const openP = selectSession({ sessionId: 'S1', cwd: '/repo', title: 'S1' }, false);
  assert.strictEqual(state.isReplaying, true);
  state.replayBuffer!.push({ ...cachedElicit });
  handleInteractiveResolvedUpdate('S2', {
    kind: 'elicitation',
    requestId: 7,
    elicitationId: 'el-7',
  });
  assert.strictEqual(resolvedOf(state.items[0]), null);
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), null);
  assert.strictEqual(state.activityLabel, 'Waiting for input…');
  assert.strictEqual(resolvedOf(state.sessionCache.get('S2')!.items[0]), 'Answered');
  handleInteractiveResolvedUpdate('S1', {
    kind: 'elicitation',
    requestId: 7,
    elicitationId: 'el-7',
  });
  assert.strictEqual(resolvedOf(state.items[0]), 'Answered');
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), 'Answered');
  assert.strictEqual(isInteractiveResolved('S1', 'eid', 'el-7'), true);
  assert.strictEqual(state.activityLabel, 'Working…');
  assert.strictEqual(computeTabStatus().status, 'working');
  resolveOpen({
    items: [{ kind: 'user', body: 'hi' }],
    pending_elicitations: [{
      method: 'elicitation/create',
      id: 7,
      params: { sessionId: 'S1', elicitationId: 'el-7', message: 'Q?' },
    }],
    active_turn: { label: 'Working…', agent_id: 'agy' },
  });
  await openP;
  assert.strictEqual(getActivePendingElicitation(), null);
  assert.strictEqual(hasOpen('elicitation'), false);

  // 5. Replay-scoped elicitation/complete isolates S2B from S1B.
  state.resolvedInteractiveIds.clear();
  state.pendingElicitations.clear();
  const cachedE2 = makeElicit('S1B', 17, 'el-17', 'URL auth', 'url');
  seedElicitPair('S1B', 'S2B', cachedE2);
  const resolveOpen2 = deferOpen(ctx);
  setSessionActiveTurn('S1B', 'Waiting for input…', 'agy');
  const openP2 = selectSession({ sessionId: 'S1B', cwd: '/repo', title: 'S1B' }, false);
  state.replayBuffer!.push({ ...cachedE2 });
  handleElicitationMessage({
    method: 'elicitation/complete',
    params: { sessionId: 'S2B', elicitationId: 'el-17' },
  });
  assert.strictEqual(resolvedOf(state.items[0]), null);
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), null);
  assert.strictEqual(resolvedOf(state.sessionCache.get('S2B')!.items[0]), 'Completed');
  handleElicitationMessage({
    method: 'elicitation/complete',
    params: { sessionId: 'S1B', elicitationId: 'el-17' },
  });
  assert.strictEqual(resolvedOf(state.items[0]), 'Completed');
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), 'Completed');
  assert.strictEqual(state.activityLabel, 'Working…');
  resolveOpen2({
    items: [{ kind: 'user', body: 'hi' }],
    active_turn: { label: 'Working…', agent_id: 'agy' },
  });
  await openP2;
  assert.strictEqual(hasOpen('elicitation'), false);

  // 6. respondPermission during replay marks replayBuffer and filters stale snapshot perm.
  state.resolvedInteractiveIds.clear();
  const cachedP = makePerm('S3', 9, 'Run tool', [
    { optionId: 'ok', name: 'Allow', kind: 'allow_once' },
  ]);
  state.sessionCache.set('S3', makeCacheEntry([cachedP]));
  state.pendingPermissions.set('S3', [{ ...cachedP }]);
  const resolveOpen3 = deferOpen(ctx);
  const openP3 = selectSession({ sessionId: 'S3', cwd: '/repo', title: 'S3' }, false);
  state.replayBuffer!.push({ ...cachedP });
  const s3Item = state.items[0];
  assert.ok(s3Item?.type === 'permission');
  assert.strictEqual(respondPermission(s3Item, cachedP.options[0] ?? null), true);
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), 'Allow');
  state.replayBuffer!.push({ ...cachedP, resolved: null });
  resolveOpen3({
    items: [{ kind: 'user', body: 'go' }],
    pending_permissions: [{
      id: 9,
      params: { toolCall: { title: 'Run tool' }, options: cachedP.options },
    }],
  });
  await openP3;
  assert.strictEqual(hasOpen('permission'), false);

  // 7. respondElicitation during replay marks replayBuffer and filters stale snapshot elicit.
  state.resolvedInteractiveIds.clear();
  const cachedE3 = makeElicit('S3E', 19, 'el-19', 'Confirm?');
  state.sessionCache.set('S3E', makeCacheEntry([cachedE3]));
  state.pendingElicitations.set('S3E', [{ ...cachedE3 }]);
  const resolveOpen3E = deferOpen(ctx);
  const openP3E = selectSession({ sessionId: 'S3E', cwd: '/repo', title: 'S3E' }, false);
  state.replayBuffer!.push({ ...cachedE3 });
  const s3eItem = state.items[0];
  assert.ok(s3eItem?.type === 'elicitation');
  assert.strictEqual(respondElicitation(s3eItem, 'accept', { ok: true }), true);
  assert.strictEqual(resolvedOf(state.replayBuffer![0]), 'Submitted');
  state.replayBuffer!.push({ ...cachedE3, resolved: null });
  resolveOpen3E({
    items: [{ kind: 'user', body: 'go' }],
    pending_elicitations: [{
      method: 'elicitation/create',
      id: 19,
      params: { sessionId: 'S3E', elicitationId: 'el-19', message: 'Confirm?' },
    }],
  });
  await openP3E;
  assert.strictEqual(hasOpen('elicitation'), false);

  // 8. Transient busy recovery restores draft & attachments without draining queue.
  state.sessionId = 'S4';
  state.items = [{ type: 'user', body: 'older' }];
  state.sessionCache.delete('S4');
  state.drafts.clear();
  state.activeTurns.clear();
  state.localPromptSessions.clear();
  state.pendingPermissions.set('S4', [makePerm('S4', 99, 'Prior turn perm')]);
  ctx.queueFetchCalls = 0;
  ctx.syncActiveTurnsCalls = 0;
  promptInputEl.value = '';
  ctx.rpcHandler = (m) =>
    m === 'session/prompt'
      ? Promise.reject(new Error('Previous turn is still being cancelled'))
      : Promise.resolve({});
  await dispatchPrompt({
    text: 'follow up',
    images: [{ mimeType: 'image/png', data: 'AA==', name: 'a.png' }],
    files: [],
  });
  assert.strictEqual(state.items.length, 1);
  assert.strictEqual(state.sessionCache.get('S4')!.items.length, 1);
  assert.strictEqual(promptInputEl.value, 'follow up');
  assert.strictEqual(state.pendingImages.length, 1);
  assert.strictEqual(pillEl.hidden, false);
  assert.ok(pillEl.textContent.includes('Previous turn is still wrapping up'));
  assert.strictEqual(state.activeTurns.has('S4'), true);
  assert.strictEqual(state.localPromptSessions.has('S4'), false);
  assert.strictEqual(state.pendingPermissions.has('S4'), true);
  assert.strictEqual(ctx.queueFetchCalls, 0);
  assert.ok(ctx.syncActiveTurnsCalls >= 1);
  setLiveActivity(null);
  assert.strictEqual(pillEl.hidden, false);
  assert.ok(pillEl.textContent.includes('Previous turn is still wrapping up'));
  setLiveActivity('Working…');
  assert.strictEqual(pillEl.dataset.rsNotice, undefined);
  setLiveActivity(null);
  assert.strictEqual(pillEl.hidden, true);
  if (typeof pillEl._rsNoticeTimer === 'number') {
    clearTimeout(pillEl._rsNoticeTimer);
    pillEl._rsNoticeTimer = undefined;
  }

  // 9. Transient busy failure after switching to S6 saves draft to S5 without clobbering S6.
  state.sessionId = 'S5';
  state.items = [];
  state.pendingImages = [];
  state.pendingFiles = [];
  state.sessionCache.delete('S5');
  state.drafts.clear();
  promptInputEl.value = '';
  let rejectBusy!: (err: Error) => void;
  ctx.rpcHandler = (m) =>
    m === 'session/prompt' ? new Promise((_, rej) => (rejectBusy = rej)) : Promise.resolve({});
  const p5 = dispatchPrompt({ text: 'saved draft for S5', images: [], files: [] });
  await flushAsync();
  state.sessionId = 'S6';
  state.items = [{ type: 'user', body: 'S6 msg' }];
  setLiveActivity(null);
  promptInputEl.value = 'typing in S6';
  rejectBusy(new Error('Session is busy'));
  await p5;
  assert.strictEqual(state.sessionCache.get('S5')!.items.length, 0);
  assert.strictEqual(state.drafts.get('S5')!.text, 'saved draft for S5');
  assert.strictEqual(promptInputEl.value, 'typing in S6');
  assert.strictEqual(pillEl.hidden, true);
}

Deno.test('round-4 interactive lifecycle, replay resolution scoping, and transient busy recovery', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = '/repo';
  const promptInputEl = makeMockEl('textarea', 'rs-prompt-input');
  const pillEl = makeMockEl('div', 'rs-activity-pill');
  pillEl.hidden = true;
  const mockDoc = makeMockDocument(
    {
      'rs-prompt-input': promptInputEl,
      'rs-activity-pill': pillEl,
      'rs-live-progress': makeMockEl('div', 'rs-live-progress'),
      'rs-stop-btn': makeMockEl('button', 'rs-stop-btn'),
      'rs-session-title': makeMockEl('span', 'rs-session-title'),
    },
    shellEl,
  );
  const ctx: TestCtx = {
    promptInputEl,
    pillEl,
    sentFrames: [],
    queueFetchCalls: 0,
    syncActiveTurnsCalls: 0,
    startedNewCwd: null,
    postHandler: () => Promise.resolve(null),
    rpcHandler: () => Promise.resolve({}),
  };
  class MockWs {
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 1;
    send(raw: string) {
      ctx.sentFrames.push(JSON.parse(raw) as RpcFrame);
    }
    close() {
      this.readyState = 3;
    }
  }
  const noop = () => {};
  const noopAsync = () => Promise.resolve();
  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        WebSocket: MockWs,
        location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
        matchMedia: () => ({ matches: false }),
      },
      () =>
        withAppHooks(
          {
            renderSessions: noop,
            renderConfigOptions: noop,
            renderPlanBar: noop,
            updateJumpLatestBtn: noop,
            renderPendingAttachments: noop,
            refreshSessions: noopAsync,
            renderTimeline: noop,
            refreshInspector: noop,
            applyPrefsUI: noop,
            updateTopbarCwd: noop,
            renderSlashPopup: noop,
            syncComposerActionButton: noop,
            ttsFlush: noop,
            ttsStop: noop,
            fetchSessionQueue: noop,
            ensureSessionConnectedForSend: () => Promise.resolve(true),
            updateMeta: noopAsync,
            startNewSession: (cwd) => ((ctx.startedNewCwd = cwd ?? null), Promise.resolve('NEW')),
            syncActiveTurns: () => void (ctx.syncActiveTurnsCalls += 1),
          },
          () =>
            withApiClient(
              {
                get: <T>(url: string) => {
                  if (url.includes('/api/active-turns')) {
                    ctx.syncActiveTurnsCalls += 1;
                    return Promise.resolve(null as T);
                  }
                  if (url.startsWith('/api/queue')) {
                    ctx.queueFetchCalls += 1;
                    return Promise.resolve([] as T);
                  }
                  return Promise.resolve({ sessions: [] } as T);
                },
                post: <T>(path: string, body: unknown) =>
                  ctx.postHandler(path, body).then((v) => v as T | null),
                rpcCall: <T>(method: string) => ctx.rpcHandler(method).then((v) => v as T),
              },
              () => runRound4Suite(ctx),
            ),
        ),
    );
  } finally {
    if (state.activeTurnsTimer !== null) clearTimeout(state.activeTurnsTimer);
    if (typeof pillEl._rsNoticeTimer === 'number') clearTimeout(pillEl._rsNoticeTimer);
    resetAllClientState();
  }
});
