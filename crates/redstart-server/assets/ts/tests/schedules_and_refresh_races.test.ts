/// <reference lib="deno.ns" />
import { assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';
import { pickPreferredSession, state } from '@rs/state';
import { refreshSessions, resetSessionsUiForTest } from '@rs/sessions';
import {
  bindScheduleEvents,
  openNewScheduleWizard,
  setScheduleWizardStep,
  showSchedulesListView,
} from '@rs/schedules';

Deno.test('Scheduled Tasks wizard blocks duplicate concurrent submits, recovers on error, and ignores stale rsScheduleSaved', async () => {
  const dialog = makeMockEl('dialog', 'rs-schedules-dialog');
  const listView = makeMockEl('div', 'rs-sched-list-view');
  const listEl = makeMockEl('div', 'rs-schedules-list');
  listView.appendChild(listEl);
  const form = makeMockEl('form', 'rs-schedule-form');
  const formTitle = makeMockEl('span', 'rs-sched-form-title');
  const dialogTitle = makeMockEl('strong', 'rs-sched-dialog-title');
  const dialogSub = makeMockEl('div', 'rs-sched-dialog-subtitle');
  const newBtn = makeMockEl('button', 'rs-sched-new-btn');
  const backListBtn = makeMockEl('button', 'rs-sched-back-list-btn');
  const stepper = makeMockEl('div', 'rs-sched-stepper');
  const step1 = makeMockEl('div', 'rs-sched-step-1');
  const step2 = makeMockEl('div', 'rs-sched-step-2');
  const step3 = makeMockEl('div', 'rs-sched-step-3');
  const idInp = makeMockEl('input', 'rs-sched-id');
  const nameInp = makeMockEl('input', 'rs-sched-name');
  const promptInp = makeMockEl('textarea', 'rs-sched-prompt');
  const cwdInp = makeMockEl('input', 'rs-sched-cwd');
  const cronInp = makeMockEl('input', 'rs-sched-cron');
  const errEl = makeMockEl('div', 'rs-sched-error');
  const prevBtn = makeMockEl('button', 'rs-sched-prev-btn');
  const nextBtn = makeMockEl('button', 'rs-sched-next-btn');
  const saveBtn = makeMockEl('button', 'rs-sched-save-btn');

  const doc = makeMockDocument({
    'rs-schedules-dialog': dialog,
    'rs-sched-list-view': listView,
    'rs-schedules-list': listEl,
    'rs-schedule-form': form,
    'rs-sched-form-title': formTitle,
    'rs-sched-dialog-title': dialogTitle,
    'rs-sched-dialog-subtitle': dialogSub,
    'rs-sched-new-btn': newBtn,
    'rs-sched-back-list-btn': backListBtn,
    'rs-sched-stepper': stepper,
    'rs-sched-step-1': step1,
    'rs-sched-step-2': step2,
    'rs-sched-step-3': step3,
    'rs-sched-id': idInp,
    'rs-sched-name': nameInp,
    'rs-sched-prompt': promptInp,
    'rs-sched-cwd': cwdInp,
    'rs-sched-cron': cronInp,
    'rs-sched-error': errEl,
    'rs-sched-prev-btn': prevBtn,
    'rs-sched-next-btn': nextBtn,
    'rs-sched-save-btn': saveBtn,
  });

  const dispatchFormEv = (type: string, xhr?: object) => {
    let prevented = false;
    let stopped = false;
    form.dispatchEvent({
      type,
      detail: xhr ? { xhr } : undefined,
      preventDefault: () => {
        prevented = true;
      },
      stopImmediatePropagation: () => {
        stopped = true;
      },
    });
    return { prevented, stopped };
  };

  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    bindScheduleEvents();
    openNewScheduleWizard();

    nameInp.value = 'First Task';
    promptInp.value = 'Run diagnostics';
    setScheduleWizardStep(3);

    // 1. First save passes through and marks button saving/disabled.
    const xhr1 = { id: 1 };
    assertStrictEqual(dispatchFormEv('submit').prevented, false);
    assertStrictEqual(dispatchFormEv('htmx:beforeRequest', xhr1).prevented, false);
    assertStrictEqual(saveBtn.disabled, true);
    assertStrictEqual(saveBtn.textContent, 'Saving…');

    // 2. Duplicate submit or htmx:beforeRequest while in flight is blocked.
    const dupSubmit = dispatchFormEv('submit');
    assertStrictEqual(dupSubmit.prevented, true);
    assertStrictEqual(dupSubmit.stopped, true);
    const dupBefore = dispatchFormEv('htmx:beforeRequest', { id: 99 });
    assertStrictEqual(dupBefore.prevented, true);
    assertStrictEqual(dupBefore.stopped, true);

    // 3. Server validation error (htmx:afterRequest without rsScheduleSaved) keeps wizard open and re-enables save.
    dispatchFormEv('htmx:afterRequest', xhr1);
    assertStrictEqual(form.hidden, false);
    assertStrictEqual(saveBtn.disabled, false);
    assertStrictEqual(saveBtn.textContent, 'Save Schedule');
    assertStrictEqual(nameInp.value, 'First Task');

    // 4. Start save #2, then user cancels and opens a brand-new draft before save #2 finishes.
    const xhr2 = { id: 2 };
    assertStrictEqual(dispatchFormEv('htmx:beforeRequest', xhr2).prevented, false);
    assertStrictEqual(saveBtn.disabled, true);
    showSchedulesListView();
    openNewScheduleWizard();
    nameInp.value = 'Second Draft';
    promptInp.value = 'Keep my draft';

    // Stale rsScheduleSaved + htmx:afterRequest from cancelled save #2 must NOT wipe Second Draft.
    doc.body.dispatchEvent({ type: 'rsScheduleSaved' });
    dispatchFormEv('htmx:afterRequest', xhr2);
    assertStrictEqual(form.hidden, false);
    assertStrictEqual(listView.hidden, true);
    assertStrictEqual(nameInp.value, 'Second Draft');
    assertStrictEqual(promptInp.value, 'Keep my draft');
    assertStrictEqual(saveBtn.disabled, false);
  });
});

Deno.test('refreshSessions awaits superseding same-agent refresh instead of resolving with empty sessions', async () => {
  type Deferred<T> = { promise: Promise<T>; resolve: (val: T) => void };
  const makeDeferred = <T>(): Deferred<T> => {
    let resolve!: (val: T) => void;
    const promise = new Promise<T>((r) => {
      resolve = r;
    });
    return { promise, resolve };
  };

  const pendingFetches: Array<Deferred<Response>> = [];
  const fakeFetch = ((input: string | URL | Request) => {
    const url = String(input);
    if (url.includes('/api/sessions')) {
      const d = makeDeferred<Response>();
      pendingFetches.push(d);
      return d.promise;
    }
    return Promise.resolve(new Response(JSON.stringify({}), { status: 200 }));
  }) as typeof fetch;

  await withBrowserEnv({ document: makeMockDocument({}), fetch: fakeFetch }, async () => {
    resetAllClientState();
    resetSessionsUiForTest();
    const ws1 = {} as WebSocket;
    state.ws = ws1;
    state.activeAgentId = 'qwen';
    state.sessions = [];

    // connectAgent starts refresh #1; concurrent WS notify starts refresh #2 for the same (ws, agent).
    const p1 = refreshSessions();
    const p2 = refreshSessions();
    assertStrictEqual(pendingFetches.length, 2);

    let p1Settled = false;
    void p1.then(() => {
      p1Settled = true;
    });

    // Request #1 returns first while #2 is still in flight.
    pendingFetches[0]!.resolve(
      new Response(JSON.stringify({ sessions: [] }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      }),
    );
    await Promise.resolve();
    await Promise.resolve();
    assertStrictEqual(
      p1Settled,
      false,
      'superseded refreshSessions() must wait for the newer same-agent refresh before resolving',
    );
    assertStrictEqual(state.sessions.length, 0);

    // Request #2 resolves with real catalog -> both p2 and p1 settle with populated sessions.
    pendingFetches[1]!.resolve(
      new Response(
        JSON.stringify({
          sessions: [
            { session_id: 's-arch', title: 'Old', archived: true, updated_at: 200 },
            { session_id: 's-live', title: 'Live', archived: false, updated_at: 100 },
          ],
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    await p1;
    await p2;
    assertStrictEqual(p1Settled, true);
    assertStrictEqual(pickPreferredSession('qwen')?.sessionId, 's-live');

    // Switching agents while a refresh is in flight resolves promptly without clobbering new agent state.
    const pOld = refreshSessions();
    const ws2 = {} as WebSocket;
    state.ws = ws2;
    state.activeAgentId = 'claude';
    state.sessions = [{ sessionId: 's-claude', title: 'Claude Session' }];
    const pNew = refreshSessions();
    assertStrictEqual(pendingFetches.length, 4);

    pendingFetches[2]!.resolve(
      new Response(
        JSON.stringify({ sessions: [{ session_id: 's-stale-qwen', title: 'Stale' }] }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    await pOld;
    assertStrictEqual(state.sessions[0]?.sessionId, 's-claude');

    pendingFetches[3]!.resolve(
      new Response(
        JSON.stringify({ sessions: [{ session_id: 's-claude-2', title: 'Claude 2' }] }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      ),
    );
    await pNew;
    assertStrictEqual(state.sessions[0]?.sessionId, 's-claude-2');
  });
});
