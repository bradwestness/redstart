/** Modal cleanup confirmation dialog for linked Git worktrees with in-flight & sequence guards. */
import { $, getErrorMessage, lucideSvg } from '@rs/dom';
import { showTransientNotice } from '@rs/state';

export interface WorktreeInfo {
  path: string;
  main_repo_path: string;
  branch: string | null;
  head_sha: string;
  is_main: boolean;
  is_managed: boolean;
  is_dirty: boolean;
  is_merged: boolean;
  base_ref: string | null;
  ahead: number;
  behind: number;
  locked: boolean;
  prunable: boolean;
}

export interface WorktreeListResponse {
  is_repo: boolean;
  main_repo_path: string | null;
  default_base_ref: string | null;
  worktrees: WorktreeInfo[];
}

export interface CleanupWorktreeResponse {
  removed_path: string;
  main_repo_path: string;
  deleted_branch: string | null;
  pruned: boolean;
  branch_delete_warning?: string | null;
}

export interface WorktreeCleanupOptions {
  deleteBranch: boolean;
  force: boolean;
  archiveSessionId?: string | null;
}

export type WorktreeCleanupRunner = (
  wt: WorktreeInfo,
  opts: WorktreeCleanupOptions,
) => Promise<CleanupWorktreeResponse>;

let cleanupDialogSeq = 0;
let cleanupBusySeq = 0;
let boundCancelDialogs = new WeakSet<HTMLElement>();

export function isWorktreeCleanupBusy(): boolean {
  const dlg = $<HTMLDialogElement>('rs-worktree-cleanup-dialog');
  return cleanupBusySeq !== 0 && cleanupBusySeq === cleanupDialogSeq && (!dlg || dlg.open);
}

export function resetWorktreeCleanupDialogForTest(): void {
  cleanupDialogSeq = 0;
  cleanupBusySeq = 0;
  boundCancelDialogs = new WeakSet<HTMLElement>();
  const dlg = $('rs-worktree-cleanup-dialog');
  if (dlg && typeof dlg.remove === 'function') dlg.remove();
}

function makeCheckboxRow(
  id: string,
  checked: boolean,
  labelParts: readonly (string | HTMLElement)[],
): { row: HTMLLabelElement; input: HTMLInputElement } {
  const row = document.createElement('label');
  row.className = 'rs-wt-check';
  const input = document.createElement('input');
  input.type = 'checkbox';
  input.id = id;
  input.checked = checked;
  const textSpan = document.createElement('span');
  for (const part of labelParts) {
    if (typeof part === 'string') {
      if (labelParts.length === 1) textSpan.textContent = part;
      else {
        const chunk = document.createElement('span');
        chunk.textContent = part;
        textSpan.appendChild(chunk);
      }
    } else {
      textSpan.appendChild(part);
    }
  }
  row.append(input, textSpan);
  return { row, input };
}

function formatCleanupStatus(wt: WorktreeInfo): { isSafe: boolean; statusMsg: string } {
  const isSafe = wt.is_merged && !wt.is_dirty && !wt.locked;
  const statusMsg = wt.locked
    ? 'Warning: this worktree is locked. Unlock it or enable force remove.'
    : wt.is_dirty
    ? 'Warning: this worktree has uncommitted changes.'
    : !wt.is_merged
    ? `Warning: branch has ${wt.ahead} unmerged commit${wt.ahead === 1 ? '' : 's'} vs ${
      wt.base_ref || 'main'
    }.`
    : wt.prunable
    ? 'Worktree folder is missing on disk and branch is merged — safe to prune.'
    : `Merged into ${wt.base_ref || 'main'} and clean — safe to remove.`;
  return { isSafe, statusMsg };
}

export function openWorktreeCleanupModal(
  wt: WorktreeInfo,
  sessionId: string | null | undefined,
  runCleanup: WorktreeCleanupRunner,
): void {
  let dlg = $<HTMLDialogElement>('rs-worktree-cleanup-dialog');
  if (!dlg) {
    dlg = document.createElement('dialog');
    dlg.id = 'rs-worktree-cleanup-dialog';
    document.body.appendChild(dlg);
  }
  if (!boundCancelDialogs.has(dlg)) {
    boundCancelDialogs.add(dlg);
    dlg.addEventListener('cancel', (ev: Event) => {
      if (cleanupBusySeq !== 0 && cleanupBusySeq === cleanupDialogSeq) {
        ev.preventDefault();
      }
    });
    dlg.addEventListener('close', () => {
      cleanupDialogSeq += 1;
      cleanupBusySeq = 0;
    });
  }
  if (cleanupBusySeq !== 0 && cleanupBusySeq === cleanupDialogSeq && dlg.open) return;

  const seq = ++cleanupDialogSeq;
  cleanupBusySeq = 0;
  while (dlg.firstElementChild) dlg.firstElementChild.remove();

  const branchName = wt.branch || wt.head_sha || 'detached';
  const { isSafe, statusMsg } = formatCleanupStatus(wt);

  const article = document.createElement('article');
  article.className = 'rs-wt-cleanup-article';

  const header = document.createElement('header');
  const closeBtn = document.createElement('button');
  closeBtn.type = 'button';
  closeBtn.id = 'rs-wt-clean-close';
  closeBtn.setAttribute('aria-label', 'Close');
  closeBtn.setAttribute('rel', 'prev');
  const titleEl = document.createElement('strong');
  titleEl.textContent = 'Clean Up Worktree';
  header.append(closeBtn, titleEl);

  const meta = document.createElement('div');
  meta.className = 'rs-wt-cleanup-meta';
  const badge = document.createElement('div');
  badge.className = 'rs-wt-badge rs-mono';
  badge.innerHTML = lucideSvg('gitBranch', 13);
  const branchSpan = document.createElement('span');
  branchSpan.textContent = branchName;
  badge.appendChild(branchSpan);

  const pathEl = document.createElement('div');
  pathEl.className = 'rs-mono rs-muted';
  pathEl.style.fontSize = '0.74rem';
  pathEl.style.wordBreak = 'break-all';
  pathEl.textContent = wt.path;

  const statusEl = document.createElement('div');
  statusEl.className = `rs-wt-cleanup-status ${isSafe ? 'is-safe' : 'is-warn'}`;
  statusEl.textContent = statusMsg;
  meta.append(badge, pathEl, statusEl);

  const branchCode = document.createElement('code');
  branchCode.className = 'rs-mono';
  branchCode.textContent = branchName;
  const delBranchRow = makeCheckboxRow('rs-wt-del-branch', wt.is_merged, [
    'Delete local branch ',
    branchCode,
  ]);
  const archiveRow = sessionId
    ? makeCheckboxRow('rs-wt-archive-sess', true, ['Archive session in drawer'])
    : null;
  const forceRow = !isSafe
    ? makeCheckboxRow('rs-wt-force-rm', false, [
      'Force remove (discard uncommitted/unmerged changes)',
    ])
    : null;

  const errEl = document.createElement('div');
  errEl.id = 'rs-wt-clean-err';
  errEl.className = 'rs-wt-err';
  errEl.hidden = true;

  const footer = document.createElement('footer');
  footer.style.display = 'flex';
  footer.style.justifyContent = 'flex-end';
  footer.style.gap = '0.5rem';
  footer.style.marginTop = '0.65rem';

  const cancelBtn = document.createElement('button');
  cancelBtn.type = 'button';
  cancelBtn.className = 'outline secondary rs-sm-btn';
  cancelBtn.id = 'rs-wt-clean-cancel';
  cancelBtn.textContent = 'Cancel';

  const confirmBtn = document.createElement('button');
  confirmBtn.type = 'button';
  confirmBtn.className = 'rs-sm-btn rs-wt-danger-btn';
  confirmBtn.id = 'rs-wt-clean-confirm';
  confirmBtn.innerHTML = lucideSvg('trash2', 13);
  const confirmLabel = document.createElement('span');
  confirmLabel.textContent = 'Remove worktree';
  confirmBtn.appendChild(confirmLabel);

  footer.append(cancelBtn, confirmBtn);
  article.append(header, meta, delBranchRow.row);
  if (archiveRow) article.appendChild(archiveRow.row);
  if (forceRow) article.appendChild(forceRow.row);
  article.append(errEl, footer);
  dlg.appendChild(article);

  const setBusy = (busy: boolean): void => {
    closeBtn.disabled = busy;
    cancelBtn.disabled = busy;
    confirmBtn.disabled = busy;
    delBranchRow.input.disabled = busy;
    if (archiveRow) archiveRow.input.disabled = busy;
    if (forceRow) forceRow.input.disabled = busy;
    confirmLabel.textContent = busy ? 'Removing…' : 'Remove worktree';
  };

  const close = (): void => {
    if (cleanupBusySeq === seq || seq !== cleanupDialogSeq) return;
    dlg?.close();
  };

  closeBtn.onclick = close;
  cancelBtn.onclick = close;
  confirmBtn.onclick = async () => {
    if (cleanupBusySeq === seq || seq !== cleanupDialogSeq) return;
    cleanupBusySeq = seq;
    setBusy(true);
    errEl.hidden = true;
    try {
      const res = await runCleanup(wt, {
        deleteBranch: delBranchRow.input.checked,
        force: forceRow?.input.checked ?? false,
        archiveSessionId: archiveRow?.input.checked ? sessionId : null,
      });
      if (seq === cleanupDialogSeq) {
        cleanupBusySeq = 0;
        setBusy(false);
        dlg?.close();
      }
      const msg = res.branch_delete_warning
        ? `Removed worktree ${branchName} (${res.branch_delete_warning})`
        : `Removed worktree ${branchName}`;
      showTransientNotice(msg, res.branch_delete_warning ? 5000 : 3500);
    } catch (err) {
      const msg = getErrorMessage(err, 'Failed to clean up worktree');
      if (seq === cleanupDialogSeq) {
        cleanupBusySeq = 0;
        setBusy(false);
        errEl.textContent = msg;
        errEl.hidden = false;
      } else {
        showTransientNotice(msg, 4500);
      }
    }
  };
  dlg.showModal();
}
