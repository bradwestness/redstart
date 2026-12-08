/** Modal dialogs for confirmed Quick Git Actions: Commit, Discard, Branches & Stashes, and Push. */
import { $, escapeHtml, getErrorMessage, lucideSvg } from '@rs/dom';

export interface GitBranchEntry {
  name: string;
  is_current: boolean;
  upstream?: string | null;
  ahead: number;
  behind: number;
}

export interface GitStashEntry {
  ref_name: string;
  index: number;
  message: string;
  age: string;
}

export interface GitRepoMeta {
  is_repo: boolean;
  repo_root?: string | null;
  branch?: string | null;
  detached: boolean;
  upstream?: string | null;
  remotes: string[];
  ahead: number;
  behind: number;
  branches: GitBranchEntry[];
  stashes: GitStashEntry[];
  staged_count: number;
  unstaged_count: number;
  untracked_count: number;
}

const DIALOG_ID = 'rs-git-action-dialog';
let busy = false;
let dialogGen = 0;

function renderRepoLabelHtml(repo?: string | null): string {
  const trimmed = (repo || '').trim();
  return trimmed
    ? `<div class="rs-muted rs-mono" style="font-size:0.74rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${
      escapeHtml(trimmed)
    }">${escapeHtml(trimmed)}</div>`
    : '';
}

function ensureDialog(): HTMLDialogElement {
  const existing = $<HTMLDialogElement>(DIALOG_ID);
  if (existing) return existing;
  const dlg = document.createElement('dialog');
  dlg.id = DIALOG_ID;
  dlg.className = 'rs-git-action-dialog';
  dlg.addEventListener('cancel', (ev: Event) => {
    if (busy) ev.preventDefault();
  });
  dlg.addEventListener('click', (ev: MouseEvent) => {
    if (ev.target === dlg && !busy) dlg.close();
  });
  document.body.appendChild(dlg);
  return dlg;
}

function setDialogError(dlg: HTMLDialogElement, msg = ''): void {
  const errEl = dlg.querySelector<HTMLElement>('#rs-ga-err');
  if (!errEl) return;
  errEl.textContent = msg;
  errEl.hidden = !msg;
}

function setDialogBusy(dlg: HTMLDialogElement, next: boolean): void {
  busy = next;
  dlg.querySelectorAll<HTMLButtonElement | HTMLInputElement | HTMLTextAreaElement>(
    'button, input, textarea',
  ).forEach((el) => {
    el.disabled = next;
  });
}

export function isGitActionDialogOpen(): boolean {
  return Boolean($<HTMLDialogElement>(DIALOG_ID)?.open);
}

export function closeGitActionDialog(force = false): void {
  if (!force && busy) return;
  dialogGen += 1;
  if (force) busy = false;
  const dlg = $<HTMLDialogElement>(DIALOG_ID);
  if (dlg?.open) dlg.close();
}

export function resetGitActionDialogForTest(): void {
  busy = false;
  dialogGen += 1;
  $(DIALOG_ID)?.remove();
}

export function openDiscardConfirmDialog(
  path: string,
  onConfirm: () => Promise<void>,
  repoLabel?: string,
): void {
  if (busy) return;
  const dlg = ensureDialog();
  if (dlg.open) return;
  const myGen = ++dialogGen;
  dlg.innerHTML = `<article class="rs-git-action-article">` +
    `<header class="rs-git-action-hdr">` +
    `<span style="display:inline-flex;align-items:center;gap:0.4rem;">` +
    `${lucideSvg('undo2', 16)}<strong>Discard changes?</strong></span>` +
    `<button type="button" class="rs-icon-btn" id="rs-ga-close" aria-label="Close">${
      lucideSvg('x', 15)
    }</button>` +
    `</header>` +
    renderRepoLabelHtml(repoLabel) +
    `<p class="rs-muted" style="margin:0;font-size:0.84rem;">` +
    `This permanently discards unstaged edits (or deletes an untracked file) for:</p>` +
    `<div class="rs-mono rs-ga-path-pill">${escapeHtml(path)}</div>` +
    `<div id="rs-ga-err" class="rs-wt-err" hidden></div>` +
    `<footer class="rs-git-action-footer">` +
    `<button type="button" class="outline secondary rs-sm-btn" id="rs-ga-cancel">Cancel</button>` +
    `<button type="button" class="rs-sm-btn rs-wt-danger-btn" id="rs-ga-confirm">Discard</button>` +
    `</footer></article>`;

  dlg.querySelector('#rs-ga-close')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelector('#rs-ga-cancel')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelector('#rs-ga-confirm')?.addEventListener('click', async () => {
    if (busy || dialogGen !== myGen) return;
    setDialogError(dlg);
    setDialogBusy(dlg, true);
    try {
      await onConfirm();
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      dlg.close();
    } catch (err) {
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      setDialogError(dlg, getErrorMessage(err, 'Discard failed.'));
    }
  });
  dlg.showModal();
}

export function openCommitDialog(
  opts: { stagedCount: number; unstagedCount: number; untrackedCount: number },
  onCommit: (message: string, stageAll: boolean) => Promise<void>,
): void {
  if (busy) return;
  const dlg = ensureDialog();
  if (dlg.open) return;
  const myGen = ++dialogGen;
  const hasUnstaged = opts.unstagedCount + opts.untrackedCount > 0;
  const defaultStageAll = opts.stagedCount === 0 && hasUnstaged;
  const countLabel = opts.stagedCount > 0
    ? `${opts.stagedCount} staged file${opts.stagedCount === 1 ? '' : 's'}`
    : 'No files staged yet';

  dlg.innerHTML = `<article class="rs-git-action-article">` +
    `<header class="rs-git-action-hdr">` +
    `<span style="display:inline-flex;align-items:center;gap:0.4rem;">` +
    `${lucideSvg('gitCommit', 16)}<strong>Commit Changes</strong></span>` +
    `<button type="button" class="rs-icon-btn" id="rs-ga-close" aria-label="Close">${
      lucideSvg('x', 15)
    }</button>` +
    `</header>` +
    `<div class="rs-muted" style="font-size:0.78rem;">${escapeHtml(countLabel)}</div>` +
    `<form id="rs-ga-commit-form" style="display:flex;flex-direction:column;gap:0.6rem;margin:0;">` +
    `<textarea id="rs-ga-commit-msg" rows="3" placeholder="Commit message (e.g. feat: add quick git actions)" style="margin:0;font-size:0.86rem;"></textarea>` +
    (hasUnstaged
      ? `<label class="rs-wt-check"><input type="checkbox" id="rs-ga-stage-all"${
        defaultStageAll ? ' checked' : ''
      }><span>Stage all changes before committing</span></label>`
      : '') +
    `<div id="rs-ga-err" class="rs-wt-err" hidden></div>` +
    `<footer class="rs-git-action-footer">` +
    `<button type="button" class="outline secondary rs-sm-btn" id="rs-ga-cancel">Cancel</button>` +
    `<button type="submit" class="rs-sm-btn rs-btn-accent">Commit</button>` +
    `</footer></form></article>`;

  dlg.querySelector('#rs-ga-close')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelector('#rs-ga-cancel')?.addEventListener('click', () => !busy && dlg.close());
  const msgEl = dlg.querySelector<HTMLTextAreaElement>('#rs-ga-commit-msg');
  const form = dlg.querySelector<HTMLFormElement>('#rs-ga-commit-form');
  const submit = async (): Promise<void> => {
    if (busy || dialogGen !== myGen) return;
    const message = msgEl?.value.trim() || '';
    if (!message) return setDialogError(dlg, 'Enter a commit message.');
    const stageAll = Boolean(dlg.querySelector<HTMLInputElement>('#rs-ga-stage-all')?.checked);
    setDialogError(dlg);
    setDialogBusy(dlg, true);
    try {
      await onCommit(message, stageAll);
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      dlg.close();
    } catch (err) {
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      setDialogError(dlg, getErrorMessage(err, 'Commit failed.'));
    }
  };
  form?.addEventListener('submit', (ev: Event) => {
    ev.preventDefault();
    void submit();
  });
  msgEl?.addEventListener('keydown', (ev: KeyboardEvent) => {
    if ((ev.metaKey || ev.ctrlKey) && ev.key === 'Enter') {
      ev.preventDefault();
      void submit();
    }
  });
  dlg.showModal();
  msgEl?.focus();
}

export function openPushConfirmDialog(
  meta: GitRepoMeta,
  onConfirm: (setUpstream: boolean, remote: string | null) => Promise<void>,
  repoLabel?: string,
): void {
  if (busy) return;
  const dlg = ensureDialog();
  if (dlg.open) return;
  const myGen = ++dialogGen;
  const branch = meta.branch || 'HEAD';
  const defaultRemote = meta.remotes[0] || 'origin';
  const needsUpstream = !meta.upstream;
  const targetDest = meta.upstream || `${defaultRemote}/${branch}`;

  dlg.innerHTML = `<article class="rs-git-action-article">` +
    `<header class="rs-git-action-hdr">` +
    `<span style="display:inline-flex;align-items:center;gap:0.4rem;">` +
    `${lucideSvg('arrowUp', 16)}<strong>Push to Remote?</strong></span>` +
    `<button type="button" class="rs-icon-btn" id="rs-ga-close" aria-label="Close">${
      lucideSvg('x', 15)
    }</button>` +
    `</header>` +
    renderRepoLabelHtml(meta.repo_root || repoLabel) +
    `<div class="rs-mono rs-ga-path-pill" style="display:inline-flex;align-items:center;gap:0.3rem;flex-wrap:wrap;">` +
    `<span>${escapeHtml(branch)}</span>${lucideSvg('arrowRight', 12)}` +
    `<span>${escapeHtml(targetDest)}</span>${
      meta.ahead > 0 ? ` <span>(${meta.ahead} ahead)</span>` : ''
    }</div>` +
    (needsUpstream
      ? `<label class="rs-wt-check"><input type="checkbox" id="rs-ga-set-upstream" checked>` +
        `<span>Set upstream tracking branch (<code>-u ${
          escapeHtml(defaultRemote)
        }</code>)</span></label>`
      : '') +
    `<p class="rs-muted" style="margin:0;font-size:0.78rem;">` +
    `Uses standard non-force <code>git push</code>. Any forge PR/MR URL printed by the remote will be surfaced as a one-tap link.</p>` +
    `<div id="rs-ga-err" class="rs-wt-err" hidden></div>` +
    `<footer class="rs-git-action-footer">` +
    `<button type="button" class="outline secondary rs-sm-btn" id="rs-ga-cancel">Cancel</button>` +
    `<button type="button" class="rs-sm-btn rs-btn-accent" id="rs-ga-confirm">Push</button>` +
    `</footer></article>`;

  dlg.querySelector('#rs-ga-close')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelector('#rs-ga-cancel')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelector('#rs-ga-confirm')?.addEventListener('click', async () => {
    if (busy || dialogGen !== myGen) return;
    const setUpstream = Boolean(
      dlg.querySelector<HTMLInputElement>('#rs-ga-set-upstream')?.checked,
    );
    setDialogError(dlg);
    setDialogBusy(dlg, true);
    try {
      await onConfirm(setUpstream, setUpstream ? defaultRemote : null);
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      dlg.close();
    } catch (err) {
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      setDialogError(dlg, getErrorMessage(err, 'Push failed.'));
    }
  });
  dlg.showModal();
}

export interface BranchStashDialogCallbacks {
  onSwitchBranch: (name: string) => Promise<void>;
  onCreateBranch: (name: string) => Promise<void>;
  onStashPush: (message: string, includeUntracked: boolean) => Promise<void>;
  onStashPop: (refName: string) => Promise<void>;
  onStashDrop: (refName: string) => Promise<void>;
}

export function openBranchesAndStashesDialog(
  meta: GitRepoMeta,
  initialSection: 'branches' | 'stashes',
  cbs: BranchStashDialogCallbacks,
): void {
  if (busy) return;
  const dlg = ensureDialog();
  if (dlg.open) return;
  const myGen = ++dialogGen;
  const dirty = meta.staged_count + meta.unstaged_count + meta.untracked_count > 0;
  let activeSec: 'branches' | 'stashes' = initialSection;

  const branchRows = meta.branches.length
    ? meta.branches.map((b) => {
      const aheadHtml = b.ahead
        ? `<span style="display:inline-flex;align-items:center;gap:1px;">${
          lucideSvg('arrowUp', 11)
        }${b.ahead}</span>`
        : '';
      const behindHtml = b.behind
        ? `<span style="display:inline-flex;align-items:center;gap:1px;">${
          lucideSvg('arrowDown', 11)
        }${b.behind}</span>`
        : '';
      const delta = [aheadHtml, behindHtml].filter(Boolean).join(' ');
      return (
        `<button type="button" class="rs-ga-list-row${b.is_current ? ' active' : ''}"` +
        ` data-ga-switch="${escapeHtml(b.name)}"${b.is_current ? ' disabled' : ''}>` +
        `<span class="rs-mono" style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;">` +
        `${escapeHtml(b.name)}</span>` +
        (delta
          ? `<span class="rs-muted rs-mono" style="display:inline-flex;align-items:center;gap:0.35rem;font-size:0.74rem;">${delta}</span>`
          : '') +
        (b.is_current ? `<span class="rs-host-pill">Current</span>` : '') +
        `</button>`
      );
    }).join('')
    : '<div class="rs-muted" style="font-size:0.8rem;">No local branches yet.</div>';

  const stashRows = meta.stashes.length
    ? meta.stashes.map((s) =>
      `<div class="rs-ga-stash-row">` +
      `<div style="min-width:0;flex:1;">` +
      `<div class="rs-mono" style="font-size:0.78rem;"><strong>${
        escapeHtml(s.ref_name)
      }</strong> <span class="rs-muted">${escapeHtml(s.age)}</span></div>` +
      `<div class="rs-muted" style="font-size:0.78rem;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
        escapeHtml(s.message)
      }</div></div>` +
      `<div style="display:flex;gap:0.25rem;flex-shrink:0;">` +
      `<button type="button" class="outline secondary rs-mini-btn" data-ga-stash-pop="${
        escapeHtml(s.ref_name)
      }">Pop</button>` +
      `<button type="button" class="outline secondary rs-mini-btn" data-ga-stash-drop="${
        escapeHtml(s.ref_name)
      }" title="Drop stash">${lucideSvg('trash2', 12)}</button>` +
      `</div></div>`
    ).join('')
    : '<div class="rs-muted" style="font-size:0.8rem;">No stashes saved.</div>';

  dlg.innerHTML = `<article class="rs-git-action-article">` +
    `<header class="rs-git-action-hdr">` +
    `<span style="display:inline-flex;align-items:center;gap:0.4rem;">` +
    `${lucideSvg('gitBranch', 16)}<strong>Branches &amp; Stashes</strong></span>` +
    `<button type="button" class="rs-icon-btn" id="rs-ga-close" aria-label="Close">${
      lucideSvg('x', 15)
    }</button></header>` +
    `<div class="rs-scope-bar" role="tablist">` +
    `<button type="button" class="rs-scope-tab${
      activeSec === 'branches' ? ' active' : ''
    }" data-ga-tab="branches">Branches (${meta.branches.length})</button>` +
    `<button type="button" class="rs-scope-tab${
      activeSec === 'stashes' ? ' active' : ''
    }" data-ga-tab="stashes">Stashes (${meta.stashes.length})</button>` +
    `</div>` +
    `<div id="rs-ga-err" class="rs-wt-err" hidden></div>` +
    `<div id="rs-ga-pane-branches"${activeSec === 'branches' ? '' : ' hidden'}>` +
    `<form id="rs-ga-create-branch-form" class="rs-ga-inline-form">` +
    `<input type="text" id="rs-ga-new-branch" class="rs-mono" placeholder="New branch (e.g. feat/my-change)" autocomplete="off">` +
    `<button type="submit" class="rs-sm-btn rs-btn-accent">Create</button></form>` +
    `<div class="rs-ga-list">${branchRows}</div></div>` +
    `<div id="rs-ga-pane-stashes"${activeSec === 'stashes' ? '' : ' hidden'}>` +
    (dirty
      ? `<form id="rs-ga-stash-form" style="display:flex;flex-direction:column;gap:0.45rem;margin-bottom:0.55rem;">` +
        `<div class="rs-ga-inline-form">` +
        `<input type="text" id="rs-ga-stash-msg" placeholder="Optional stash message" autocomplete="off">` +
        `<button type="submit" class="rs-sm-btn rs-btn-accent">Stash</button></div>` +
        `<label class="rs-wt-check"><input type="checkbox" id="rs-ga-stash-untracked" checked>` +
        `<span>Include untracked files (<code>-u</code>)</span></label></form>`
      : '<div class="rs-muted" style="font-size:0.78rem;margin-bottom:0.45rem;">Working tree is clean.</div>') +
    `<div class="rs-ga-list">${stashRows}</div></div></article>`;

  const runOp = async (fn: () => Promise<void>): Promise<void> => {
    if (busy || dialogGen !== myGen) return;
    setDialogError(dlg);
    setDialogBusy(dlg, true);
    try {
      await fn();
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      dlg.close();
    } catch (err) {
      if (dialogGen !== myGen) return;
      setDialogBusy(dlg, false);
      setDialogError(dlg, getErrorMessage(err, 'Git action failed.'));
    }
  };

  dlg.querySelector('#rs-ga-close')?.addEventListener('click', () => !busy && dlg.close());
  dlg.querySelectorAll<HTMLButtonElement>('[data-ga-tab]').forEach((btn) => {
    btn.addEventListener('click', () => {
      activeSec = btn.dataset.gaTab === 'stashes' ? 'stashes' : 'branches';
      dlg.querySelectorAll<HTMLButtonElement>('[data-ga-tab]').forEach((b) =>
        b.classList.toggle('active', b === btn)
      );
      const bPane = dlg.querySelector<HTMLElement>('#rs-ga-pane-branches');
      const sPane = dlg.querySelector<HTMLElement>('#rs-ga-pane-stashes');
      if (bPane) bPane.hidden = activeSec !== 'branches';
      if (sPane) sPane.hidden = activeSec !== 'stashes';
    });
  });

  dlg.querySelector('#rs-ga-create-branch-form')?.addEventListener('submit', (ev: Event) => {
    ev.preventDefault();
    const name = dlg.querySelector<HTMLInputElement>('#rs-ga-new-branch')?.value.trim() || '';
    if (!name) return setDialogError(dlg, 'Enter a branch name.');
    void runOp(() => cbs.onCreateBranch(name));
  });

  dlg.querySelector('#rs-ga-stash-form')?.addEventListener('submit', (ev: Event) => {
    ev.preventDefault();
    const msg = dlg.querySelector<HTMLInputElement>('#rs-ga-stash-msg')?.value.trim() || '';
    const inc = Boolean(dlg.querySelector<HTMLInputElement>('#rs-ga-stash-untracked')?.checked);
    void runOp(() => cbs.onStashPush(msg, inc));
  });

  const article = dlg.querySelector<HTMLElement>('.rs-git-action-article');
  article?.addEventListener('click', (ev: Event) => {
    const raw = ev.target;
    const t =
      raw && typeof raw === 'object' && typeof (raw as { closest?: unknown }).closest === 'function'
        ? (raw as Element)
        : null;
    const sw = t?.closest<HTMLButtonElement>('[data-ga-switch]');
    if (sw?.dataset.gaSwitch) {
      void runOp(() => cbs.onSwitchBranch(sw.dataset.gaSwitch!));
      return;
    }
    const pop = t?.closest<HTMLButtonElement>('[data-ga-stash-pop]');
    if (pop?.dataset.gaStashPop) {
      void runOp(() => cbs.onStashPop(pop.dataset.gaStashPop!));
      return;
    }
    const drop = t?.closest<HTMLButtonElement>('[data-ga-stash-drop]');
    if (drop?.dataset.gaStashDrop) {
      const refName = drop.dataset.gaStashDrop;
      if (!drop.dataset.confirmedOnce) {
        drop.dataset.confirmedOnce = '1';
        drop.classList.add('rs-wt-danger-btn');
        drop.textContent = 'Confirm drop';
        return;
      }
      void runOp(() => cbs.onStashDrop(refName));
    }
  });

  dlg.showModal();
}
