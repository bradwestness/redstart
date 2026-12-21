/** Thin HTMX controller for session-scoped Dynamic Agent Panels in the Workspace Deck. */
import { apiGet, apiPost, authHeaders } from '@rs/api';
import { $, getBasePrefix, getShellEl, isRecord } from '@rs/dom';
import { abortActiveHostXhr, type HtmxPanelElement } from '@rs/host_stats';
import * as ps from '@rs/panel_store';
import {
  bindPanelsStripEvents,
  consumePendingPanelFocus,
  extractPanelStripItemsFromDeck,
  extractPanelStripItemsFromJson,
  focusDynamicPanelCard,
  renderPanelsStrip,
  resetPanelsStripForTest,
  setPendingPanelFocus,
} from '@rs/panels_strip';
import { appHooks, showTransientNotice, state } from '@rs/state';
import { previewFile } from '@rs/viewer';

type HtmxApi = {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: Element | string; swap: string },
  ) => Promise<unknown> | void;
};

type PanelTrackedXhr = XMLHttpRequest & {
  _rsPanelSeq?: number;
  _rsPanelCwd?: string;
  _rsPanelSessionId?: string;
};

type PanelsHtmxEvent = Event & {
  detail?: { target?: HTMLElement | null; xhr?: PanelTrackedXhr | null };
};

const globalWithHtmx = globalThis as typeof globalThis & { htmx?: HtmxApi };

let panelsBound = false;
let livePollTimer: ReturnType<typeof setInterval> | null = null;
let livePollSecs: number | null = null;
let lastKnownPanelCount = 0;
let panelsInFlight = false;
let panelsInFlightSeq: number | null = null;
const boundVisibilityDocs = new WeakSet<Document>();

function activeThemeToken(): 'dark' | 'light' {
  return document.documentElement?.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

function expectedPanelsSig(): string {
  const sid = (state.sessionId || '').trim();
  return `panels:${sid}:${state.cwd}:${activeThemeToken()}`;
}

export function isDynamicPanelsVisible(): boolean {
  if (
    typeof document === 'undefined' ||
    document.hidden ||
    document.visibilityState === 'hidden' ||
    state.inspectorTab !== 'panels'
  ) {
    return false;
  }
  const shell = getShellEl();
  if (!shell) return false;
  const isNarrow = typeof globalThis.innerWidth === 'number' && globalThis.innerWidth <= 1024;
  return isNarrow
    ? shell.classList.contains('show-mobile-inspector')
    : !shell.classList.contains('hide-inspector');
}

function isTypingInDynamicPanels(panel: HTMLElement | null | undefined): boolean {
  const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
  return Boolean(
    panel &&
      activeEl &&
      panel.contains(activeEl) &&
      (activeEl.classList?.contains('rs-panel-text-input') || activeEl.tagName === 'INPUT'),
  );
}

function isPanelsXhrInFlight(panel: HtmxPanelElement | null | undefined): boolean {
  if (panelsInFlight) return true;
  const xhr = panel?.['htmx-internal-data']?.xhr;
  return Boolean(xhr && xhr.readyState !== 4);
}

function isStalePanelsSwapXhr(xhr: PanelTrackedXhr | null | undefined): boolean {
  if (!xhr) return false;
  const curSeq = ps.getPanelStoreState().inspectorSeq.panels;
  if (xhr._rsPanelSeq !== undefined && xhr._rsPanelSeq !== curSeq) return true;
  if (xhr._rsPanelCwd !== undefined && xhr._rsPanelCwd !== state.cwd) return true;
  if (
    xhr._rsPanelSessionId !== undefined &&
    xhr._rsPanelSessionId !== (state.sessionId || '').trim()
  ) {
    return true;
  }
  return false;
}

function cancelPendingDynamicPanelsRequest(): void {
  ps.dispatchPanelAction({ type: 'inspector_panel_bumped', tab: 'panels' });
  panelsInFlight = false;
  panelsInFlightSeq = null;
  abortActiveHostXhr($<HtmxPanelElement>('rs-inspector-panel-panels'));
}

export function setPanelsBadgeCount(count: number): void {
  const safe = Math.max(0, Math.floor(count));
  lastKnownPanelCount = safe;
  const badge = $('rs-panels-tab-badge');
  if (!badge) return;
  badge.textContent = safe > 0 ? String(safe) : '';
  badge.hidden = safe <= 0;
}

function stopLivePoll(): void {
  if (livePollTimer !== null) {
    clearInterval(livePollTimer);
    livePollTimer = null;
  }
  livePollSecs = null;
}

export function syncDynamicPanelsLivePolling(refreshSecsHint?: number | null): void {
  const deck = $('rs-inspector-panel-panels')?.querySelector<HTMLElement>('.rs-panels-deck');
  const activeSid = (state.sessionId || '').trim();
  const deckSid = (deck?.dataset.panelsSessionId || '').trim();
  const deckMatchesSession = !deck || !deckSid || deckSid === activeSid;
  const rawAttr = deckMatchesSession ? deck?.dataset.panelsRefreshSecs : undefined;
  const parsedAttr = rawAttr ? Number.parseInt(rawAttr, 10) : NaN;
  const secs = typeof refreshSecsHint === 'number' && Number.isFinite(refreshSecsHint)
    ? refreshSecsHint
    : Number.isFinite(parsedAttr)
    ? parsedAttr
    : null;
  const shouldPoll = Boolean(secs && secs >= 5 && activeSid && isDynamicPanelsVisible());
  if (!shouldPoll) {
    stopLivePoll();
    return;
  }
  if (livePollTimer !== null && livePollSecs === secs) return;
  stopLivePoll();
  livePollSecs = secs;
  livePollTimer = setInterval(() => {
    if (!isDynamicPanelsVisible() || !(state.sessionId || '').trim()) {
      stopLivePoll();
      return;
    }
    const panel = $<HtmxPanelElement>('rs-inspector-panel-panels');
    if (isTypingInDynamicPanels(panel) || isPanelsXhrInFlight(panel)) {
      return;
    }
    requestDynamicPanelsPartial(true);
  }, secs! * 1000);
}

/** Loads the server-rendered Maud/HTMX Dynamic Panels partial into `#rs-inspector-panel-panels`. */
export function requestDynamicPanelsPartial(force = false): void {
  const panel = $<HtmxPanelElement>('rs-inspector-panel-panels');
  const htmx = globalWithHtmx.htmx;
  if (!panel || !htmx) return;
  const sid = (state.sessionId || '').trim();
  const sig = expectedPanelsSig();
  if (!force && state.inspectorPanelSigs.panels === sig) {
    syncDynamicPanelsLivePolling();
    return;
  }
  const nextSeq = ps.dispatchPanelAction({ type: 'inspector_panel_bumped', tab: 'panels' })
    .inspectorSeq.panels;
  abortActiveHostXhr(panel);
  panelsInFlight = false;
  panelsInFlightSeq = null;
  const url = `${getBasePrefix()}/partials/panels?session_id=${encodeURIComponent(sid)}&cwd=${
    encodeURIComponent(state.cwd)
  }&theme=${activeThemeToken()}`;
  const req = htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') {
    panelsInFlight = true;
    panelsInFlightSeq = nextSeq;
    req.catch(() => {
      if (panelsInFlightSeq === nextSeq) {
        panelsInFlight = false;
        panelsInFlightSeq = null;
        state.inspectorPanelSigs.panels = '';
      }
    }).finally(() => {
      if (panelsInFlightSeq === nextSeq) {
        panelsInFlight = false;
        panelsInFlightSeq = null;
      }
    });
  }
}

/** Synchronizes panel badge count (and partial when active) after session switch or reconnect. */
export async function syncDynamicPanelsForSession(): Promise<void> {
  const sid = (state.sessionId || '').trim();
  state.inspectorPanelSigs.panels = '';
  cancelPendingDynamicPanelsRequest();
  ps.panelEffects.cancel(ps.PANEL_EFFECT_SLOTS.DYNAMIC_PANELS_BADGE);
  if (!sid) {
    setPanelsBadgeCount(0);
    renderPanelsStrip([]);
    stopLivePoll();
    if (state.inspectorTab === 'panels') requestDynamicPanelsPartial(true);
    return;
  }
  if (state.inspectorTab === 'panels') {
    requestDynamicPanelsPartial(true);
    return;
  }
  stopLivePoll();
  await ps.panelEffects.runLatest(ps.PANEL_EFFECT_SLOTS.DYNAMIC_PANELS_BADGE, async (ctx) => {
    try {
      const res = await apiGet<unknown>(
        `/api/sessions/${encodeURIComponent(sid)}/panels?cwd=${encodeURIComponent(state.cwd)}`,
        { signal: ctx.signal },
      );
      if (!ctx.isCurrent() || (state.sessionId || '').trim() !== sid) return;
      const count = isRecord(res) && typeof res.count === 'number' ? res.count : 0;
      setPanelsBadgeCount(count);
      renderPanelsStrip(extractPanelStripItemsFromJson(res));
    } catch { /* transient network error or abort; leave badge as-is */ }
  });
}

/** Handles live `redstart/phone_action` `panels_changed` WebSocket notifications. */
export function handlePanelsChangedAction(params: Record<string, unknown>): boolean {
  if (params.action !== 'panels_changed') return false;
  const targetSid = typeof params.session_id === 'string' ? params.session_id.trim() : '';
  const reason = typeof params.reason === 'string' ? params.reason : '';
  if (!targetSid || targetSid !== state.sessionId) return true;
  state.inspectorPanelSigs.panels = '';
  if (reason === 'upserted' && lastKnownPanelCount === 0) {
    appHooks.openWorkspaceInspector(true);
    appHooks.switchInspectorTab('panels');
    requestDynamicPanelsPartial(true);
    return true;
  }
  if (state.inspectorTab === 'panels') {
    requestDynamicPanelsPartial(true);
  } else {
    void syncDynamicPanelsForSession();
  }
  return true;
}

async function postPanelAction(
  panelId: string,
  payload: Record<string, unknown>,
): Promise<Record<string, unknown> | null> {
  const sid = (state.sessionId || '').trim();
  if (!sid) return null;
  const res = await apiPost<unknown>(
    `/api/sessions/${encodeURIComponent(sid)}/panels/${encodeURIComponent(panelId)}/action`,
    {
      ...payload,
      agent_id: state.activeAgentId || undefined,
      cwd: state.cwd || undefined,
    },
  );
  return isRecord(res) ? res : null;
}

function confirmIfRequired(el: HTMLElement): boolean {
  const promptText = el.dataset.panelConfirm;
  if (!promptText) return true;
  return typeof globalThis.confirm === 'function' ? globalThis.confirm(promptText) : true;
}

async function handlePanelClick(ev: Event): Promise<void> {
  const target = ev.target instanceof Element ? ev.target : null;
  if (!target) return;

  const copyBtn = target.closest<HTMLElement>('button[data-panel-copy]');
  if (copyBtn?.dataset.panelCopy !== undefined) {
    try {
      await navigator.clipboard?.writeText(copyBtn.dataset.panelCopy);
      showTransientNotice('Copied to clipboard.');
    } catch {
      showTransientNotice('Copy failed.');
    }
    return;
  }

  const openBtn = target.closest<HTMLElement>('button[data-panel-open-file]');
  if (openBtn?.dataset.panelOpenFile) {
    void previewFile(openBtn.dataset.panelOpenFile);
    return;
  }

  const dismissBtn = target.closest<HTMLElement>('button[data-panel-dismiss]');
  if (dismissBtn?.dataset.panelDismiss && state.sessionId) {
    const pid = dismissBtn.dataset.panelDismiss;
    try {
      const url = `${getBasePrefix()}/api/sessions/${encodeURIComponent(state.sessionId)}/panels/${
        encodeURIComponent(pid)
      }`;
      const res = await fetch(url, { method: 'DELETE', headers: authHeaders() });
      if (!res.ok) throw new Error(`${res.status}`);
      requestDynamicPanelsPartial(true);
    } catch {
      showTransientNotice('Failed dismissing panel.');
    }
    return;
  }

  const actionBtn = target.closest<HTMLElement>(
    'button.rs-panel-action-btn[data-panel-action-id], button.rs-panel-pick-btn[data-panel-action-id]',
  );
  if (!actionBtn) return;
  const panelId = actionBtn.dataset.panelId;
  const actionId = actionBtn.dataset.panelActionId;
  if (!panelId || !actionId || !confirmIfRequired(actionBtn)) return;

  actionBtn.setAttribute('disabled', 'true');
  try {
    const res = await postPanelAction(panelId, {
      kind: 'invoke_action',
      action_id: actionId,
      value: actionBtn.dataset.panelPickValue,
    });
    if (res?.mode === 'suggest_terminal') {
      showTransientNotice('Suggested command sent to Private Shell.');
    } else if (res?.mode === 'enqueued') {
      showTransientNotice('Sent panel action to agent.');
    }
  } catch {
    showTransientNotice('Panel action failed.');
  } finally {
    actionBtn.removeAttribute('disabled');
  }
}

async function handlePanelChange(ev: Event): Promise<void> {
  const input = ev.target instanceof HTMLInputElement &&
      ev.target.classList.contains('rs-panel-check-input')
    ? ev.target
    : null;
  if (!input) return;
  const panelId = input.dataset.panelId;
  const checklistId = input.dataset.panelChecklist;
  const itemId = input.dataset.panelItem;
  if (!panelId || !checklistId || !itemId) return;
  const nextChecked = input.checked;
  input.closest('.rs-panel-check-item')?.classList.toggle('is-checked', nextChecked);
  try {
    await postPanelAction(panelId, {
      kind: 'toggle_checklist',
      checklist_id: checklistId,
      item_id: itemId,
      checked: nextChecked,
    });
  } catch {
    input.checked = !nextChecked;
    input.closest('.rs-panel-check-item')?.classList.toggle('is-checked', !nextChecked);
    showTransientNotice('Failed saving checklist update.');
  }
}

function isPanelInputForm(target: EventTarget | null | undefined): target is HTMLFormElement {
  if (!target || typeof target !== 'object') return false;
  const candidate = target as Partial<HTMLFormElement>;
  return (
    candidate.tagName === 'FORM' &&
    Boolean(candidate.classList?.contains('rs-panel-input-form')) &&
    typeof candidate.querySelector === 'function'
  );
}

function syncPanelInputSubmitState(form: HTMLFormElement): void {
  const input = form.querySelector<HTMLInputElement>('input.rs-panel-text-input');
  const submitBtn = form.querySelector<HTMLButtonElement>('button[type="submit"]');
  if (!input || !submitBtn) return;
  const isEmpty = !input.value.trim();
  submitBtn.disabled = isEmpty;
  if (isEmpty) {
    submitBtn.setAttribute('disabled', 'true');
  } else {
    submitBtn.removeAttribute('disabled');
  }
}

function handlePanelInput(ev: Event): void {
  const target = ev.target;
  if (!target || typeof target !== 'object') return;
  const candidate = target as Partial<HTMLInputElement>;
  if (!candidate.classList?.contains('rs-panel-text-input')) return;
  const form = candidate.closest?.('form.rs-panel-input-form');
  if (isPanelInputForm(form)) syncPanelInputSubmitState(form);
}

async function handlePanelSubmit(ev: Event): Promise<void> {
  const form = isPanelInputForm(ev.target) ? ev.target : null;
  if (!form) return;
  ev.preventDefault();
  const panelId = form.dataset.panelId;
  const actionId = form.dataset.panelActionId;
  const input = form.querySelector<HTMLInputElement>('input.rs-panel-text-input');
  if (!panelId || !actionId || !input || !confirmIfRequired(form)) return;
  const value = input.value.trim();
  if (!value) {
    syncPanelInputSubmitState(form);
    input.focus();
    return;
  }
  const submitBtn = form.querySelector<HTMLButtonElement>('button[type="submit"]');
  if (submitBtn?.dataset.panelBusy === 'true') return;
  if (submitBtn) {
    submitBtn.dataset.panelBusy = 'true';
    submitBtn.disabled = true;
    submitBtn.setAttribute('disabled', 'true');
  }
  try {
    await postPanelAction(panelId, { kind: 'invoke_action', action_id: actionId, value });
    input.value = '';
    showTransientNotice('Submitted panel input to agent.');
  } catch {
    showTransientNotice('Failed submitting panel input.');
  } finally {
    if (submitBtn) delete submitBtn.dataset.panelBusy;
    syncPanelInputSubmitState(form);
  }
}

/** Binds delegated click/change/submit/HTMX listeners for `#rs-inspector-panel-panels`. */
export function bindDynamicPanelsEvents(): void {
  if (panelsBound || typeof document === 'undefined') return;
  const container = $('rs-inspector-panel-panels');
  if (!container) return;
  panelsBound = true;
  bindPanelsStripEvents((panelId) => {
    setPendingPanelFocus(panelId);
    appHooks.openWorkspaceInspector(true);
    appHooks.switchInspectorTab('panels');
    if (!focusDynamicPanelCard(panelId)) requestDynamicPanelsPartial(true);
  });
  container.addEventListener('click', (ev) => void handlePanelClick(ev));
  container.addEventListener('change', (ev) => void handlePanelChange(ev));
  container.addEventListener('input', (ev) => handlePanelInput(ev));
  container.addEventListener('submit', (ev) => void handlePanelSubmit(ev));
  container.addEventListener('htmx:beforeRequest', (ev) => {
    const d = (ev as PanelsHtmxEvent).detail;
    if (d?.target && d.target !== container) return;
    panelsInFlight = true;
    panelsInFlightSeq = ps.getPanelStoreState().inspectorSeq.panels;
  });
  const finishRequest = (ev: Event, clearSig: boolean): void => {
    const d = (ev as PanelsHtmxEvent).detail;
    if (d?.target && d.target !== container) return;
    if (isStalePanelsSwapXhr(d?.xhr)) return;
    panelsInFlight = false;
    panelsInFlightSeq = null;
    if (clearSig) state.inspectorPanelSigs.panels = '';
  };
  for (const evt of ['htmx:sendError', 'htmx:responseError', 'htmx:timeout', 'htmx:sendAbort']) {
    container.addEventListener(evt, (ev) => finishRequest(ev, true));
  }
  container.addEventListener('htmx:afterRequest', (ev) => finishRequest(ev, false));
  container.addEventListener('htmx:afterSwap', (ev) => {
    const d = (ev as PanelsHtmxEvent).detail;
    if (d?.target && d.target !== container) return;
    if (isStalePanelsSwapXhr(d?.xhr)) return;
    panelsInFlight = false;
    panelsInFlightSeq = null;
    const deck = container.querySelector<HTMLElement>('.rs-panels-deck');
    const activeSid = (state.sessionId || '').trim();
    const deckSid = (deck?.dataset.panelsSessionId || '').trim();
    if (deck && deckSid !== activeSid) {
      stopLivePoll();
      return;
    }
    state.inspectorPanelSigs.panels = expectedPanelsSig();
    const count = Number.parseInt(deck?.dataset.panelsCount || '0', 10);
    setPanelsBadgeCount(Number.isFinite(count) ? count : 0);
    renderPanelsStrip(extractPanelStripItemsFromDeck(deck));
    consumePendingPanelFocus();
    syncDynamicPanelsLivePolling();
  });
  if (!boundVisibilityDocs.has(document)) {
    boundVisibilityDocs.add(document);
    document.addEventListener('visibilitychange', () => syncDynamicPanelsLivePolling());
  }
}

export function resetDynamicPanelsForTest(): void {
  panelsBound = false;
  resetPanelsStripForTest();
  stopLivePoll();
  lastKnownPanelCount = 0;
  panelsInFlight = false;
  panelsInFlightSeq = null;
  ps.panelEffects.cancel(ps.PANEL_EFFECT_SLOTS.DYNAMIC_PANELS_BADGE);
}
