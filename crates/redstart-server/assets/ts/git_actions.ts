/** Quick Remote-Agnostic Git Actions inside the Workspace Changes panel (Web UI). */
import { apiGet, apiPost } from '@rs/api';
import { type ChangeFileItem, resolveScopedBulkPaths } from '@rs/changes_panel';
import { $, escapeHtml, getErrorMessage, lucideSvg } from '@rs/dom';
import {
  closeGitActionDialog,
  type GitRepoMeta,
  isGitActionDialogOpen,
  openBranchesAndStashesDialog,
  openCommitDialog,
  openDiscardConfirmDialog,
  openPushConfirmDialog,
  resetGitActionDialogForTest,
} from '@rs/git_actions_dialogs';
import { appHooks, showTransientNotice, state } from '@rs/state';

export interface RemoteActionUrl {
  url: string;
  label: string;
}

export interface GitActionResult {
  ok: boolean;
  action: string;
  summary: string;
  output: string;
  remote_urls?: RemoteActionUrl[];
}

interface ActionBannerState {
  cwd: string;
  summary: string;
  isError: boolean;
  remoteUrls: RemoteActionUrl[];
}

const MAX_CACHED_BANNERS = 32;
const REPO_BUSY_MSG = 'Another Git action is already running for this repository.';
const bannersByCwd = new Map<string, ActionBannerState>();
const inFlightCwds = new Set<string>();
let metaFetchSeq = 0;
let metaFetchInFlight = false;
const boundPanels = new WeakSet<HTMLElement>();

function isCurrentWorkspace(cwd: string): boolean {
  return !state.cwd || state.cwd === cwd;
}

/** Returns true when a git mutation or repo metadata probe is active for `cwd`. */
export function isGitActionInFlight(cwd: string): boolean {
  return inFlightCwds.has(cwd) || metaFetchInFlight;
}

/** Cancels pending metadata dialog opens and closes open modals when switching workspaces. */
export function invalidateGitActionsForCwdChange(): void {
  metaFetchSeq += 1;
  metaFetchInFlight = false;
  closeGitActionDialog(true);
}

/** Validates that a forge-emitted PR/MR URL uses HTTPS or loopback HTTP only. */
export function isSafeRemoteActionUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (!trimmed) return false;
  try {
    const u = new URL(trimmed);
    if (u.protocol === 'https:') return !u.username && !u.password;
    if (u.protocol === 'http:') {
      if (u.username || u.password) return false;
      const host = u.hostname.toLowerCase();
      return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]';
    }
    return false;
  } catch {
    return false;
  }
}

export function resetGitActionsStateForTest(): void {
  bannersByCwd.clear();
  inFlightCwds.clear();
  metaFetchSeq = 0;
  metaFetchInFlight = false;
  resetGitActionDialogForTest();
}

function setBanner(
  cwd: string,
  summary: string,
  isError: boolean,
  remoteUrls: RemoteActionUrl[] = [],
): void {
  bannersByCwd.delete(cwd);
  bannersByCwd.set(cwd, {
    cwd,
    summary,
    isError,
    remoteUrls: remoteUrls.filter((u) => isSafeRemoteActionUrl(u.url)),
  });
  if (bannersByCwd.size > MAX_CACHED_BANNERS) {
    const oldest = bannersByCwd.keys().next().value;
    if (oldest !== undefined) bannersByCwd.delete(oldest);
  }
}

function renderBannerHtml(cwd: string): string {
  const banner = bannersByCwd.get(cwd);
  if (!banner) return '';
  const links = banner.remoteUrls.map((u) =>
    `<a class="rs-mini-btn rs-btn-accent rs-ga-pr-link" href="${escapeHtml(u.url)}"` +
    ` target="_blank" rel="noopener noreferrer">${escapeHtml(u.label)} ${
      lucideSvg('externalLink', 12)
    }</a>`
  ).join('');
  return (
    `<div class="rs-git-action-banner${banner.isError ? ' is-error' : ''}" role="status">` +
    `<div class="rs-git-action-banner-top">` +
    `<span style="flex:1;min-width:0;">${escapeHtml(banner.summary)}</span>` +
    `<button type="button" class="rs-mini-icon-btn" data-git-action="dismiss-banner" aria-label="Dismiss">${
      lucideSvg('x', 12)
    }</button>` +
    `</div>` +
    (links ? `<div class="rs-git-action-links">${links}</div>` : '') +
    `</div>`
  );
}

function summarizeCounts(items: readonly ChangeFileItem[]): {
  stagedCount: number;
  unstagedCount: number;
  untrackedCount: number;
} {
  let stagedCount = 0;
  let unstagedCount = 0;
  let untrackedCount = 0;
  for (const f of items) {
    if (f.status === '??') {
      untrackedCount += 1;
      continue;
    }
    const hasIdx = Boolean(f.indexStatus) || f.staged;
    const hasWt = Boolean(f.worktreeStatus) || !hasIdx;
    if (hasIdx) stagedCount += 1;
    if (hasWt) unstagedCount += 1;
  }
  return { stagedCount, unstagedCount, untrackedCount };
}

function syncBannerInDom(cwd: string): void {
  if (!isCurrentWorkspace(cwd)) return;
  const panel = $('rs-inspector-panel-changes');
  const mount = panel?.querySelector<HTMLElement & { _rsBarHtml?: string }>(
    '.rs-git-actions-mount',
  );
  if (!mount || mount.dataset.gitActionsCwd !== cwd) return;
  if (typeof mount._rsBarHtml === 'string') {
    mount.innerHTML = mount._rsBarHtml + renderBannerHtml(cwd);
  }
}

async function runPostAction(
  cwd: string,
  endpoint: string,
  body: Record<string, unknown>,
  onRefresh: () => void,
  showErrorInBanner = true,
): Promise<GitActionResult | null> {
  if (!isCurrentWorkspace(cwd)) {
    throw new Error('Workspace changed; Git action cancelled.');
  }
  if (inFlightCwds.has(cwd)) {
    if (!isGitActionDialogOpen()) showTransientNotice(REPO_BUSY_MSG, 3500);
    throw new Error(REPO_BUSY_MSG);
  }
  inFlightCwds.add(cwd);
  appHooks.markNudgeUsed('git_actions');
  appHooks.cancelPendingChangesPoll();
  try {
    const res = await apiPost<GitActionResult>(endpoint, { cwd, ...body });
    const urls = Array.isArray(res?.remote_urls) ? res.remote_urls : [];
    setBanner(cwd, res?.summary || 'Git action completed.', false, urls);
    appHooks.cancelPendingChangesPoll();
    if (isCurrentWorkspace(cwd)) {
      syncBannerInDom(cwd);
      onRefresh();
    }
    return res;
  } catch (err) {
    const msg = getErrorMessage(err, 'Git action failed.');
    if (showErrorInBanner) {
      setBanner(cwd, msg, true, []);
      if (isCurrentWorkspace(cwd)) {
        syncBannerInDom(cwd);
        showTransientNotice(msg, 4500);
      }
    }
    throw err;
  } finally {
    inFlightCwds.delete(cwd);
  }
}

async function fetchRepoMeta(cwd: string): Promise<GitRepoMeta> {
  return await apiGet<GitRepoMeta>(`/workspace/git/meta?cwd=${encodeURIComponent(cwd)}`);
}

function triggerRefresh(): void {
  void appHooks.refreshInspector(true);
}

function buildQuickActionsBarHtml(
  items: readonly ChangeFileItem[],
  ahead: number,
  behind: number,
): string {
  const { stagedCount, unstagedCount, untrackedCount } = summarizeCounts(items);
  const dirty = stagedCount + unstagedCount + untrackedCount > 0;
  const pullBadge = behind > 0 ? ` <span class="rs-mono">${behind}</span>` : '';
  const pushBadge = ahead > 0 ? ` <span class="rs-mono">${ahead}</span>` : '';
  return (
    `<div class="rs-git-actions-bar">` +
    `<button type="button" class="outline secondary rs-mini-btn" data-git-action="commit"` +
    ` title="Commit staged or all changes"${dirty ? '' : ' disabled'}>` +
    `${lucideSvg('gitCommit', 12)}<span>Commit${
      stagedCount > 0 ? ` (${stagedCount})` : ''
    }</span>` +
    `</button>` +
    `<button type="button" class="outline secondary rs-mini-btn" data-git-action="stashes"` +
    ` title="Stash changes or pop saved stashes">${
      lucideSvg('archive', 12)
    }<span>Stash</span></button>` +
    `<button type="button" class="outline secondary rs-mini-btn" data-git-action="fetch"` +
    ` title="Fetch updates from remotes">${lucideSvg('refreshCw', 12)}<span>Fetch</span></button>` +
    `<button type="button" class="outline secondary rs-mini-btn" data-git-action="pull"` +
    ` title="Fast-forward pull (git pull --ff-only)">${
      lucideSvg('arrowDown', 12)
    }<span>Pull${pullBadge}</span></button>` +
    `<button type="button" class="outline secondary rs-mini-btn" data-git-action="push"` +
    ` title="Push commits to remote (confirmed, non-force)">${
      lucideSvg('arrowUp', 12)
    }<span>Push${pushBadge}</span></button>` +
    `</div>`
  );
}

async function handlePanelAction(
  changesPanel: HTMLElement,
  cwd: string,
  items: readonly ChangeFileItem[],
  action: string,
): Promise<void> {
  if (action === 'dismiss-banner') {
    bannersByCwd.delete(cwd);
    syncBannerInDom(cwd);
    changesPanel.querySelector('.rs-git-action-banner')?.remove();
    return;
  }
  if (action === 'commit') {
    if (inFlightCwds.has(cwd)) {
      showTransientNotice(REPO_BUSY_MSG, 3500);
      return;
    }
    if (metaFetchInFlight || isGitActionDialogOpen()) return;
    const counts = summarizeCounts(items);
    openCommitDialog(counts, async (message, stageAll) => {
      await runPostAction(
        cwd,
        '/workspace/git/commit',
        { message, stage_all: stageAll },
        triggerRefresh,
        false,
      );
    });
    return;
  }
  if (action === 'branches' || action === 'stashes') {
    if (inFlightCwds.has(cwd)) {
      showTransientNotice(REPO_BUSY_MSG, 3500);
      return;
    }
    if (metaFetchInFlight || isGitActionDialogOpen()) return;
    const seq = ++metaFetchSeq;
    metaFetchInFlight = true;
    try {
      const meta = await fetchRepoMeta(cwd);
      if (
        seq !== metaFetchSeq || !isCurrentWorkspace(cwd) || inFlightCwds.has(cwd) ||
        isGitActionDialogOpen()
      ) return;
      openBranchesAndStashesDialog(meta, action === 'stashes' ? 'stashes' : 'branches', {
        onSwitchBranch: async (name) => {
          await runPostAction(
            cwd,
            '/workspace/git/branch',
            { action: 'switch', name },
            triggerRefresh,
            false,
          );
        },
        onCreateBranch: async (name) => {
          await runPostAction(
            cwd,
            '/workspace/git/branch',
            { action: 'create', name },
            triggerRefresh,
            false,
          );
        },
        onStashPush: async (message, includeUntracked) => {
          await runPostAction(
            cwd,
            '/workspace/git/stash',
            { action: 'push', message, include_untracked: includeUntracked },
            triggerRefresh,
            false,
          );
        },
        onStashPop: async (refName) => {
          await runPostAction(
            cwd,
            '/workspace/git/stash',
            { action: 'pop', stash_ref: refName },
            triggerRefresh,
            false,
          );
        },
        onStashDrop: async (refName) => {
          await runPostAction(
            cwd,
            '/workspace/git/stash',
            { action: 'drop', stash_ref: refName, confirmed: true },
            triggerRefresh,
            false,
          );
        },
      });
    } catch (err) {
      if (seq === metaFetchSeq && isCurrentWorkspace(cwd)) {
        showTransientNotice(getErrorMessage(err, 'Could not load branches and stashes.'), 4000);
      }
    } finally {
      if (metaFetchSeq === seq) metaFetchInFlight = false;
    }
    return;
  }
  if (action === 'fetch' || action === 'pull') {
    try {
      await runPostAction(cwd, '/workspace/git/sync', { action }, triggerRefresh);
    } catch { /* banner/toast already shown */ }
    return;
  }
  if (action === 'push') {
    if (inFlightCwds.has(cwd)) {
      showTransientNotice(REPO_BUSY_MSG, 3500);
      return;
    }
    if (metaFetchInFlight || isGitActionDialogOpen()) return;
    const seq = ++metaFetchSeq;
    metaFetchInFlight = true;
    try {
      const meta = await fetchRepoMeta(cwd);
      if (
        seq !== metaFetchSeq || !isCurrentWorkspace(cwd) || inFlightCwds.has(cwd) ||
        isGitActionDialogOpen()
      ) return;
      openPushConfirmDialog(meta, async (setUpstream, remote) => {
        await runPostAction(
          cwd,
          '/workspace/git/sync',
          { action: 'push', set_upstream: setUpstream, remote, confirmed: true },
          triggerRefresh,
          false,
        );
      }, cwd);
    } catch (err) {
      if (seq === metaFetchSeq && isCurrentWorkspace(cwd)) {
        showTransientNotice(getErrorMessage(err, 'Could not inspect remote before push.'), 4000);
      }
    } finally {
      if (metaFetchSeq === seq) metaFetchInFlight = false;
    }
  }
}

function asClosestElement(target: EventTarget | null): Element | null {
  if (!target || typeof target !== 'object') return null;
  return typeof (target as { closest?: unknown }).closest === 'function'
    ? (target as Element)
    : null;
}

/** Enhances `#rs-inspector-panel-changes` with quick remote-agnostic Git action controls & delegation. */
export function enhanceGitActionsPanel(
  changesPanel: HTMLElement,
  cwd: string,
  items: readonly ChangeFileItem[],
): void {
  const hdr = changesPanel.querySelector<HTMLElement>('.rs-git-header[data-git-is-repo="1"]');
  if (!hdr) {
    delete changesPanel.dataset.gitActionsCwd;
    return;
  }

  const ahead = Number.parseInt(hdr.dataset.gitAhead || '0', 10) || 0;
  const behind = Number.parseInt(hdr.dataset.gitBehind || '0', 10) || 0;

  changesPanel.querySelector('.rs-git-actions-mount')?.remove();
  const mount = document.createElement('div') as HTMLElement & { _rsBarHtml?: string };
  mount.className = 'rs-git-actions-mount';
  mount.dataset.gitActionsCwd = cwd;
  const barHtml = buildQuickActionsBarHtml(items, ahead, behind);
  mount._rsBarHtml = barHtml;
  mount.innerHTML = barHtml + renderBannerHtml(cwd);
  hdr.parentElement?.insertBefore(mount, hdr.nextSibling);
  changesPanel.dataset.gitActionsCwd = cwd;

  // Store latest items on panel for delegated listener without rebinding per HTMX swap.
  (changesPanel as HTMLElement & { _rsGitItems?: readonly ChangeFileItem[] })._rsGitItems = items;
  appHooks.syncChangesLivePolling();
  if (boundPanels.has(changesPanel)) return;
  boundPanels.add(changesPanel);

  changesPanel.addEventListener('click', (ev: Event) => {
    const target = asClosestElement(ev.target);
    if (!target) return;
    const mountEl = changesPanel.querySelector<HTMLElement>('.rs-git-actions-mount');
    const renderedCwd = mountEl?.dataset.gitActionsCwd || changesPanel.dataset.gitActionsCwd || '';
    if (!renderedCwd || !isCurrentWorkspace(renderedCwd)) return;
    const currentItems =
      (changesPanel as HTMLElement & { _rsGitItems?: readonly ChangeFileItem[] })._rsGitItems || [];

    const fileBtn = target.closest<HTMLButtonElement>('[data-git-file-action]');
    if (fileBtn) {
      ev.preventDefault();
      ev.stopPropagation();
      const op = fileBtn.dataset.gitFileAction || '';
      const path = fileBtn.dataset.gitPath || '';
      if (!path) return;
      if (op === 'stage') {
        void runPostAction(renderedCwd, '/workspace/git/stage', { paths: [path] }, triggerRefresh)
          .catch(() => {});
      } else if (op === 'unstage') {
        void runPostAction(renderedCwd, '/workspace/git/unstage', { paths: [path] }, triggerRefresh)
          .catch(() => {});
      } else if (op === 'discard') {
        if (inFlightCwds.has(renderedCwd)) {
          showTransientNotice(REPO_BUSY_MSG, 3500);
          return;
        }
        if (metaFetchInFlight || isGitActionDialogOpen()) return;
        openDiscardConfirmDialog(path, async () => {
          await runPostAction(
            renderedCwd,
            '/workspace/git/discard',
            { paths: [path], confirmed: true },
            triggerRefresh,
            false,
          );
        }, renderedCwd);
      }
      return;
    }

    const bulkBtn = target.closest<HTMLButtonElement>('[data-git-bulk]');
    if (bulkBtn) {
      ev.preventDefault();
      ev.stopPropagation();
      const op = bulkBtn.dataset.gitBulk;
      const scopedPaths = resolveScopedBulkPaths(
        currentItems,
        bulkBtn.dataset.gitBulkScope || '',
        op,
      );
      const body = scopedPaths ? { paths: scopedPaths } : { all: true };
      if (op === 'stage-all') {
        void runPostAction(renderedCwd, '/workspace/git/stage', body, triggerRefresh)
          .catch(() => {});
      } else if (op === 'unstage-all') {
        void runPostAction(renderedCwd, '/workspace/git/unstage', body, triggerRefresh)
          .catch(() => {});
      }
      return;
    }

    const actBtn = target.closest<HTMLButtonElement>('[data-git-action]');
    if (actBtn?.dataset.gitAction) {
      ev.preventDefault();
      ev.stopPropagation();
      void handlePanelAction(changesPanel, renderedCwd, currentItems, actBtn.dataset.gitAction);
    }
  });
}
