/** Unified cross-agent Needs Attention Inbox UI wiring (HTMX partial refresh, popover, jump). */
import { $, getBasePrefix, getDefaultCwd } from '@rs/dom';
import * as ps from '@rs/panel_store';
import { appHooks, showTransientNotice, state } from '@rs/state';
import { setCrossAgentAttentionCounts } from '@rs/tab_status';
import type { SessionRecord } from '@rs/types';

interface HtmxGlobal {
  ajax: (
    method: string,
    path: string,
    opts?: {
      target?: string;
      swap?: string;
      source?: Element;
      values?: Record<string, string>;
    },
  ) => Promise<void> | void;
}

interface HtmxRequestDetail {
  target?: HTMLElement | null;
  requestConfig?: { verb?: string; path?: string };
  pathInfo?: { requestPath?: string };
  successful?: boolean;
  failed?: boolean;
}

interface QueuedAttentionPost {
  url: string;
  values: Record<string, string>;
  disabledButtons: HTMLButtonElement[];
}

let refreshTimer: ReturnType<typeof setTimeout> | null = null;
let lastRefreshAt = 0;
let attentionBound = false;
const pendingPostQueue: QueuedAttentionPost[] = [];
const att = () => ps.getPanelStoreState().attention;

function isAttentionMutationDetail(detail: HtmxRequestDetail | undefined): boolean {
  if (!detail) return false;
  const verb = (detail.requestConfig?.verb || '').toLowerCase();
  if (verb !== 'post') return false;
  if (detail.target?.id === 'rs-attention-host') return true;
  const path = detail.requestConfig?.path || detail.pathInfo?.requestPath || '';
  return path.includes('/partials/attention/');
}

function isAttentionActionForm(el: EventTarget | null): el is HTMLFormElement {
  if (!el || typeof el !== 'object') return false;
  const form = el as Partial<HTMLFormElement>;
  if ((form.tagName || '').toUpperCase() !== 'FORM') return false;
  if (typeof form.getAttribute !== 'function') return false;
  if (form.getAttribute('data-attention-form') === '1') return true;
  const hxPost = form.getAttribute('hx-post') || '';
  return hxPost.includes('/partials/attention/');
}

function collectFormValues(
  form: HTMLFormElement,
  submitter?: HTMLElement | null,
): Record<string, string> {
  const values: Record<string, string> = {};
  let populated = false;
  if (typeof FormData !== 'undefined') {
    try {
      const fd = new FormData(form);
      fd.forEach((value, key) => {
        if (typeof value === 'string') values[key] = value;
      });
      populated = true;
    } catch {
      /* fallback for mock DOM elements in Deno unit tests */
    }
  }
  if (!populated && typeof form.querySelectorAll === 'function') {
    for (const tag of ['input', 'select', 'textarea']) {
      for (const field of Array.from(form.querySelectorAll<HTMLInputElement>(tag))) {
        const name = field.name || field.getAttribute('name') || '';
        if (!name || field.disabled) continue;
        const inputType = (field.type || field.getAttribute('type') || '').toLowerCase();
        if ((inputType === 'checkbox' || inputType === 'radio') && !field.checked) continue;
        values[name] = field.value || field.getAttribute('value') || '';
      }
    }
  }
  if (submitter) {
    const btn = submitter as HTMLButtonElement;
    const subName = btn.name || btn.getAttribute?.('name') || '';
    if (subName && !btn.disabled) {
      values[subName] = btn.value || btn.getAttribute?.('value') || '';
    }
  }
  return values;
}

function disableFormSubmitButtons(form: HTMLFormElement): HTMLButtonElement[] {
  if (typeof form.querySelectorAll !== 'function') return [];
  const disabled: HTMLButtonElement[] = [];
  for (const btn of Array.from(form.querySelectorAll<HTMLButtonElement>('button'))) {
    const t = (btn.type || btn.getAttribute?.('type') || 'submit').toLowerCase();
    if ((!t || t === 'submit') && !btn.disabled) {
      btn.disabled = true;
      disabled.push(btn);
    }
  }
  return disabled;
}

function reenableSubmitButtons(buttons: readonly HTMLButtonElement[]): void {
  for (const btn of buttons) {
    if (btn.isConnected !== false) btn.disabled = false;
  }
}

function getHtmx(): HtmxGlobal | null {
  const candidate = (globalThis as { htmx?: unknown }).htmx;
  if (candidate && typeof (candidate as HtmxGlobal).ajax === 'function') {
    return candidate as HtmxGlobal;
  }
  return null;
}

export function buildAttentionPartialUrl(activeSessionId: string | null): string {
  const base = `${getBasePrefix()}/partials/attention`;
  const sid = (activeSessionId || '').trim();
  return sid ? `${base}?active_session=${encodeURIComponent(sid)}` : base;
}

export function parseAttentionSummaryDataset(
  el: HTMLElement | null,
): { total: number; blocking: number; unread: number } {
  if (!el) return { total: 0, blocking: 0, unread: 0 };
  const num = (v: string | undefined): number => {
    const parsed = Number.parseInt(v || '0', 10);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
  };
  const permissions = num(el.dataset.permissions);
  const elicitations = num(el.dataset.elicitations);
  const interrupted = num(el.dataset.interrupted);
  const waitingHuman = num(el.dataset.waitingHuman);
  const parked = num(el.dataset.parked);
  const unread = num(el.dataset.unread);
  const total = num(el.dataset.total) ||
    (permissions + elicitations + interrupted + parked + unread);
  return { total, blocking: permissions + elicitations + interrupted + waitingHuman, unread };
}

export function syncAttentionSummaryFromDom(): void {
  const summaryEl = $('rs-attention-summary');
  const summary = parseAttentionSummaryDataset(summaryEl);
  setCrossAgentAttentionCounts({ blocking: summary.blocking, unread: summary.unread });
  const btn = $('rs-inbox-btn');
  if (btn) {
    btn.classList.toggle('has-blocking', summary.blocking > 0);
    btn.classList.toggle('has-unread', summary.blocking === 0 && summary.unread > 0);
    btn.title = summary.total > 0 ? `Needs attention (${summary.total})` : 'Needs attention inbox';
  }
  const feedback = (summaryEl?.dataset.feedback || '').trim();
  if (feedback && summaryEl) {
    ps.dispatchPanelAction({ type: 'attention_feedback_set', hasFeedback: true });
    summaryEl.dataset.feedbackConsumed = '1';
    delete summaryEl.dataset.feedback;
    if (!att().popoverOpen) {
      showTransientNotice(feedback, 4500);
    }
  } else if (summaryEl?.dataset.feedbackConsumed !== '1') {
    ps.dispatchPanelAction({ type: 'attention_feedback_set', hasFeedback: false });
  }
}

function hasInFlightAttentionMutation(): boolean {
  const cur = att();
  return (
    cur.inFlightMarkReadCount > 0 ||
    cur.inFlightHtmxMutationCount > 0 ||
    cur.activePostCount > 0 ||
    pendingPostQueue.length > 0
  );
}

function maybeFlushDeferredAttentionRefresh(): void {
  const cur = att();
  if (hasInFlightAttentionMutation() || cur.inFlightGetCount > 0 || !cur.deferredRefreshPending) {
    return;
  }
  const keepFeedback = cur.lastSwapHadFeedback && cur.popoverOpen;
  ps.dispatchPanelAction({ type: 'attention_deferred_refresh_set', pending: false });
  ps.dispatchPanelAction({ type: 'attention_feedback_set', hasFeedback: false });
  if (!keepFeedback) refreshAttentionInbox(true);
}

function drainAttentionPostQueue(): void {
  const cur = att();
  if (cur.activePostCount > 0 || cur.inFlightGetCount > 0 || pendingPostQueue.length === 0) {
    return;
  }
  const host = $('rs-attention-host');
  const htmx = getHtmx();
  if (!host || !htmx) {
    for (const item of pendingPostQueue) reenableSubmitButtons(item.disabledButtons);
    pendingPostQueue.length = 0;
    return;
  }
  const next = pendingPostQueue.shift();
  if (!next) return;
  ps.dispatchPanelAction({ type: 'attention_post_started' });
  const finishPost = (): void => {
    const failed = att().activePostFailed;
    ps.dispatchPanelAction({ type: 'attention_post_finished' });
    if (failed) {
      reenableSubmitButtons(next.disabledButtons);
      showTransientNotice('Could not complete attention action. Please retry.', 4500);
      ps.dispatchPanelAction({ type: 'attention_deferred_refresh_set', pending: true });
    }
    if (pendingPostQueue.length > 0) {
      drainAttentionPostQueue();
      return;
    }
    maybeFlushDeferredAttentionRefresh();
  };
  try {
    void Promise.resolve(
      htmx.ajax('POST', next.url, {
        target: '#rs-attention-host',
        swap: 'innerHTML',
        source: host,
        values: next.values,
      }),
    )
      .catch(() => {
        ps.dispatchPanelAction({ type: 'attention_post_failed' });
      })
      .finally(finishPost);
  } catch {
    ps.dispatchPanelAction({ type: 'attention_post_failed' });
    finishPost();
  }
}

export function refreshAttentionInbox(force = false): void {
  if (hasInFlightAttentionMutation() || att().inFlightGetCount > 0) {
    ps.dispatchPanelAction({ type: 'attention_deferred_refresh_set', pending: true });
    return;
  }
  const host = $('rs-attention-host');
  const htmx = getHtmx();
  if (!host || !htmx) return;
  const run = (): void => {
    refreshTimer = null;
    if (hasInFlightAttentionMutation() || att().inFlightGetCount > 0) {
      ps.dispatchPanelAction({ type: 'attention_deferred_refresh_set', pending: true });
      return;
    }
    lastRefreshAt = Date.now();
    const url = buildAttentionPartialUrl(state.sessionId);
    ps.dispatchPanelAction({ type: 'attention_get_started' });
    const finishGet = (): void => {
      ps.dispatchPanelAction({ type: 'attention_get_finished' });
      if (pendingPostQueue.length > 0) {
        drainAttentionPostQueue();
        return;
      }
      maybeFlushDeferredAttentionRefresh();
    };
    try {
      void Promise.resolve(
        htmx.ajax('GET', url, { target: '#rs-attention-host', swap: 'innerHTML', source: host }),
      )
        .catch(() => {})
        .finally(finishGet);
    } catch {
      finishGet();
    }
  };
  if (force || Date.now() - lastRefreshAt >= 200) {
    if (refreshTimer !== null) {
      clearTimeout(refreshTimer);
      refreshTimer = null;
    }
    run();
    return;
  }
  if (refreshTimer === null) {
    refreshTimer = setTimeout(run, 160);
  }
}

export function setAttentionPopoverOpen(open: boolean): void {
  const pop = $('rs-attention-popover');
  const btn = $('rs-inbox-btn');
  ps.dispatchPanelAction({ type: 'attention_popover_set', open });
  if (pop) pop.hidden = !open;
  if (btn) btn.setAttribute('aria-expanded', String(open));
  if (open) {
    const usagePop = $('rs-usage-popover');
    if (usagePop && !usagePop.hidden) {
      usagePop.hidden = true;
      state.usagePopoverOpen = false;
      $('rs-usage-pill')?.setAttribute('aria-expanded', 'false');
    }
    refreshAttentionInbox(true);
    document.body?.dispatchEvent(new CustomEvent('rs:attention-open'));
  } else {
    document.body?.dispatchEvent(new CustomEvent('rs:attention-close'));
  }
}

export function isAttentionPopoverOpen(): boolean {
  return att().popoverOpen;
}

export function markSessionReadAndRefresh(sessionId: string | null): void {
  const sid = (sessionId || '').trim();
  if (!sid) {
    refreshAttentionInbox();
    return;
  }
  ps.dispatchPanelAction({ type: 'attention_mark_read_started' });
  void appHooks.apiPost(`/api/attention/${encodeURIComponent(sid)}/read`, {})
    .catch(() => {})
    .finally(() => {
      ps.dispatchPanelAction({ type: 'attention_mark_read_finished' });
      if (!hasInFlightAttentionMutation()) {
        ps.dispatchPanelAction({ type: 'attention_deferred_refresh_set', pending: false });
        refreshAttentionInbox(true);
      }
    });
}

export function handleAttentionTurnFinished(sessionId: string | null): void {
  const sid = (sessionId || '').trim();
  const visible = typeof document === 'undefined' || document.visibilityState === 'visible';
  if (sid && visible && state.sessionId === sid) {
    markSessionReadAndRefresh(sid);
    return;
  }
  refreshAttentionInbox();
}

export function handleAttentionJumpElement(trigger: HTMLElement): void {
  const sessionId = (trigger.dataset.sessionId || '').trim();
  if (!sessionId) return;
  const agentId = (trigger.dataset.agentId || '').trim() || null;
  const cwd = (trigger.dataset.cwd || '').trim() || getDefaultCwd();
  const title = (trigger.dataset.title || '').trim() || undefined;
  const target: SessionRecord = {
    sessionId,
    cwd,
    ...(title ? { title } : {}),
  };
  const sameAgent = !agentId || agentId === state.activeAgentId;
  setAttentionPopoverOpen(false);
  const p = appHooks.jumpToAgentSession(agentId, target);
  if (sameAgent) void p.finally(() => refreshAttentionInbox(true));
}

export function bindAttentionEvents(): void {
  if (attentionBound || typeof document === 'undefined') return;
  attentionBound = true;

  const inboxBtn = $('rs-inbox-btn');
  if (inboxBtn) {
    inboxBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      setAttentionPopoverOpen(!att().popoverOpen);
    });
  }
  $('rs-attention-close-btn')?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    setAttentionPopoverOpen(false);
  });

  document.addEventListener('click', (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    const toggleEl = target.closest<HTMLElement>('[data-attention-toggle]');
    if (toggleEl) {
      ev.stopPropagation();
      setAttentionPopoverOpen(!att().popoverOpen);
      return;
    }

    const jumpEl = target.closest<HTMLElement>('[data-attention-jump]');
    if (jumpEl) {
      ev.stopPropagation();
      handleAttentionJumpElement(jumpEl);
      return;
    }

    if (att().popoverOpen) {
      const pop = $('rs-attention-popover');
      const btn = $('rs-inbox-btn');
      if (pop && !pop.contains(target) && (!btn || !btn.contains(target))) {
        setAttentionPopoverOpen(false);
      }
    }
  });

  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && att().popoverOpen) setAttentionPopoverOpen(false);
  });

  document.addEventListener(
    'submit',
    (ev: Event) => {
      if (!isAttentionActionForm(ev.target)) return;
      const host = $('rs-attention-host');
      const htmx = getHtmx();
      if (!host || !htmx) return;
      const url = (ev.target.getAttribute('hx-post') || ev.target.getAttribute('action') || '')
        .trim();
      if (!url) return;
      ev.preventDefault();
      ev.stopPropagation();
      if (typeof ev.stopImmediatePropagation === 'function') ev.stopImmediatePropagation();
      const submitter = (ev as SubmitEvent).submitter ?? null;
      const values = collectFormValues(ev.target, submitter);
      const disabledButtons = disableFormSubmitButtons(ev.target);
      if (refreshTimer !== null) {
        clearTimeout(refreshTimer);
        refreshTimer = null;
      }
      pendingPostQueue.push({ url, values, disabledButtons });
      drainAttentionPostQueue();
    },
    true,
  );

  document.body?.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<HtmxRequestDetail>).detail;
    if (!isAttentionMutationDetail(detail)) return;
    ps.dispatchPanelAction({ type: 'attention_htmx_mutation_started' });
    if (refreshTimer !== null) {
      clearTimeout(refreshTimer);
      refreshTimer = null;
    }
  });

  document.body?.addEventListener('htmx:afterRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<HtmxRequestDetail>).detail;
    if (!isAttentionMutationDetail(detail)) return;
    ps.dispatchPanelAction({
      type: 'attention_htmx_mutation_finished',
      failed: detail?.failed === true || detail?.successful === false,
    });
    maybeFlushDeferredAttentionRefresh();
  });

  for (const errEv of ['htmx:responseError', 'htmx:sendError', 'htmx:timeout']) {
    document.body?.addEventListener(errEv, (ev: Event) => {
      const detail = (ev as CustomEvent<HtmxRequestDetail>).detail;
      if (isAttentionMutationDetail(detail)) {
        ps.dispatchPanelAction({ type: 'attention_post_failed' });
      }
    });
  }

  document.body?.addEventListener('htmx:afterSwap', (ev: Event) => {
    const swappedEl = ev.target as HTMLElement | null;
    const detailTarget = (ev as CustomEvent<{ target?: HTMLElement }>).detail?.target;
    if (swappedEl && swappedEl.id !== 'rs-attention-host') return;
    if (detailTarget && detailTarget.id !== 'rs-attention-host') return;
    if (!swappedEl && !detailTarget) return;
    syncAttentionSummaryFromDom();
  });
}

export function resetAttentionForTest(): void {
  if (refreshTimer !== null) clearTimeout(refreshTimer);
  refreshTimer = null;
  lastRefreshAt = 0;
  attentionBound = false;
  pendingPostQueue.length = 0;
  ps.dispatchPanelAction({ type: 'attention_reset' });
}

appHooks.refreshAttentionInbox = refreshAttentionInbox;
appHooks.handleAttentionTurnFinished = handleAttentionTurnFinished;
