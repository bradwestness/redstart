/** Visibility-gated conditional ETag polling for the Workspace Changes panel (Web UI). */
import { authHeaders } from '@rs/api';
import type { ChangesInputFocusSnapshot } from '@rs/changes_panel';
import { $, getBasePrefix, getShellEl } from '@rs/dom';
import { isGitActionInFlight } from '@rs/git_actions';
import { isGitActionDialogOpen } from '@rs/git_actions_dialogs';
import { appHooks, state } from '@rs/state';

export const CHANGES_POLL_ACTIVE_MS = 3_000;
export const CHANGES_POLL_IDLE_MS = 6_000;

let pollTimer: ReturnType<typeof setInterval> | null = null;
let pollIntervalMs = 0;
let pollInFlight = false;
let pollSeq = 0;
let activeController: AbortController | null = null;
let lastEtagCwd = '';
let lastEtag: string | null = null;
let syncChangesDomHandler:
  | ((panel: HTMLElement, restoreFocus: ChangesInputFocusSnapshot | null) => void)
  | null = null;
let beforeApplyPolledChangesHandler: ((panel: HTMLElement) => void) | null = null;
const boundVisibilityDocs = new WeakSet<Document>();

export function setChangesPollSyncHandler(
  handler: (panel: HTMLElement, restoreFocus: ChangesInputFocusSnapshot | null) => void,
): void {
  syncChangesDomHandler = handler;
}

export function setChangesPollBeforeApplyHandler(
  handler: ((panel: HTMLElement) => void) | null,
): void {
  beforeApplyPolledChangesHandler = handler;
}

/** Aborts any in-flight conditional poll and invalidates its response without clearing the cached ETag. */
export function cancelPendingChangesPoll(): void {
  pollSeq += 1;
  activeController?.abort();
  activeController = null;
  pollInFlight = false;
}

export function trackChangesEtag(cwd: string, etag: string | null | undefined): void {
  if (cwd !== lastEtagCwd) {
    lastEtagCwd = cwd;
    lastEtag = null;
  }
  const clean = typeof etag === 'string' ? etag.trim() : '';
  if (clean) lastEtag = clean;
}

export function resetChangesEtagForCwd(cwd: string): void {
  if (cwd !== lastEtagCwd) {
    lastEtagCwd = cwd;
    lastEtag = null;
  }
  cancelPendingChangesPoll();
}

export function isChangesPanelVisible(): boolean {
  if (
    typeof document === 'undefined' ||
    document.hidden ||
    state.inspectorTab !== 'changes' ||
    !state.cwd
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

function desiredPollIntervalMs(): number {
  return state.isGenerating ? CHANGES_POLL_ACTIVE_MS : CHANGES_POLL_IDLE_MS;
}

function captureFilterFocus(panel: HTMLElement): ChangesInputFocusSnapshot | null {
  const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
  const inp = activeEl && panel.contains(activeEl) && activeEl.tagName === 'INPUT'
    ? (activeEl as HTMLInputElement)
    : null;
  return inp && inp.dataset.changesCwd === state.cwd
    ? {
      selectionStart: typeof inp.selectionStart === 'number' ? inp.selectionStart : null,
      selectionEnd: typeof inp.selectionEnd === 'number' ? inp.selectionEnd : null,
    }
    : null;
}

function applyPolledChangesHtml(panel: HTMLElement, html: string): void {
  const restoreFocus = captureFilterFocus(panel);
  const bodyEl = $('rs-inspector-body');
  const prevScrollTop = bodyEl ? bodyEl.scrollTop : 0;

  // Separate any HTMX out-of-band #rs-branch-pill element before swapping panel innerHTML.
  const scratch = document.createElement('div');
  scratch.innerHTML = html;
  const oobBranch = scratch.querySelector?.('#rs-branch-pill[hx-swap-oob]');
  if (oobBranch) {
    const existingPill = $('rs-branch-pill');
    if (existingPill) {
      oobBranch.removeAttribute('hx-swap-oob');
      existingPill.replaceWith(oobBranch);
    } else {
      oobBranch.remove();
    }
    panel.innerHTML = scratch.innerHTML;
  } else {
    panel.innerHTML = html;
  }

  syncChangesDomHandler?.(panel, restoreFocus);
  if (bodyEl) bodyEl.scrollTop = prevScrollTop;
}

function hasActiveHtmxXhr(panel: HTMLElement): boolean {
  const xhr = (panel as { 'htmx-internal-data'?: { xhr?: { readyState?: number } | null } })[
    'htmx-internal-data'
  ]?.xhr;
  return Boolean(xhr && xhr.readyState !== 4);
}

/** Runs a single conditional ETag check against `/partials/git-changes` if visible and idle. */
export async function pollChangesOnce(): Promise<boolean> {
  if (!isChangesPanelVisible()) return false;
  const reqCwd = state.cwd;
  if (!reqCwd || pollInFlight || isGitActionInFlight(reqCwd) || isGitActionDialogOpen()) {
    return false;
  }
  const panel = $('rs-inspector-panel-changes');
  if (!panel || hasActiveHtmxXhr(panel)) return false;

  if (lastEtagCwd !== reqCwd) {
    lastEtagCwd = reqCwd;
    lastEtag = null;
  }
  const reqSeq = ++pollSeq;
  pollInFlight = true;
  const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
  activeController = controller;

  const headers: Record<string, string> = { ...authHeaders() };
  if (lastEtag) headers['If-None-Match'] = lastEtag;

  try {
    const url = `${getBasePrefix()}/partials/git-changes?cwd=${encodeURIComponent(reqCwd)}`;
    const res = await fetch(url, { headers, signal: controller?.signal });
    if (reqSeq !== pollSeq || state.cwd !== reqCwd) return false;
    const etag = res.headers?.get?.('ETag') ?? res.headers?.get?.('etag') ?? null;
    if (res.status === 304) {
      if (etag) trackChangesEtag(reqCwd, etag);
      return false;
    }
    if (!res.ok) return false;
    const html = await res.text();
    if (
      reqSeq !== pollSeq ||
      state.cwd !== reqCwd ||
      !isChangesPanelVisible() ||
      isGitActionInFlight(reqCwd) ||
      isGitActionDialogOpen()
    ) {
      return false;
    }
    beforeApplyPolledChangesHandler?.(panel);
    trackChangesEtag(reqCwd, etag);
    applyPolledChangesHtml(panel, html);
    return true;
  } catch {
    return false;
  } finally {
    if (activeController === controller) activeController = null;
    if (reqSeq === pollSeq) pollInFlight = false;
  }
}

export function bindChangesVisibilityListener(): void {
  if (typeof document === 'undefined' || boundVisibilityDocs.has(document)) return;
  boundVisibilityDocs.add(document);
  document.addEventListener('visibilitychange', () => {
    syncChangesLivePolling();
    if (isChangesPanelVisible()) void pollChangesOnce();
  });
}

export function syncChangesLivePolling(): void {
  bindChangesVisibilityListener();
  if (isChangesPanelVisible()) {
    const desiredMs = desiredPollIntervalMs();
    if (pollTimer === null || pollIntervalMs !== desiredMs) {
      if (pollTimer !== null) clearInterval(pollTimer);
      pollIntervalMs = desiredMs;
      pollTimer = setInterval(() => {
        if (!isChangesPanelVisible()) {
          syncChangesLivePolling();
          return;
        }
        const nextMs = desiredPollIntervalMs();
        if (nextMs !== pollIntervalMs) syncChangesLivePolling();
        void pollChangesOnce();
      }, desiredMs);
    }
  } else {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
      pollIntervalMs = 0;
    }
    cancelPendingChangesPoll();
  }
}

export function resetChangesPollForTest(): void {
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  pollIntervalMs = 0;
  pollInFlight = false;
  pollSeq = 0;
  activeController?.abort();
  activeController = null;
  lastEtagCwd = '';
  lastEtag = null;
}

appHooks.syncChangesLivePolling = syncChangesLivePolling;
appHooks.cancelPendingChangesPoll = cancelPendingChangesPoll;
