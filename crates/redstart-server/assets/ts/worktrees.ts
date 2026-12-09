/** First-class Git Worktree session creation, drawer badges, and safe post-merge cleanup. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml, getErrorMessage, getShellEl, lucideSvg } from '@rs/dom';
import { appHooks, showTransientNotice, state } from '@rs/state';
import type { SessionRecord } from '@rs/types';
import {
  type CleanupWorktreeResponse,
  isWorktreeCleanupBusy,
  openWorktreeCleanupModal,
  resetWorktreeCleanupDialogForTest,
  type WorktreeInfo,
  type WorktreeListResponse,
} from '@rs/worktree_cleanup_dialog';

export type { CleanupWorktreeResponse, WorktreeInfo, WorktreeListResponse };

let worktreesByPath = new Map<string, WorktreeInfo>();
let newSessionMode: 'dir' | 'worktree' = 'dir';
let refreshSeq = 0;
let inspectRepoSeq = 0;
let lastAutoBaseRef = '';
let cwdProbeTimer: ReturnType<typeof setTimeout> | null = null;
let uiInitialized = false;
let newSessionCreateBusy = false;
let newSessionOpenSeq = 0;
let activeCreateSeq = 0;
let boundNewSessionDialogs = new WeakSet<HTMLElement>();

export { isWorktreeCleanupBusy };

export function isWorktreeCreateBusy(): boolean {
  const dlg = $<HTMLDialogElement>('rs-new-session-dialog');
  return newSessionCreateBusy && (!dlg || dlg.open);
}

export function normalizeWorktreePath(raw: string | null | undefined): string {
  return String(raw || '').trim().replace(/\\/g, '/').replace(/\/+$/, '');
}

export function getWorktreeForCwd(cwd: string | null | undefined): WorktreeInfo | null {
  const norm = normalizeWorktreePath(cwd);
  if (!norm) return null;
  const exact = worktreesByPath.get(norm);
  if (exact && !exact.is_main) return exact;
  for (const [key, wt] of worktreesByPath.entries()) {
    if (!wt.is_main && norm.startsWith(`${key}/`)) return wt;
  }
  return null;
}

export function setWorktreesForTest(list: readonly WorktreeInfo[]): void {
  worktreesByPath = new Map();
  for (const wt of list) {
    if (!wt.is_main) worktreesByPath.set(normalizeWorktreePath(wt.path), wt);
  }
}

export function resetWorktreesForTest(): void {
  worktreesByPath = new Map();
  newSessionMode = 'dir';
  refreshSeq = inspectRepoSeq = 0;
  lastAutoBaseRef = '';
  if (cwdProbeTimer !== null) clearTimeout(cwdProbeTimer);
  cwdProbeTimer = null;
  uiInitialized = false;
  newSessionCreateBusy = false;
  newSessionOpenSeq = activeCreateSeq = 0;
  boundNewSessionDialogs = new WeakSet<HTMLElement>();
  resetWorktreeCleanupDialogForTest();
  const ids = [
    'rs-worktree-section',
    'rs-worktree-panel',
  ];
  for (const id of ids) {
    const el = $(id);
    if (el && typeof el.remove === 'function') el.remove();
  }
}

function resetAutoBaseRef(): void {
  const baseInp = $<HTMLInputElement>('rs-wt-base-input');
  if (baseInp) baseInp.value = '';
  lastAutoBaseRef = '';
}

export function getNewSessionMode(): 'dir' | 'worktree' {
  return newSessionMode;
}

export async function refreshWorktrees(cwd?: string | null): Promise<WorktreeInfo[]> {
  const seq = ++refreshSeq;
  const targetCwd = (cwd ?? state.cwd ?? '').trim();
  const q = targetCwd ? `?cwd=${encodeURIComponent(targetCwd)}` : '';
  try {
    const res = await apiGet<{ worktrees?: WorktreeInfo[] }>(`/api/worktrees${q}`);
    if (seq !== refreshSeq) return [...worktreesByPath.values()];
    worktreesByPath = new Map(
      (res?.worktrees ?? [])
        .filter((wt) => !wt.is_main && wt.path)
        .map((wt) => [normalizeWorktreePath(wt.path), wt]),
    );
    appHooks.renderSessions();
  } catch { /* ignore transient refresh errors */ }
  return [...worktreesByPath.values()];
}

export function formatWorktreeStatus(
  wt: WorktreeInfo,
): { label: string; tone: 'merged' | 'dirty' | 'active' } {
  if (wt.is_dirty) return { label: 'Dirty', tone: 'dirty' };
  if (wt.is_merged) return { label: 'Merged', tone: 'merged' };
  if (wt.ahead > 0) return { label: `+${wt.ahead}`, tone: 'active' };
  return { label: 'Worktree', tone: 'active' };
}

export function patchSessionWorktreeUi(row: HTMLElement, s: SessionRecord): void {
  const cwd = s.cwd || state.meta[s.sessionId]?.cwd || null;
  const wt = getWorktreeForCwd(cwd);
  const badgeEl = row.querySelector<HTMLElement>('.rs-session-wt');
  const cleanBtn = row.querySelector<HTMLButtonElement>('button[data-action="cleanup-worktree"]');
  if (badgeEl) {
    if (wt) {
      const branchText = wt.branch || wt.head_sha || 'detached';
      const st = formatWorktreeStatus(wt);
      const html =
        `<span class="rs-wt-badge rs-mono" title="${escapeHtml(wt.path)}">${
          lucideSvg('gitBranch', 11)
        }<span class="rs-wt-branch">${escapeHtml(branchText)}</span></span>` +
        `<span class="rs-wt-status-pill is-${st.tone}">${escapeHtml(st.label)}</span>`;
      if (badgeEl.innerHTML !== html) badgeEl.innerHTML = html;
      badgeEl.hidden = false;
    } else if (!badgeEl.hidden) {
      badgeEl.hidden = true;
      badgeEl.innerHTML = '';
    }
  }
  if (cleanBtn) {
    cleanBtn.hidden = !wt;
    if (wt) {
      const title = wt.is_merged && !wt.is_dirty
        ? `Clean up merged worktree (${wt.branch || wt.head_sha})`
        : `Clean up worktree (${wt.branch || wt.head_sha})`;
      cleanBtn.title = title;
      cleanBtn.setAttribute('aria-label', title);
      cleanBtn.classList.toggle('is-ready', wt.is_merged && !wt.is_dirty);
      const iconHtml = lucideSvg('trash2', 13);
      if (cleanBtn.innerHTML !== iconHtml) cleanBtn.innerHTML = iconHtml;
    }
  }
}

export async function createWorktreeAndStartSession(
  repoCwd: string,
  branch?: string,
  baseRef?: string,
  targetAgentId?: string | null,
): Promise<WorktreeInfo> {
  const res = await apiPost<{ worktree: WorktreeInfo }>('/workspace/worktrees', {
    cwd: repoCwd,
    branch: (branch || '').trim() || undefined,
    base_ref: (baseRef || '').trim() || undefined,
  });
  const wt = res?.worktree;
  if (!wt?.path) throw new Error('Server did not return a worktree path.');
  worktreesByPath.set(normalizeWorktreePath(wt.path), wt);
  const switchingAgent = Boolean(
    targetAgentId && targetAgentId.trim() && targetAgentId.trim() !== state.activeAgentId,
  );
  let sid: string | null = null;
  if (switchingAgent && targetAgentId) {
    const launched = await apiPost<{ session_id?: string; agent_id?: string; cwd?: string }>(
      '/api/fleet/launch',
      { agent_id: targetAgentId.trim(), cwd: wt.path },
    ).catch(() => null);
    sid = launched?.session_id ?? null;
    if (sid) {
      await appHooks.jumpToAgentSession(launched?.agent_id ?? targetAgentId.trim(), {
        sessionId: sid,
        cwd: launched?.cwd ?? wt.path,
      });
    }
  } else {
    sid = await appHooks.startNewSession(wt.path);
  }
  if (!sid) {
    try {
      await apiPost<CleanupWorktreeResponse>('/workspace/worktrees/cleanup', {
        path: wt.path,
        main_repo_path: wt.main_repo_path || undefined,
        delete_branch: true,
        force: false,
      });
      worktreesByPath.delete(normalizeWorktreePath(wt.path));
    } catch {
      void refreshWorktrees(wt.path);
    }
    throw new Error('Could not start agent session in the new worktree.');
  }
  void refreshWorktrees(wt.path);
  return wt;
}

export async function cleanupWorktreeSession(
  wt: WorktreeInfo,
  opts: { deleteBranch: boolean; force: boolean; archiveSessionId?: string | null },
): Promise<CleanupWorktreeResponse> {
  const res = await apiPost<CleanupWorktreeResponse>('/workspace/worktrees/cleanup', {
    path: wt.path,
    main_repo_path: wt.main_repo_path || undefined,
    delete_branch: opts.deleteBranch,
    force: opts.force,
    archive_session_id: opts.archiveSessionId || undefined,
  });
  if (!res) throw new Error('Server did not confirm worktree cleanup.');
  const removedNorm = normalizeWorktreePath(res.removed_path || wt.path);
  worktreesByPath.delete(removedNorm);
  if (opts.archiveSessionId) {
    state.meta[opts.archiveSessionId] = {
      ...(state.meta[opts.archiveSessionId] ?? { session_id: opts.archiveSessionId }),
      archived: true,
    };
  }
  const activeNorm = normalizeWorktreePath(state.cwd);
  if (
    res.main_repo_path && (activeNorm === removedNorm || activeNorm.startsWith(`${removedNorm}/`))
  ) {
    state.cwd = res.main_repo_path;
    appHooks.updateTopbarCwd();
    void appHooks.refreshInspector();
  }
  appHooks.renderSessions();
  void refreshWorktrees(res.main_repo_path || state.cwd);
  return res;
}

function setCreateError(msg?: string): void {
  const errEl = $('rs-wt-create-err');
  if (!errEl) return;
  errEl.textContent = msg || '';
  errEl.hidden = !msg;
}

function submitLabelForMode(): string {
  return newSessionMode === 'worktree' ? 'Create Worktree & Start' : 'Start Session';
}

function setNewSessionBusy(busy: boolean): void {
  for (
    const id of [
      'rs-new-session-close',
      'rs-new-session-cancel',
      'rs-dir-home-btn',
      'rs-new-cwd-input',
      'rs-wt-toggle-cb',
      'rs-wt-branch-input',
      'rs-wt-base-input',
    ]
  ) {
    const el = $<HTMLButtonElement | HTMLInputElement>(id);
    if (el) el.disabled = busy;
  }
  const submitBtn = $('rs-new-session-form')?.querySelector<HTMLButtonElement>(
    'button[type="submit"]',
  );
  if (submitBtn) {
    submitBtn.disabled = busy;
    submitBtn.textContent = busy ? 'Creating worktree…' : submitLabelForMode();
  }
  const upBtn = $<HTMLButtonElement>('rs-dir-up-btn');
  if (upBtn) upBtn.disabled = busy || !state.dirListing?.parent_dir;
  for (const wrapId of ['rs-recent-cwds', 'rs-dir-list']) {
    $(wrapId)?.querySelectorAll<HTMLButtonElement>('button').forEach((b) => {
      b.disabled = busy;
    });
  }
}

function clearCreateBusy(): void {
  newSessionCreateBusy = false;
  activeCreateSeq = 0;
  setNewSessionBusy(false);
}

function bindNewSessionDialogGuards(): void {
  const dlg = $<HTMLDialogElement>('rs-new-session-dialog');
  if (!dlg || boundNewSessionDialogs.has(dlg)) return;
  boundNewSessionDialogs.add(dlg);
  dlg.addEventListener('cancel', (ev: Event) => {
    if (isWorktreeCreateBusy()) ev.preventDefault();
  });
  dlg.addEventListener('close', () => {
    newSessionOpenSeq += 1;
    if (activeCreateSeq !== 0 && !dlg.open) {
      newSessionCreateBusy = false;
      activeCreateSeq = 0;
    }
  });
}

function setNewSessionMode(mode: 'dir' | 'worktree'): void {
  if (isWorktreeCreateBusy()) return;
  newSessionMode = mode;
  const isWorktree = mode === 'worktree';
  const cb = $<HTMLInputElement>('rs-wt-toggle-cb');
  if (cb) cb.checked = isWorktree;
  $('rs-worktree-section')?.classList.toggle('is-open', isWorktree);
  const panel = $('rs-worktree-panel');
  if (panel) panel.hidden = !isWorktree;
  const submitBtn = $('rs-new-session-form')?.querySelector<HTMLButtonElement>(
    'button[type="submit"]',
  );
  if (submitBtn) submitBtn.textContent = submitLabelForMode();
  setCreateError();
  if (isWorktree) {
    void probeRepoBaseForDialog($<HTMLInputElement>('rs-new-cwd-input')?.value || state.cwd);
  }
}

async function probeRepoBaseForDialog(rawCwd: string): Promise<void> {
  const note = $('rs-wt-repo-note');
  const baseInp = $<HTMLInputElement>('rs-wt-base-input');
  const seq = ++inspectRepoSeq;
  const cwd = rawCwd.trim();
  if (!cwd) return;
  try {
    const info = await apiGet<WorktreeListResponse>(
      `/workspace/worktrees?cwd=${encodeURIComponent(cwd)}`,
    );
    if (seq !== inspectRepoSeq) return;
    if (info.is_repo) {
      const nextDefault = (info.default_base_ref || '').trim();
      if (baseInp && (!baseInp.value.trim() || baseInp.value.trim() === lastAutoBaseRef)) {
        baseInp.value = nextDefault;
        lastAutoBaseRef = nextDefault;
      }
      if (note) {
        const ref = info.default_base_ref || 'HEAD';
        note.textContent = `Creates an isolated worktree off ${ref} under .redstart-worktrees/`;
        note.classList.remove('is-warn');
      }
    } else {
      if (baseInp && baseInp.value.trim() === lastAutoBaseRef) resetAutoBaseRef();
      if (note) {
        note.textContent = 'Selected folder is not a Git repository.';
        note.classList.add('is-warn');
      }
    }
  } catch { /* ignore transient probe errors */ }
}

function prepareNewSessionDialog(mode: 'dir' | 'worktree', openModal = false): boolean {
  if (isWorktreeCreateBusy()) return false;
  newSessionOpenSeq += 1;
  newSessionCreateBusy = false;
  activeCreateSeq = 0;
  if (openModal) appHooks.openNewSessionDialog();
  bindNewSessionDialogGuards();
  resetAutoBaseRef();
  setNewSessionMode(mode);
  setNewSessionBusy(false);
  return true;
}

export function openNewWorktreeDialog(): void {
  if (!prepareNewSessionDialog('worktree', true)) return;
  const branchInp = $<HTMLInputElement>('rs-wt-branch-input');
  if (branchInp) {
    branchInp.value = '';
    branchInp.focus();
  }
}

export async function handleNewSessionFormSubmit(
  cwd: string,
  closeDialog: () => void,
  targetAgentId?: string | null,
): Promise<boolean> {
  if (isWorktreeCreateBusy()) return true;
  if (newSessionMode !== 'worktree') return false;
  bindNewSessionDialogGuards();
  const seq = newSessionOpenSeq;
  activeCreateSeq = seq;
  newSessionCreateBusy = true;
  const branch = $<HTMLInputElement>('rs-wt-branch-input')?.value.trim() || '';
  const baseRef = $<HTMLInputElement>('rs-wt-base-input')?.value.trim() || '';
  setCreateError();
  setNewSessionBusy(true);
  try {
    const wt = await createWorktreeAndStartSession(cwd, branch, baseRef, targetAgentId);
    if (seq === newSessionOpenSeq) {
      clearCreateBusy();
      closeDialog();
      getShellEl()?.classList.remove('show-mobile-sidebar');
    }
    showTransientNotice(`Started worktree session on ${wt.branch || wt.head_sha}`, 3500);
  } catch (err) {
    const msg = getErrorMessage(err, 'Failed to create worktree');
    if (seq === newSessionOpenSeq) {
      clearCreateBusy();
      setCreateError(msg);
    } else {
      showTransientNotice(msg, 4500);
    }
  } finally {
    if (activeCreateSeq === seq) clearCreateBusy();
  }
  return true;
}

export function openWorktreeCleanupForSession(sessionId: string, cwd?: string | null): void {
  const sRec = state.sessions.find((x) => x.sessionId === sessionId);
  const wt = getWorktreeForCwd(cwd || sRec?.cwd || state.meta[sessionId]?.cwd);
  if (wt) openWorktreeCleanupDialog(wt, sessionId);
}

export function openWorktreeCleanupDialog(
  wt: WorktreeInfo,
  sessionId?: string | null,
): void {
  openWorktreeCleanupModal(wt, sessionId, cleanupWorktreeSession);
}

export function initWorktreesUi(): void {
  if (uiInitialized || typeof document === 'undefined') return;
  uiInitialized = true;
  bindNewSessionDialogGuards();

  // Mount optional collapsible Git Worktree section inside #rs-new-session-form
  const form = $('rs-new-session-form');
  if (form && !$('rs-worktree-section')) {
    const section = Object.assign(document.createElement('div'), {
      id: 'rs-worktree-section',
      className: 'rs-wt-section',
      innerHTML: `<label class="rs-wt-toggle-row" for="rs-wt-toggle-cb">` +
        `<input type="checkbox" id="rs-wt-toggle-cb">` +
        `<span class="rs-wt-toggle-label">${lucideSvg('gitBranch', 14)}` +
        `<span>Create isolated Git worktree</span></span>` +
        `<span class="rs-muted rs-wt-toggle-hint">Optional</span>` +
        `</label>` +
        `<div id="rs-worktree-panel" class="rs-worktree-panel" hidden>` +
        `<div class="rs-wt-fields">` +
        `<label style="margin:0;flex:2;">Branch name <span class="rs-muted">(optional)</span>` +
        `<input type="text" id="rs-wt-branch-input" class="rs-mono" placeholder="feat/my-task (auto if blank)" autocomplete="off"></label>` +
        `<label style="margin:0;flex:1;">Base ref` +
        `<input type="text" id="rs-wt-base-input" class="rs-mono" placeholder="main" autocomplete="off"></label>` +
        `</div>` +
        `<div id="rs-wt-repo-note" class="rs-wt-repo-note rs-muted">Creates an isolated worktree off main under .redstart-worktrees/</div>` +
        `<div id="rs-wt-create-err" class="rs-wt-err" hidden></div>` +
        `</div>`,
    });

    const footer = form.querySelector('footer');
    if (footer) form.insertBefore(section, footer);
    else form.appendChild(section);

    const toggleCb = $<HTMLInputElement>('rs-wt-toggle-cb');
    toggleCb?.addEventListener('change', () => {
      setNewSessionMode(toggleCb.checked ? 'worktree' : 'dir');
      if (toggleCb.checked) $<HTMLInputElement>('rs-wt-branch-input')?.focus();
    });

    $('rs-new-session-btn')?.addEventListener('click', () => {
      prepareNewSessionDialog('dir');
    });
    const cwdInp = $<HTMLInputElement>('rs-new-cwd-input');
    const triggerProbe = (): void => {
      if (newSessionMode === 'worktree' && cwdInp) void probeRepoBaseForDialog(cwdInp.value);
    };
    cwdInp?.addEventListener('change', triggerProbe);
    cwdInp?.addEventListener('input', () => {
      if (newSessionMode !== 'worktree') return;
      if (cwdProbeTimer !== null) clearTimeout(cwdProbeTimer);
      cwdProbeTimer = setTimeout(triggerProbe, 180);
    });
  }

  void refreshWorktrees();
}
