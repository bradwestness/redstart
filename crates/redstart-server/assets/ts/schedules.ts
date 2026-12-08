/** List-first Scheduled Tasks dialog and 3-step Create/Edit wizard controller. */
import { $, getBasePrefix, getDefaultCwd, getShellEl, isRecord } from '@rs/dom';
import { selectSession } from '@rs/history';
import {
  bindScheduleBuilderEvents,
  buildCronFromBuilder,
  describeBuilderHuman,
  parseCronIntoBuilder,
  syncScheduleBuilderDom,
} from '@rs/schedules_cron';
import { state } from '@rs/state';

export * from '@rs/schedules_cron';

export type ScheduleWizardStep = 1 | 2 | 3;

type HtmxApi = {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: string; swap: string },
  ) => Promise<unknown> | void;
};

const globalWithHtmx = globalThis as typeof globalThis & { htmx?: HtmxApi };
const boundScheduleEvents = new WeakMap<EventTarget, Set<string>>();

let wizardOpen = false;
let wizardStep: ScheduleWizardStep = 1;
let wizardEditing = false;
let wizardSaving = false;
let nextSaveToken = 0;
let activeSaveToken: number | null = null;
const xhrSaveTokens = new WeakMap<object, number>();

const strField = (obj: Record<string, unknown>, key: string): string =>
  typeof obj[key] === 'string' ? obj[key] : '';

const setVal = (id: string, val: string): void => {
  const el = $<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>(id);
  if (el) el.value = val;
};

const getVal = (id: string): string =>
  $<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>(id)?.value ?? '';

const setText = (id: string, text: string): void => {
  const el = $(id);
  if (el) el.textContent = text;
};

const setHidden = (id: string, hidden: boolean): void => {
  const el = $(id);
  if (el) el.hidden = hidden;
};

const closestBtn = (ev: Event, sel: string): HTMLButtonElement | null =>
  ev.target instanceof Element ? ev.target.closest<HTMLButtonElement>(sel) : null;

const bindOnce = (
  target: EventTarget | null,
  evName: string,
  fn: (ev: Event) => void,
  capture = false,
): void => {
  if (!target) return;
  let keys = boundScheduleEvents.get(target);
  if (!keys) {
    keys = new Set<string>();
    boundScheduleEvents.set(target, keys);
  }
  const key = capture ? `${evName}:capture` : evName;
  if (keys.has(key)) return;
  keys.add(key);
  target.addEventListener(evName, fn, capture);
};

function getHtmxXhr(ev: Event): object | null {
  const detail = (ev as Event & { detail?: unknown }).detail;
  if (!isRecord(detail)) return null;
  const xhr = detail.xhr;
  return typeof xhr === 'object' && xhr !== null ? xhr : null;
}

function setScheduleError(msg: string): void {
  const errEl = $('rs-sched-error');
  if (!errEl) return;
  errEl.textContent = msg;
  errEl.hidden = !msg;
}

function syncScheduleSaveBtn(): void {
  const saveBtn = $<HTMLButtonElement>('rs-sched-save-btn');
  if (!saveBtn) return;
  saveBtn.disabled = wizardSaving;
  saveBtn.textContent = wizardSaving
    ? 'Saving…'
    : wizardEditing
    ? 'Update Schedule'
    : 'Save Schedule';
}

function clearScheduleSaveState(): void {
  wizardSaving = false;
  activeSaveToken = null;
  syncScheduleSaveBtn();
}

export function syncScheduleReviewSummary(): void {
  const name = getVal('rs-sched-name').trim() || 'Untitled task';
  const cron = buildCronFromBuilder();
  const when = `${describeBuilderHuman()} (${cron || '—'})`;
  const sel = $<HTMLSelectElement>('rs-sched-agent');
  const agentLabel = sel?.selectedOptions[0]?.textContent?.trim() || 'Default agent';
  const cwd = getVal('rs-sched-cwd').trim() || getDefaultCwd();
  setText('rs-sched-review-name', name);
  setText('rs-sched-review-when', when);
  setText('rs-sched-review-target', `${agentLabel} · ${cwd}`);
}

export function syncScheduleBuilderUI(): void {
  syncScheduleBuilderDom(syncScheduleReviewSummary);
}

export function renderSchedRecentCwds(): void {
  const wrap = $('rs-sched-recent-cwds');
  if (!wrap) return;
  const seen = new Set<string>();
  const dirs = [
    state.cwd,
    getShellEl()?.dataset.defaultCwd ?? getDefaultCwd(),
    ...(state.sessions || []).map((s) => s.cwd),
  ]
    .map((d) => (d || '').trim())
    .filter((d): d is string => Boolean(d && !seen.has(d) && seen.add(d)))
    .slice(0, 6);
  const cur = getVal('rs-sched-cwd').trim();
  wrap.innerHTML = '';
  wrap.hidden = dirs.length <= 1;
  for (const dir of dirs) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'rs-quiet-chip rs-mono' + (dir === cur ? ' active' : '');
    b.textContent = dir.split('/').filter(Boolean).slice(-1)[0] || dir;
    b.title = dir;
    b.onclick = () => {
      setVal('rs-sched-cwd', dir);
      renderSchedRecentCwds();
      syncScheduleReviewSummary();
    };
    wrap.appendChild(b);
  }
}

function validateScheduleStep(step: ScheduleWizardStep): boolean {
  setScheduleError('');
  if (step === 1) {
    if (!getVal('rs-sched-name').trim()) {
      setScheduleError('Please enter a task name.');
      $<HTMLInputElement>('rs-sched-name')?.focus();
      return false;
    }
    if (!getVal('rs-sched-prompt').trim()) {
      setScheduleError('Please enter a prompt for this scheduled task.');
      $<HTMLTextAreaElement>('rs-sched-prompt')?.focus();
      return false;
    }
  } else if (step === 2 && !buildCronFromBuilder().trim()) {
    setScheduleError('Please enter a valid cron schedule.');
    $<HTMLInputElement>('rs-sched-cron-custom')?.focus();
    return false;
  }
  return true;
}

function blockFormSubmission(ev: Event): void {
  if (typeof ev.preventDefault === 'function') ev.preventDefault();
  const stoppable = ev as Event & { stopImmediatePropagation?: () => void };
  if (typeof stoppable.stopImmediatePropagation === 'function') {
    stoppable.stopImmediatePropagation();
  }
}

function validateScheduleFormForSubmit(): boolean {
  const invalidStep: ScheduleWizardStep | null =
    !getVal('rs-sched-name').trim() || !getVal('rs-sched-prompt').trim()
      ? 1
      : !buildCronFromBuilder().trim()
      ? 2
      : null;
  if (invalidStep !== null) {
    if (wizardStep !== invalidStep) {
      wizardStep = invalidStep;
      syncScheduleWizardView();
    }
    validateScheduleStep(invalidStep);
    return false;
  }
  setVal('rs-sched-cron', buildCronFromBuilder().trim());
  setScheduleError('');
  return true;
}

function canSubmitScheduleForm(ev: Event): boolean {
  if (!wizardOpen || wizardSaving) {
    blockFormSubmission(ev);
    return false;
  }
  if (!wizardEditing && wizardStep < 3) {
    blockFormSubmission(ev);
    setScheduleWizardStep((wizardStep + 1) as ScheduleWizardStep);
    return false;
  }
  if (!validateScheduleFormForSubmit()) {
    blockFormSubmission(ev);
    return false;
  }
  return true;
}

function handleScheduleFormSubmit(ev: Event): void {
  canSubmitScheduleForm(ev);
}

function handleScheduleBeforeRequest(ev: Event): void {
  if (!canSubmitScheduleForm(ev)) return;
  const token = ++nextSaveToken;
  wizardSaving = true;
  activeSaveToken = token;
  const xhr = getHtmxXhr(ev);
  if (xhr) xhrSaveTokens.set(xhr, token);
  syncScheduleSaveBtn();
}

function handleScheduleRequestDone(ev: Event): void {
  const xhr = getHtmxXhr(ev);
  if (xhr) {
    const token = xhrSaveTokens.get(xhr);
    if (token !== undefined && token !== activeSaveToken) return;
  }
  if (wizardSaving) clearScheduleSaveState();
}

export function syncScheduleWizardView(): void {
  setHidden('rs-sched-list-view', wizardOpen);
  setHidden('rs-schedule-form', !wizardOpen);
  setHidden('rs-sched-back-list-btn', !wizardOpen);
  setHidden('rs-sched-new-btn', wizardOpen);

  if (!wizardOpen) {
    setText('rs-sched-dialog-title', 'Scheduled Tasks');
    setText(
      'rs-sched-dialog-subtitle',
      'Automated prompts that run on redstart-server and notify your devices',
    );
    return;
  }

  const formTitle = $('rs-sched-form-title')?.textContent?.trim() || 'New Scheduled Task';
  setText('rs-sched-dialog-title', formTitle);
  setText(
    'rs-sched-dialog-subtitle',
    wizardEditing ? 'Jump to any step to update this task' : `Step ${wizardStep} of 3`,
  );

  $('rs-sched-stepper')?.querySelectorAll<HTMLButtonElement>('[data-sched-step]').forEach((btn) => {
    const s = Number(btn.dataset.schedStep);
    const active = s === wizardStep;
    btn.classList.toggle('active', active);
    btn.classList.toggle('completed', s < wizardStep);
    btn.setAttribute('aria-selected', active ? 'true' : 'false');
  });
  for (const s of [1, 2, 3] as const) {
    setHidden(`rs-sched-step-${s}`, wizardStep !== s);
  }
  setHidden('rs-sched-prev-btn', wizardStep === 1);
  setHidden('rs-sched-next-btn', wizardStep === 3);
  setHidden('rs-sched-save-btn', !wizardEditing && wizardStep !== 3);
  syncScheduleSaveBtn();
  syncScheduleReviewSummary();
}

export function setScheduleWizardStep(target: ScheduleWizardStep, skipValidation = false): void {
  if (!skipValidation && target > wizardStep) {
    for (let s = wizardStep; s < target; s += 1) {
      if (!validateScheduleStep(s as ScheduleWizardStep)) return;
    }
  }
  setScheduleError('');
  wizardStep = target;
  syncScheduleWizardView();
}

export function showSchedulesListView(): void {
  wizardOpen = false;
  wizardStep = 1;
  wizardEditing = false;
  clearScheduleSaveState();
  setScheduleError('');
  syncScheduleWizardView();
  document.body?.dispatchEvent(new CustomEvent('rs:schedules-reset-scope'));
}

export function openNewScheduleWizard(): void {
  resetScheduleForm();
  wizardOpen = true;
  wizardEditing = false;
  wizardStep = 1;
  syncScheduleWizardView();
  $<HTMLInputElement>('rs-sched-name')?.focus();
}

export function resetScheduleForm(): void {
  clearScheduleSaveState();
  setVal('rs-sched-id', '');
  setText('rs-sched-form-title', 'New Scheduled Task');
  setVal('rs-sched-name', '');
  parseCronIntoBuilder('0 8 * * 1-5');
  syncScheduleBuilderUI();
  setVal('rs-sched-cwd', state.cwd || getShellEl()?.dataset.defaultCwd || getDefaultCwd());
  renderSchedRecentCwds();
  setVal('rs-sched-prompt', '');
  const reuseEl = $<HTMLInputElement>('rs-sched-reuse');
  if (reuseEl) reuseEl.checked = false;
  setScheduleError('');
  const sel = $<HTMLSelectElement>('rs-sched-agent');
  if (sel) {
    sel.innerHTML = '<option value="">Default agent</option>';
    for (const a of state.agents || []) {
      const opt = document.createElement('option');
      opt.value = a.id;
      opt.textContent = a.label || a.id;
      sel.appendChild(opt);
    }
    if (state.activeAgentId) sel.value = state.activeAgentId;
  }
  syncScheduleReviewSummary();
}

export function refreshSchedules(): void {
  const list = $('rs-schedules-list');
  globalWithHtmx.htmx?.ajax('GET', `${getBasePrefix()}/partials/schedules`, {
    ...(list ? { source: list } : {}),
    target: '#rs-schedules-list',
    swap: 'innerHTML',
  });
}

export function openSchedulesDialog(): void {
  getShellEl()?.classList.remove('show-mobile-sidebar');
  resetScheduleForm();
  showSchedulesListView();
  document.body?.dispatchEvent(new CustomEvent('rs:schedules-reset-scope'));
  $<HTMLDialogElement>('rs-schedules-dialog')?.showModal();
  refreshSchedules();
}

export function bindScheduleEvents(): void {
  const sideBtn = $('rs-side-schedules-btn');
  if (sideBtn) sideBtn.onclick = openSchedulesDialog;
  const closeBtn = $('rs-schedules-close');
  if (closeBtn) closeBtn.onclick = () => $<HTMLDialogElement>('rs-schedules-dialog')?.close();
  const newBtn = $('rs-sched-new-btn');
  if (newBtn) newBtn.onclick = openNewScheduleWizard;
  const backListBtn = $('rs-sched-back-list-btn');
  if (backListBtn) backListBtn.onclick = showSchedulesListView;
  const resetBtn = $('rs-sched-reset-btn');
  if (resetBtn) resetBtn.onclick = showSchedulesListView;
  const prevBtn = $('rs-sched-prev-btn');
  if (prevBtn) {
    prevBtn.onclick = () => {
      if (wizardStep > 1) setScheduleWizardStep((wizardStep - 1) as ScheduleWizardStep, true);
    };
  }
  const nextBtn = $('rs-sched-next-btn');
  if (nextBtn) {
    nextBtn.onclick = () => {
      if (wizardStep < 3) setScheduleWizardStep((wizardStep + 1) as ScheduleWizardStep);
    };
  }
  bindOnce($('rs-sched-stepper'), 'click', (ev: Event) => {
    const raw = closestBtn(ev, 'button[data-sched-step]')?.dataset.schedStep;
    const step = raw ? Number(raw) : NaN;
    if (step === 1 || step === 2 || step === 3) {
      setScheduleWizardStep(step, wizardEditing);
    }
  });
  for (const id of ['rs-sched-name', 'rs-sched-cwd', 'rs-sched-agent']) {
    bindOnce($(id), 'input', syncScheduleReviewSummary);
    bindOnce($(id), 'change', syncScheduleReviewSummary);
  }

  bindScheduleBuilderEvents(bindOnce, syncScheduleBuilderUI);

  // Delegated handlers for Create / Edit / Open Run buttons inside the HTMX-rendered schedule list.
  bindOnce($('rs-schedules-list'), 'click', (ev: Event) => {
    if (closestBtn(ev, 'button[data-sched-start-new]')) {
      openNewScheduleWizard();
      return;
    }
    const openBtn = closestBtn(ev, 'button[data-open-session]');
    if (openBtn?.dataset.openSession) {
      $<HTMLDialogElement>('rs-schedules-dialog')?.close();
      void selectSession({
        sessionId: openBtn.dataset.openSession,
        cwd: openBtn.dataset.openCwd || state.cwd,
        title: openBtn.dataset.openTitle || null,
      });
      return;
    }
    const editBtn = closestBtn(ev, 'button[data-edit-schedule]');
    if (!editBtn) return;
    try {
      const parsed: unknown = JSON.parse(editBtn.dataset.editSchedule || '{}');
      if (!isRecord(parsed)) return;
      resetScheduleForm();
      const taskName = strField(parsed, 'name');
      setVal('rs-sched-id', strField(parsed, 'id'));
      setText('rs-sched-form-title', `Edit: ${taskName}`);
      setVal('rs-sched-name', taskName);
      parseCronIntoBuilder(strField(parsed, 'cron_expr') || '0 8 * * 1-5');
      syncScheduleBuilderUI();
      setVal('rs-sched-cwd', strField(parsed, 'cwd'));
      renderSchedRecentCwds();
      setVal('rs-sched-prompt', strField(parsed, 'prompt'));
      const reuseEl = $<HTMLInputElement>('rs-sched-reuse');
      if (reuseEl) reuseEl.checked = Boolean(parsed.reuse_session);
      setVal('rs-sched-agent', strField(parsed, 'agent_id'));
      wizardOpen = true;
      wizardEditing = true;
      wizardStep = 1;
      syncScheduleWizardView();
      $<HTMLInputElement>('rs-sched-name')?.focus();
    } catch { /* ignore malformed schedule payload */ }
  });

  const formEl = $('rs-schedule-form');
  bindOnce(formEl, 'submit', handleScheduleFormSubmit, true);
  bindOnce(formEl, 'htmx:beforeRequest', handleScheduleBeforeRequest);
  for (
    const evName of [
      'htmx:afterRequest',
      'htmx:sendError',
      'htmx:responseError',
      'htmx:timeout',
      'htmx:abort',
    ]
  ) {
    bindOnce(formEl, evName, handleScheduleRequestDone);
  }

  // Reset and return to the configured list when the active HTMX POST /partials/schedules succeeds.
  if (typeof document !== 'undefined' && document.body) {
    bindOnce(document.body, 'rsScheduleSaved', () => {
      if (activeSaveToken === null) return;
      resetScheduleForm();
      showSchedulesListView();
    });
  }
}
