/** Right-hand workspace inspector tabs, HTMX panel loader, and interactive file tree. */
import { apiGet } from '@rs/api';
import {
  type ChangesInputFocusSnapshot,
  enhanceChangesPanel,
  resetChangesPanelState,
} from '@rs/changes_panel';
import { renderChangesPill } from '@rs/changes_pill';
import {
  cancelPendingChangesPoll,
  resetChangesEtagForCwd,
  resetChangesPollForTest,
  setChangesPollBeforeApplyHandler,
  setChangesPollSyncHandler,
  syncChangesLivePolling,
  trackChangesEtag,
} from '@rs/changes_poll';
import { enhanceGitActionsPanel, invalidateGitActionsForCwdChange } from '@rs/git_actions';
import {
  requestDynamicPanelsPartial,
  resetDynamicPanelsForTest,
  syncDynamicPanelsForSession,
  syncDynamicPanelsLivePolling,
} from '@rs/dynamic_panels';
import { $, getBasePrefix } from '@rs/dom';
import {
  abortActiveHostXhr,
  bindHostPanelEvents,
  type HtmxPanelElement,
  requestHostPanel,
  selectHostWindow,
  syncHostLivePolling,
} from '@rs/host_stats';
import {
  extractFilesArray,
  extractNestedChildrenMap,
  extractWorkspaceFilesMeta,
  filesPanelSignature,
  renderFilesPanel,
  resetInspectorFilesForTest,
} from '@rs/inspector_files';
import { resetLspBadgesForTest, syncLspDiagnosticsBadges } from '@rs/lsp_badges';
import { renderSlashPopup } from '@rs/mentions';
import * as ps from '@rs/panel_store';
import { appHooks, state } from '@rs/state';
import { closeViewerDialog, previewAllChanges, previewCommit, previewDiff } from '@rs/viewer';

export { filesPanelSignature, renderFilesPanel };

export const RAIL_COLORS: readonly string[] =
  '#f05a28,#38bdf8,#4ade80,#c084fc,#fbbf24,#f472b6,#2dd4bf,#a3e635'.split(',');

export type InspectorTab = 'changes' | 'files' | 'history' | 'host' | 'panels';

const INSPECTOR_TABS: readonly InspectorTab[] = ['changes', 'files', 'history', 'host', 'panels'];

type HtmxApi = {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: Element | string; swap: string },
  ) => Promise<unknown> | void;
};

type PanelXhr = XMLHttpRequest & {
  _rsPanelSeq?: number;
  _rsPanelCwd?: string;
  _rsPanelSessionId?: string;
};

type InspectorHtmxEvent = Event & {
  detail?: { target?: HTMLElement | null; xhr?: PanelXhr | null; shouldSwap?: boolean };
};

const globalWithHtmx = globalThis as typeof globalThis & { htmx?: HtmxApi };
let inspectorDelegated = false;
let lastInspectorCwd: string | null = null;
let pendingChangesInputFocus: ChangesInputFocusSnapshot | null = null;

function isTypingInFilesPanel(filesPanel: HTMLElement | null | undefined): boolean {
  const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
  return state.inspectorTab === 'files' &&
    Boolean(filesPanel?.contains(activeEl) && activeEl?.tagName === 'INPUT');
}

const isInspectorTab = (tab: string): tab is InspectorTab =>
  tab === 'changes' || tab === 'files' || tab === 'history' || tab === 'host' || tab === 'panels';

const panelTabForTarget = (
  t: HTMLElement | null | undefined,
): 'changes' | 'history' | 'panels' | null =>
  t?.id === 'rs-inspector-panel-changes'
    ? 'changes'
    : t?.id === 'rs-inspector-panel-history'
    ? 'history'
    : t?.id === 'rs-inspector-panel-panels'
    ? 'panels'
    : null;

const isStalePanelXhr = (
  tab: 'changes' | 'history' | 'panels',
  xhr: PanelXhr | null | undefined,
): boolean =>
  Boolean(
    xhr &&
      (xhr._rsPanelSeq !== ps.getPanelStoreState().inspectorSeq[tab] ||
        (xhr._rsPanelCwd !== undefined && xhr._rsPanelCwd !== state.cwd) ||
        (tab === 'panels' &&
          xhr._rsPanelSessionId !== undefined &&
          xhr._rsPanelSessionId !== (state.sessionId || '').trim())),
  );

const panelSig = (tab: string): string =>
  `${tab}:${state.cwd}:${
    tab === 'history'
      ? `${state.historyPath || ''}:${state.historyIncludeCheckpoints ? '1' : '0'}`
      : ''
  }`;

export const abortActiveInspectorPanelXhr = abortActiveHostXhr;

export function ensureInspectorPanels(): Partial<Record<InspectorTab, HtmxPanelElement>> {
  const body = $('rs-inspector-body');
  if (!body) return {};
  const panels: Partial<Record<InspectorTab, HtmxPanelElement>> = {};
  for (const tab of INSPECTOR_TABS) {
    const queried = body.querySelector<HtmxPanelElement>(
      `:scope > .rs-inspector-panel[data-panel="${tab}"]`,
    );
    let p: HtmxPanelElement | null = $<HtmxPanelElement>(`rs-inspector-panel-${tab}`) ||
      (queried?.dataset?.panel === tab ? queried : null);
    if (!p) {
      if (tab === 'changes' && !body.querySelector(':scope > .rs-inspector-panel')) {
        body.innerHTML = '';
      }
      p = document.createElement('div');
      p.id = `rs-inspector-panel-${tab}`;
      p.className = 'rs-inspector-panel';
      p.dataset.panel = tab;
      body.appendChild(p);
    }
    if (tab !== 'files') p.setAttribute('hx-sync', 'this:replace');
    p.hidden = tab !== state.inspectorTab;
    panels[tab] = p;
  }
  if (!inspectorDelegated) {
    inspectorDelegated = true;
    body.addEventListener('click', (ev: Event) => {
      const target = ev.target instanceof Element ? ev.target : null;
      if (!target) return;
      const winBtn = target.closest<HTMLElement>('button[data-host-window]');
      if (winBtn) return selectHostWindow(winBtn.dataset.hostWindow);
      if (target.closest('[data-clear-history-path]')) return;
      if (target.closest('[data-toggle-history-checkpoints]')) return;
      const allBtn = target.closest<HTMLElement>('button[data-preview-all-diff]');
      if (allBtn?.dataset.previewAllDiff) {
        return void previewAllChanges(
          allBtn.dataset.previewAllDiff === 'branch' ? 'branch' : 'working',
        );
      }
      if (target.closest('[data-git-file-action], [data-git-bulk], [data-git-action]')) return;
      const diffRow = target.closest<HTMLElement>('.rs-file-row[data-preview-diff]');
      if (diffRow?.dataset.previewDiff) return void previewDiff(diffRow.dataset.previewDiff);
      const commitRow = target.closest<HTMLElement>('.rs-graph-row[data-commit-hash]');
      if (commitRow?.dataset.commitHash) void previewCommit(commitRow.dataset.commitHash);
    });
    body.addEventListener('htmx:beforeRequest', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      const tab = panelTabForTarget(d?.target);
      if (tab === 'changes') cancelPendingChangesPoll();
      if (tab && d?.xhr) {
        d.xhr._rsPanelSeq = ps.getPanelStoreState().inspectorSeq[tab];
        d.xhr._rsPanelCwd = state.cwd;
        if (tab === 'panels') {
          d.xhr._rsPanelSessionId = (state.sessionId || '').trim();
        }
      }
    });
    body.addEventListener('htmx:beforeSwap', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      const tab = panelTabForTarget(d?.target);
      if (tab && d && isStalePanelXhr(tab, d.xhr)) {
        d.shouldSwap = false;
        ev.preventDefault();
        return;
      }
      if (tab === 'changes' && d?.target) {
        const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
        const inp = activeEl && d.target.contains(activeEl) && activeEl.tagName === 'INPUT'
          ? (activeEl as HTMLInputElement)
          : null;
        pendingChangesInputFocus = inp && inp.dataset.changesCwd === state.cwd
          ? {
            selectionStart: typeof inp.selectionStart === 'number' ? inp.selectionStart : null,
            selectionEnd: typeof inp.selectionEnd === 'number' ? inp.selectionEnd : null,
          }
          : null;
      }
    });
    body.addEventListener('htmx:afterSwap', (ev: Event) => {
      const d = (ev as InspectorHtmxEvent).detail;
      if (d?.target?.id === 'rs-inspector-panel-changes' && !isStalePanelXhr('changes', d.xhr)) {
        cancelPendingChangesPoll();
        trackChangesEtag(state.cwd, d.xhr?.getResponseHeader?.('ETag'));
        syncGitStatusFromChangesDom(d.target);
      } else if (
        d?.target?.id === 'rs-inspector-panel-history' && !isStalePanelXhr('history', d.xhr)
      ) {
        const clearBtn = d.target.querySelector<HTMLElement>('[data-clear-history-path]');
        const cpBtn = d.target.querySelector<HTMLElement>('[data-toggle-history-checkpoints]');
        if (!clearBtn) state.historyPath = null;
        if (cpBtn) {
          state.historyIncludeCheckpoints = cpBtn.dataset.toggleHistoryCheckpoints === '0';
        }
        state.inspectorPanelSigs.history = panelSig('history');
      }
    });
    bindHostPanelEvents(body);
  }
  return panels;
}

function maybeRenderFilesPanel(): void {
  const panel = ensureInspectorPanels().files;
  if (
    state.inspectorTab === 'files' &&
    filesPanelSignature() !== state.inspectorPanelSigs.files &&
    !isTypingInFilesPanel(panel)
  ) renderFilesPanel(panel);
}

export function syncGitStatusFromChangesDom(
  changesPanel: HTMLElement,
  explicitFocus?: ChangesInputFocusSnapshot | null,
): void {
  const restoreFocus = explicitFocus !== undefined ? explicitFocus : pendingChangesInputFocus;
  pendingChangesInputFocus = null;
  const items = enhanceChangesPanel(changesPanel, state.cwd, restoreFocus);
  enhanceGitActionsPanel(changesPanel, state.cwd, items);
  state.gitStatus = { is_repo: true, files: items };
  renderChangesPill();
  maybeRenderFilesPanel();
  if (items.length > 0) void syncLspDiagnosticsBadges(changesPanel, state.cwd);
}
function invalidatePendingChangesHtmx(panel?: HTMLElement | null): void {
  ps.dispatchPanelAction({ type: 'inspector_panel_bumped', tab: 'changes' });
  abortActiveInspectorPanelXhr(
    (panel ?? $<HtmxPanelElement>('rs-inspector-panel-changes')) as HtmxPanelElement | null,
  );
}
setChangesPollSyncHandler(syncGitStatusFromChangesDom);
setChangesPollBeforeApplyHandler(invalidatePendingChangesHtmx);

export function loadHtmxPanel(tab: InspectorTab | string, force = false): void {
  if (!isInspectorTab(tab)) return;
  const panel = ensureInspectorPanels()[tab];
  const htmx = globalWithHtmx.htmx;
  if (!panel || !htmx) return;
  if (tab === 'host') return requestHostPanel(panel, force);
  if (tab === 'panels') return requestDynamicPanelsPartial(force);
  if (tab !== 'changes' && tab !== 'history') return;
  const cwdParam = encodeURIComponent(state.cwd);
  const pathQ = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
  const cpQ = state.historyIncludeCheckpoints ? '&include_checkpoints=1' : '';
  const url = tab === 'changes'
    ? `${getBasePrefix()}/partials/git-changes?cwd=${cwdParam}`
    : `${getBasePrefix()}/partials/git-history?cwd=${cwdParam}${pathQ}${cpQ}`;
  panel.setAttribute('hx-sync', 'this:replace');
  if (tab === 'changes') cancelPendingChangesPoll();
  ps.dispatchPanelAction({ type: 'inspector_panel_bumped', tab });
  abortActiveInspectorPanelXhr(panel);
  state.inspectorPanelSigs[tab] = panelSig(tab);
  const req = htmx.ajax('GET', url, { source: panel, target: panel, swap: 'innerHTML' });
  if (req && typeof req.catch === 'function') req.catch(() => {});
}

export function loadHistory(pathFilter?: string | null): void {
  state.historyPath = pathFilter || null;
  loadHtmxPanel('history');
}

export function openFileHistory(path: string): void {
  appHooks.openWorkspaceInspector(true);
  state.historyPath = path || null;
  const hist = ensureInspectorPanels().history;
  if (hist) hist.innerHTML = '<div class="rs-muted">Loading git history…</div>';
  state.inspectorPanelSigs.history = '';
  switchInspectorTab('history');
}

export function switchInspectorTab(nextTab: InspectorTab | string): void {
  const bodyEl = $('rs-inspector-body');
  if (bodyEl) state.inspectorScroll[state.inspectorTab] = bodyEl.scrollTop;
  state.inspectorTab = nextTab;
  $('rs-inspector-tabs')?.querySelectorAll<HTMLElement>('.rs-chip').forEach((c) => {
    c.classList.toggle('active', c.dataset.tab === nextTab);
  });
  const panels = ensureInspectorPanels();
  for (const [tab, panel] of Object.entries(panels)) {
    if (panel) panel.hidden = tab !== nextTab;
  }
  if (nextTab !== 'panels') {
    ps.dispatchPanelAction({ type: 'inspector_panel_bumped', tab: 'panels' });
    abortActiveInspectorPanelXhr(panels.panels);
  }
  if (nextTab === 'files') {
    if (state.inspectorPanelSigs.files !== filesPanelSignature()) renderFilesPanel(panels.files);
  } else if (nextTab === 'host') {
    loadHtmxPanel('host', true);
  } else if (nextTab === 'panels') {
    requestDynamicPanelsPartial(true);
  } else if (state.inspectorPanelSigs[nextTab] !== panelSig(nextTab)) {
    loadHtmxPanel(nextTab);
  }
  syncHostLivePolling(nextTab === 'host');
  syncDynamicPanelsLivePolling();
  if (bodyEl) bodyEl.scrollTop = state.inspectorScroll[nextTab] || 0;
}

export function formatDisplayCwd(path: string | null | undefined): string {
  const raw = (path || '').trim();
  if (!raw) return '';
  return raw
    .replace(/^\/(?:var\/)?home\/[^/]+(?=\/|$)/, '~')
    .replace(/^\/Users\/[^/]+(?=\/|$)/, '~');
}

export function formatTopbarRepoName(path: string | null | undefined): string {
  const display = formatDisplayCwd(path);
  if (!display) return '';
  const trimmed = display.replace(/[\\/]+$/, '');
  if (!trimmed || trimmed === '~' || trimmed === '/') return display;
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? display;
}

export function updateTopbarCwd(): void {
  const btn = $('rs-topbar-cwd');
  const txt = $('rs-topbar-cwd-text');
  const sep = $('rs-topbar-cwd-sep');
  const wsCwd = $('rs-ws-cwd');
  const raw = (state.cwd || '').trim();
  if (wsCwd) Object.assign(wsCwd, { textContent: raw, title: raw });
  if (!btn || !txt) return;
  const display = formatTopbarRepoName(raw);
  btn.hidden = !display;
  if (sep) sep.hidden = !display;
  txt.textContent = display;
  btn.title = raw ? `Workspace: ${raw} (click to toggle Workspace panel)` : '';
}

export async function refreshInspector(): Promise<void> {
  if (lastInspectorCwd !== null && lastInspectorCwd !== state.cwd) {
    state.historyPath = null;
    state.gitStatus = null;
    state.inspectorPanelSigs.files = '';
    pendingChangesInputFocus = null;
    resetChangesPanelState();
    closeViewerDialog();
    invalidateGitActionsForCwdChange();
    resetChangesEtagForCwd(state.cwd);
    renderChangesPill();
  }
  lastInspectorCwd = state.cwd;
  updateTopbarCwd();
  ensureInspectorPanels();
  const reqCwd = state.cwd;
  // Always refresh git-changes via HTMX so #rs-branch-pill stays synced out-of-band.
  loadHtmxPanel('changes');
  if (state.inspectorTab === 'history' || state.inspectorTab === 'host') {
    loadHtmxPanel(state.inspectorTab, true);
  } else {
    state.inspectorPanelSigs.history = '';
    state.inspectorPanelSigs.host = '';
  }
  void syncDynamicPanelsForSession();
  await ps.panelEffects.runLatest(ps.PANEL_EFFECT_SLOTS.WS_FILES, async (ctx) => {
    try {
      const inclPart = state.wsFilesCwd === reqCwd && state.wsIncludeExcluded
        ? '&include_excluded=1'
        : '';
      const res = await apiGet<unknown>(
        `/workspace/files?cwd=${encodeURIComponent(reqCwd)}${inclPart}`,
        { signal: ctx.signal },
      ).catch(() => ({ files: [] }));
      if (!ctx.isCurrent() || state.cwd !== reqCwd) return;
      if (state.wsFilesCwd !== reqCwd) {
        state.wsFilesCwd = reqCwd;
        state.wsExpandedDirs = new Set();
        state.wsExpandedNestedFiles = new Set();
        state.wsCollapsedNestedFiles = new Set();
        state.wsIncludeExcluded = false;
      }
      state.wsFiles = extractFilesArray(res) ?? [];
      state.wsNestedChildren = extractNestedChildrenMap(res);
      const wsMeta = extractWorkspaceFilesMeta(res);
      state.wsCompactFolders = wsMeta.compactFolders;
      state.wsNestedExpandDefault = wsMeta.nestedExpandDefault;
      state.wsExcludedCount = wsMeta.excludedCount;
      renderSlashPopup();
      maybeRenderFilesPanel();
    } catch { /* ignore transient inspector refresh errors */ }
  });
}

export function resetInspectorForTest(): void {
  inspectorDelegated = false;
  ps.panelEffects.cancel(ps.PANEL_EFFECT_SLOTS.WS_FILES);
  ps.dispatchPanelAction({ type: 'inspector_reset' });
  lastInspectorCwd = null;
  pendingChangesInputFocus = null;
  resetChangesPanelState();
  resetChangesPollForTest();
  resetInspectorFilesForTest();
  resetDynamicPanelsForTest();
  resetLspBadgesForTest();
}

appHooks.loadHtmxPanel = loadHtmxPanel;
appHooks.openFileHistory = openFileHistory;
appHooks.switchInspectorTab = switchInspectorTab;
appHooks.updateTopbarCwd = updateTopbarCwd;
appHooks.refreshInspector = refreshInspector;
void syncChangesLivePolling;
