/// <reference lib="deno.ns" />
import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';
import { pickPreferredSession, state } from '@rs/state';
import { renderSessions } from '@rs/sessions';
import { applyPrefsUI, openPrefsDialog, selectPrefsTab } from '@rs/prefs';
import { prefs } from '@rs/tts';
import {
  bindScheduleEvents,
  openNewScheduleWizard,
  openSchedulesDialog,
  setScheduleWizardStep,
} from '@rs/schedules';

Deno.test('pickPreferredSession skips archived saved/tab sessions and returns null when none active', async () => {
  await withBrowserEnv({ document: makeMockDocument({}) }, () => {
    resetAllClientState();
    state.sessions = [
      { sessionId: 's-arch-1', title: 'Archived 1', updated_at: 200 },
      { sessionId: 's-arch-2', title: 'Archived 2', updated_at: 100 },
    ];
    state.meta = {
      's-arch-1': { session_id: 's-arch-1', archived: true },
      's-arch-2': { session_id: 's-arch-2', archived: true },
    };
    state.savedState.last_sessions_by_agent = { qwen: 's-arch-1' };
    globalThis.sessionStorage.setItem('rs_tab_session:qwen', 's-arch-1');

    // All sessions archived -> must return null so caller opens a brand-new session.
    assertStrictEqual(pickPreferredSession('qwen'), null);

    // Adding an unarchived session falls back to it rather than the archived saved pointer.
    state.sessions.push({ sessionId: 's-active', title: 'Active', updated_at: 50 });
    state.meta['s-active'] = { session_id: 's-active', archived: false };
    assertStrictEqual(pickPreferredSession('qwen')?.sessionId, 's-active');

    // Non-archived saved pointer still wins over other unarchived sessions.
    state.sessions.push({ sessionId: 's-active-2', title: 'Active 2', updated_at: 300 });
    state.meta['s-active-2'] = { session_id: 's-active-2', archived: false };
    globalThis.sessionStorage.setItem('rs_tab_session:qwen', 's-active');
    assertStrictEqual(pickPreferredSession('qwen')?.sessionId, 's-active');
  });
});

Deno.test('Preferences 5-tab switcher toggles panels and collapses TTS controls when off', async () => {
  const dialog = makeMockEl('dialog', 'rs-prefs-dialog');
  const tabs = makeMockEl('div', 'rs-prefs-tabs');
  const tabGen = makeMockEl('button', 'rs-prefs-tab-general');
  tabGen.dataset.prefsTab = 'general';
  const tabDisplay = makeMockEl('button', 'rs-prefs-tab-display');
  tabDisplay.dataset.prefsTab = 'display';
  const tabAlerts = makeMockEl('button', 'rs-prefs-tab-alerts');
  tabAlerts.dataset.prefsTab = 'alerts';
  const tabVoice = makeMockEl('button', 'rs-prefs-tab-voice');
  tabVoice.dataset.prefsTab = 'voice';
  const tabAuth = makeMockEl('button', 'rs-prefs-tab-auth');
  tabAuth.dataset.prefsTab = 'auth';
  tabs.appendChild(tabGen);
  tabs.appendChild(tabDisplay);
  tabs.appendChild(tabAlerts);
  tabs.appendChild(tabVoice);
  tabs.appendChild(tabAuth);

  const panelGen = makeMockEl('div', 'rs-prefs-panel-general');
  panelGen.dataset.prefsPanel = 'general';
  const panelDisplay = makeMockEl('div', 'rs-prefs-panel-display');
  panelDisplay.dataset.prefsPanel = 'display';
  const panelAlerts = makeMockEl('div', 'rs-prefs-panel-alerts');
  panelAlerts.dataset.prefsPanel = 'alerts';
  const panelVoice = makeMockEl('div', 'rs-prefs-panel-voice');
  panelVoice.dataset.prefsPanel = 'voice';
  const panelAuth = makeMockEl('div', 'rs-prefs-panel-auth');
  panelAuth.dataset.prefsPanel = 'auth';
  const ttsControls = makeMockEl('div', 'rs-pref-tts-controls');
  panelVoice.appendChild(ttsControls);

  dialog.appendChild(tabs);
  dialog.appendChild(panelGen);
  dialog.appendChild(panelDisplay);
  dialog.appendChild(panelAlerts);
  dialog.appendChild(panelVoice);
  dialog.appendChild(panelAuth);

  const doc = makeMockDocument({
    'rs-prefs-dialog': dialog,
    'rs-prefs-tabs': tabs,
    'rs-prefs-tab-general': tabGen,
    'rs-prefs-tab-display': tabDisplay,
    'rs-prefs-tab-alerts': tabAlerts,
    'rs-prefs-tab-voice': tabVoice,
    'rs-prefs-tab-auth': tabAuth,
    'rs-prefs-panel-general': panelGen,
    'rs-prefs-panel-display': panelDisplay,
    'rs-prefs-panel-alerts': panelAlerts,
    'rs-prefs-panel-voice': panelVoice,
    'rs-prefs-panel-auth': panelAuth,
    'rs-pref-tts-controls': ttsControls,
  });

  await withBrowserEnv({
    document: doc,
    speechSynthesis: { getVoices: () => [], cancel: () => {}, speak: () => {} },
    SpeechSynthesisUtterance: class {},
  }, () => {
    resetAllClientState();
    prefs.voiceReplies = false;
    openPrefsDialog('general');
    assertStrictEqual(panelGen.hidden, false);
    assertStrictEqual(panelDisplay.hidden, true);
    assertStrictEqual(panelAlerts.hidden, true);
    assertStrictEqual(panelVoice.hidden, true);
    assertStrictEqual(panelAuth.hidden, true);
    assertStrictEqual(ttsControls.hidden, true);

    selectPrefsTab('display');
    assertStrictEqual(panelGen.hidden, true);
    assertStrictEqual(panelDisplay.hidden, false);
    assertStrictEqual(tabDisplay.getAttribute('aria-selected'), 'true');

    selectPrefsTab('alerts');
    assertStrictEqual(panelDisplay.hidden, true);
    assertStrictEqual(panelAlerts.hidden, false);
    assertStrictEqual(tabAlerts.getAttribute('aria-selected'), 'true');

    selectPrefsTab('voice');
    assertStrictEqual(panelAlerts.hidden, true);
    assertStrictEqual(panelVoice.hidden, false);
    assertStrictEqual(tabVoice.getAttribute('aria-selected'), 'true');

    prefs.voiceReplies = true;
    applyPrefsUI();
    assertStrictEqual(ttsControls.hidden, false);

    selectPrefsTab('auth');
    assertStrictEqual(panelAuth.hidden, false);
    assertStrictEqual(panelVoice.hidden, true);
  });
});

Deno.test('Scheduled Tasks opens list-first and walks through the 3-step wizard', async () => {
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
  for (const s of [1, 2, 3]) {
    const b = makeMockEl('button');
    b.dataset.schedStep = String(s);
    stepper.appendChild(b);
  }
  const step1 = makeMockEl('div', 'rs-sched-step-1');
  const step2 = makeMockEl('div', 'rs-sched-step-2');
  const step3 = makeMockEl('div', 'rs-sched-step-3');
  const nameInp = makeMockEl('input', 'rs-sched-name');
  const promptInp = makeMockEl('textarea', 'rs-sched-prompt');
  const cwdInp = makeMockEl('input', 'rs-sched-cwd');
  const cronInp = makeMockEl('input', 'rs-sched-cron');
  const errEl = makeMockEl('div', 'rs-sched-error');
  const prevBtn = makeMockEl('button', 'rs-sched-prev-btn');
  const nextBtn = makeMockEl('button', 'rs-sched-next-btn');
  const saveBtn = makeMockEl('button', 'rs-sched-save-btn');
  const revName = makeMockEl('strong', 'rs-sched-review-name');
  const revWhen = makeMockEl('span', 'rs-sched-review-when');
  const revTarget = makeMockEl('span', 'rs-sched-review-target');

  const els = {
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
    'rs-sched-name': nameInp,
    'rs-sched-prompt': promptInp,
    'rs-sched-cwd': cwdInp,
    'rs-sched-cron': cronInp,
    'rs-sched-error': errEl,
    'rs-sched-prev-btn': prevBtn,
    'rs-sched-next-btn': nextBtn,
    'rs-sched-save-btn': saveBtn,
    'rs-sched-review-name': revName,
    'rs-sched-review-when': revWhen,
    'rs-sched-review-target': revTarget,
  };
  const doc = makeMockDocument(els);

  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    bindScheduleEvents();
    openSchedulesDialog();

    // Opens to list view first (wizard hidden).
    assertStrictEqual(listView.hidden, false);
    assertStrictEqual(form.hidden, true);
    assertStrictEqual(newBtn.hidden, false);
    assertStrictEqual(backListBtn.hidden, true);

    // Entering wizard shows Step 1 only and blocks advancing with empty name/prompt.
    openNewScheduleWizard();
    assertStrictEqual(listView.hidden, true);
    assertStrictEqual(form.hidden, false);
    assertStrictEqual(step1.hidden, false);
    assertStrictEqual(step2.hidden, true);
    assertStrictEqual(saveBtn.hidden, true);

    setScheduleWizardStep(2);
    assertStrictEqual(step1.hidden, false);
    assert(errEl.textContent.includes('task name'), 'should report missing task name');

    nameInp.value = 'Morning CI';
    promptInp.value = 'Check CI failures';
    setScheduleWizardStep(2);
    assertStrictEqual(step1.hidden, true);
    assertStrictEqual(step2.hidden, false);
    assertStrictEqual(prevBtn.hidden, false);

    setScheduleWizardStep(3);
    assertStrictEqual(step3.hidden, false);
    assertStrictEqual(nextBtn.hidden, true);
    assertStrictEqual(saveBtn.hidden, false);
    assertStrictEqual(revName.textContent, 'Morning CI');

    // Saving via HTMX returns cleanly to the list view.
    form.dispatchEvent({ type: 'htmx:beforeRequest' });
    doc.body.dispatchEvent({ type: 'rsScheduleSaved' });
    assertStrictEqual(listView.hidden, false);
    assertStrictEqual(form.hidden, true);
  });
});

Deno.test('Scheduled Tasks wizard prevents premature Enter submit in Create mode and validates hidden Step-1 fields in Edit mode', async () => {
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
  for (const s of [1, 2, 3]) {
    const b = makeMockEl('button');
    b.dataset.schedStep = String(s);
    stepper.appendChild(b);
  }
  const step1 = makeMockEl('div', 'rs-sched-step-1');
  const step2 = makeMockEl('div', 'rs-sched-step-2');
  const step3 = makeMockEl('div', 'rs-sched-step-3');
  const idInp = makeMockEl('input', 'rs-sched-id');
  const nameInp = makeMockEl('input', 'rs-sched-name');
  const promptInp = makeMockEl('textarea', 'rs-sched-prompt');
  const cwdInp = makeMockEl('input', 'rs-sched-cwd');
  const cronInp = makeMockEl('input', 'rs-sched-cron');
  const customCronInp = makeMockEl('input', 'rs-sched-cron-custom');
  const errEl = makeMockEl('div', 'rs-sched-error');
  const prevBtn = makeMockEl('button', 'rs-sched-prev-btn');
  const nextBtn = makeMockEl('button', 'rs-sched-next-btn');
  const saveBtn = makeMockEl('button', 'rs-sched-save-btn');
  const editBtn = makeMockEl('button');
  editBtn.dataset.editSchedule = JSON.stringify({
    id: 'sched-42',
    name: 'Nightly Sweep',
    prompt: 'Run nightly checks',
    cron_expr: '0 8 * * 1-5',
    cwd: '/srv/app',
    agent_id: '',
    reuse_session: false,
  });
  listEl.appendChild(editBtn);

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
    'rs-sched-cron-custom': customCronInp,
    'rs-sched-error': errEl,
    'rs-sched-prev-btn': prevBtn,
    'rs-sched-next-btn': nextBtn,
    'rs-sched-save-btn': saveBtn,
  });

  const dispatchFormEv = (type: 'submit' | 'htmx:beforeRequest') => {
    let prevented = false;
    let stopped = false;
    form.dispatchEvent({
      type,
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

    // Pressing Enter (implicit submit) on Step 1 with valid fields advances to Step 2 instead of posting.
    nameInp.value = 'Daily Build';
    promptInp.value = 'Run cargo test';
    const step1Submit = dispatchFormEv('submit');
    assertStrictEqual(step1Submit.prevented, true);
    assertStrictEqual(step1Submit.stopped, true);
    assertStrictEqual(step1.hidden, true);
    assertStrictEqual(step2.hidden, false);

    // Pressing Enter on Step 2 advances to Step 3 instead of skipping Step 3.
    const step2Submit = dispatchFormEv('submit');
    assertStrictEqual(step2Submit.prevented, true);
    assertStrictEqual(step2Submit.stopped, true);
    assertStrictEqual(step2.hidden, true);
    assertStrictEqual(step3.hidden, false);

    // Submitting on Step 3 with valid inputs passes through both submit and htmx:beforeRequest.
    assertStrictEqual(dispatchFormEv('submit').prevented, false);
    assertStrictEqual(dispatchFormEv('htmx:beforeRequest').prevented, false);

    // Edit mode: jumping to Step 3 with cleared hidden Step-1 name must jump back to Step 1 with error.
    doc.body.dispatchEvent({ type: 'rsScheduleSaved' });
    const prevElement = globalThis.Element;
    (globalThis as unknown as { Element: unknown }).Element = Object.getPrototypeOf(editBtn)
      .constructor;
    try {
      listEl.dispatchEvent({ type: 'click', target: editBtn });
    } finally {
      (globalThis as unknown as { Element: unknown }).Element = prevElement;
    }
    assertStrictEqual(form.hidden, false);
    assertStrictEqual(idInp.value, 'sched-42');

    nameInp.value = '   ';
    setScheduleWizardStep(3, true);
    assertStrictEqual(step3.hidden, false);
    assertStrictEqual(step1.hidden, true);

    const invalidEditSubmit = dispatchFormEv('submit');
    assertStrictEqual(invalidEditSubmit.prevented, true);
    assertStrictEqual(step1.hidden, false);
    assertStrictEqual(step3.hidden, true);
    assert(errEl.textContent.includes('task name'), 'must display missing task name error');
    assertStrictEqual(nameInp.focused, true);

    // Restoring name allows Edit submission from Step 2 directly.
    nameInp.value = 'Nightly Sweep';
    setScheduleWizardStep(2, true);
    assertStrictEqual(dispatchFormEv('submit').prevented, false);
  });
});

Deno.test('renderSessions shows start-truncated CWD indicator with <bdi dir="ltr"> and hides when empty', async () => {
  const listEl = makeMockEl('div', 'rs-session-list');
  const makeRow = (sid: string) => {
    const row = makeMockEl('div');
    row.className = 'rs-session-row';
    row.dataset.sessionId = sid;
    const title = makeMockEl('div');
    title.className = 'rs-session-title';
    const cwd = makeMockEl('div');
    cwd.className = 'rs-session-cwd';
    cwd.hidden = true;
    row.appendChild(title);
    row.appendChild(cwd);
    listEl.appendChild(row);
    return { row, cwd };
  };
  const first = makeRow('s-with-cwd');
  const second = makeRow('s-no-cwd');

  const doc = makeMockDocument({ 'rs-session-list': listEl });
  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    state.sessions = [
      {
        sessionId: 's-with-cwd',
        title: 'Folio work',
        cwd: '/var/home/brad/source/repos/folio-mcp',
      },
      { sessionId: 's-no-cwd', title: 'No cwd session', cwd: '' },
    ];
    renderSessions();
    assertStrictEqual(first.cwd.hidden, false);
    assertStrictEqual(first.cwd.title, '/var/home/brad/source/repos/folio-mcp');
    assert(
      first.cwd.innerHTML.includes('rs-session-cwd-path') &&
        first.cwd.innerHTML.includes('<bdi dir="ltr">/var/home/brad/source/repos/folio-mcp</bdi>'),
      'should render CWD indicator wrapped in <bdi dir="ltr"> for start-truncation',
    );
    assertStrictEqual(second.cwd.hidden, true);
  });
});
