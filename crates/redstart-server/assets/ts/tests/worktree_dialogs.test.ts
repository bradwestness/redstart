/// <reference lib="deno.ns" />
import { appHooks } from '@rs/state';
import {
  type CleanupWorktreeResponse,
  getNewSessionMode,
  handleNewSessionFormSubmit,
  initWorktreesUi,
  isWorktreeCleanupBusy,
  isWorktreeCreateBusy,
  openNewWorktreeDialog,
  openWorktreeCleanupDialog,
  resetWorktreesForTest,
  type WorktreeInfo,
} from '@rs/worktrees';
import { assert, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

function sampleWorktree(overrides: Partial<WorktreeInfo> = {}): WorktreeInfo {
  return {
    path: '/repos/.redstart-worktrees/demo/feat-auth',
    main_repo_path: '/repos/demo',
    branch: 'feat/auth',
    head_sha: 'abc1234',
    is_main: false,
    is_managed: true,
    is_dirty: false,
    is_merged: true,
    base_ref: 'main',
    ahead: 0,
    behind: 0,
    locked: false,
    prunable: false,
    ...overrides,
  };
}

Deno.test('worktrees: new-worktree dialog locks controls while in flight and ignores stale continuations', async () => {
  resetAllClientState();
  const origOpenNew = appHooks.openNewSessionDialog;
  const origStart = appHooks.startNewSession;
  const wt = sampleWorktree();

  const dlg = makeMockEl('dialog', 'rs-new-session-dialog');
  const closeBtn = makeMockEl('button', 'rs-new-session-close');
  const cancelBtn = makeMockEl('button', 'rs-new-session-cancel');
  const newBtn = makeMockEl('button', 'rs-new-session-btn');
  const headerWrap = makeMockEl('div');
  headerWrap.appendChild(newBtn);
  const form = makeMockEl('form', 'rs-new-session-form');
  const footer = makeMockEl('footer');
  const submitBtn = makeMockEl('button');
  submitBtn.setAttribute('type', 'submit');
  footer.append(cancelBtn, submitBtn);
  form.appendChild(footer);
  const cwdInp = makeMockEl('input', 'rs-new-cwd-input');
  cwdInp.value = '/repos/demo';
  const toggleCb = makeMockEl('input', 'rs-wt-toggle-cb');
  const branchInp = makeMockEl('input', 'rs-wt-branch-input');
  const baseInp = makeMockEl('input', 'rs-wt-base-input');
  const noteEl = makeMockEl('div', 'rs-wt-repo-note');
  const errEl = makeMockEl('div', 'rs-wt-create-err');
  dlg.appendChild(form);
  const doc = makeMockDocument({
    'rs-new-session-dialog': dlg,
    'rs-new-session-close': closeBtn,
    'rs-new-session-cancel': cancelBtn,
    'rs-new-session-btn': newBtn,
    'rs-new-session-form': form,
    'rs-new-cwd-input': cwdInp,
    'rs-wt-toggle-cb': toggleCb,
    'rs-wt-branch-input': branchInp,
    'rs-wt-base-input': baseInp,
    'rs-wt-repo-note': noteEl,
    'rs-wt-create-err': errEl,
  });
  doc.body.appendChild(dlg);

  await withBrowserEnv({ document: doc }, async () => {
    try {
      appHooks.openNewSessionDialog = () => {
        dlg.showModal();
      };
      appHooks.startNewSession = () => Promise.resolve('sess-wt');

      let resolveCreate!: (val: { worktree: WorktreeInfo }) => void;
      let createCalls = 0;
      await withApiClient({
        get: <T>() =>
          Promise.resolve({ is_repo: true, default_base_ref: 'main', worktrees: [] } as T),
        post: <T>(url: string) => {
          if (url === '/workspace/worktrees') {
            createCalls += 1;
            return new Promise((resolve) => {
              resolveCreate = resolve as (val: { worktree: WorktreeInfo }) => void;
            }) as Promise<T>;
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        initWorktreesUi();
        openNewWorktreeDialog();
        await flushAsync();
        assert(dlg.open, 'dialog is open');

        let closeCount = 0;
        const submitPromise = handleNewSessionFormSubmit('/repos/demo', () => {
          closeCount += 1;
          dlg.close();
          dlg.dispatchEvent({ type: 'close' });
        });

        assert(isWorktreeCreateBusy(), 'create busy flag set while in flight');
        assert(submitBtn.disabled, 'submit disabled while creating');
        assert(closeBtn.disabled, 'close disabled while creating');
        assert(cancelBtn.disabled, 'cancel disabled while creating');
        assert(cwdInp.disabled, 'cwd input disabled while creating');
        assert(branchInp.disabled, 'branch input disabled while creating');
        assert(baseInp.disabled, 'base input disabled while creating');

        // Escape cancel event is prevented while creating
        let cancelPrevented = false;
        dlg.dispatchEvent({
          type: 'cancel',
          preventDefault: () => {
            cancelPrevented = true;
          },
        });
        assert(cancelPrevented, 'Escape cancel event must be prevented while creating');

        // No separate header worktree button is injected; collapsible toggle is locked while creating
        assertStrictEqual(doc.getElementById('rs-new-worktree-btn'), null);
        assert(toggleCb.disabled === true, 'worktree toggle checkbox disabled while creating');
        toggleCb.checked = false;
        toggleCb.dispatchEvent({ type: 'change' });
        assertStrictEqual(getNewSessionMode(), 'worktree');

        // Duplicate submit while creating is ignored
        const dupConsumed = await handleNewSessionFormSubmit('/repos/demo', () => {
          closeCount += 1;
        });
        assert(dupConsumed, 'duplicate submit while busy must be consumed');
        assertStrictEqual(createCalls, 1);

        // Simulate programmatic close + reopen in Directory mode before stale create settles
        dlg.close();
        dlg.dispatchEvent({ type: 'close' });
        newBtn.dispatchEvent({ type: 'click' });
        dlg.showModal();
        assertStrictEqual(getNewSessionMode(), 'dir');
        assert(!submitBtn.disabled, 'reopened dialog submit must be enabled');
        assertStrictEqual(submitBtn.textContent, 'Start Session');

        // Resolve stale worktree creation: must NOT close reopened dialog or overwrite its label
        resolveCreate({ worktree: wt });
        await submitPromise;
        assertStrictEqual(closeCount, 0, 'stale create must not close reopened dialog');
        assert(dlg.open, 'reopened dialog remains open');
        assertStrictEqual(submitBtn.textContent, 'Start Session');
        assert(!submitBtn.disabled, 'reopened dialog submit remains enabled');
      });
    } finally {
      appHooks.openNewSessionDialog = origOpenNew;
      appHooks.startNewSession = origStart;
      resetWorktreesForTest();
    }
  });
});

Deno.test('worktrees: cleanup dialog blocks dismissal while busy and guards singleton re-entry', async () => {
  resetAllClientState();
  const wt1 = sampleWorktree({
    path: '/repos/.redstart-worktrees/demo/feat-one',
    branch: 'feat/one',
  });
  const wt2 = sampleWorktree({
    path: '/repos/.redstart-worktrees/demo/feat-two',
    branch: 'feat/two',
  });
  const origRender = appHooks.renderSessions;
  const doc = makeMockDocument({});

  await withBrowserEnv({ document: doc }, async () => {
    try {
      appHooks.renderSessions = () => {};
      let resolveFirst!: (val: CleanupWorktreeResponse) => void;
      await withApiClient({
        get: <T>() => Promise.resolve({ worktrees: [] } as T),
        post: <T>(url: string) => {
          if (url === '/workspace/worktrees/cleanup') {
            return new Promise<CleanupWorktreeResponse>((resolve) => {
              resolveFirst = resolve;
            }) as Promise<T>;
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        openWorktreeCleanupDialog(wt1, 'sess-1');
        const dlg = doc.getElementById('rs-worktree-cleanup-dialog');
        assert(dlg && dlg.open, 'cleanup dialog opened for wt1');

        const closeBtn = dlg.querySelector('#rs-wt-clean-close');
        const cancelBtn = dlg.querySelector('#rs-wt-clean-cancel');
        const confirmBtn = dlg.querySelector('#rs-wt-clean-confirm');
        const delChk = dlg.querySelector('#rs-wt-del-branch');
        assert(closeBtn && cancelBtn && confirmBtn && delChk, 'cleanup controls mounted');

        const confirmPromise = Promise.resolve(confirmBtn.onclick?.());
        assert(isWorktreeCleanupBusy(), 'cleanup busy while POST in flight');
        assert(closeBtn.disabled, 'close disabled while cleanup in flight');
        assert(cancelBtn.disabled, 'cancel disabled while cleanup in flight');
        assert(confirmBtn.disabled, 'confirm disabled while cleanup in flight');
        assert(delChk.disabled, 'checkbox disabled while cleanup in flight');

        // Close/cancel clicks and Escape are blocked while busy
        closeBtn.click();
        cancelBtn.click();
        assert(dlg.open, 'close/cancel must not dismiss dialog while cleanup is in flight');
        let cancelPrevented = false;
        dlg.dispatchEvent({
          type: 'cancel',
          preventDefault: () => {
            cancelPrevented = true;
          },
        });
        assert(cancelPrevented, 'Escape must be prevented while cleanup is in flight');

        // Re-opening for wt2 while busy & open is ignored
        openWorktreeCleanupDialog(wt2, 'sess-2');
        assertStrictEqual(
          dlg.querySelector('#rs-wt-clean-confirm'),
          confirmBtn,
          'busy open dialog must not be clobbered',
        );

        // Simulate programmatic close and opening wt2 while wt1's request is still pending
        dlg.close();
        dlg.dispatchEvent({ type: 'close' });
        openWorktreeCleanupDialog(wt2, 'sess-2');
        assert(dlg.open, 'second cleanup dialog opened for wt2');
        const confirmBtn2 = dlg.querySelector('#rs-wt-clean-confirm');
        assert(confirmBtn2 && confirmBtn2 !== confirmBtn, 'second dialog has fresh controls');

        // Resolve wt1's stale cleanup: must NOT close wt2's dialog
        resolveFirst({
          removed_path: wt1.path,
          main_repo_path: wt1.main_repo_path,
          deleted_branch: wt1.branch,
          pruned: true,
        });
        await confirmPromise;
        assert(dlg.open, 'stale cleanup resolution must not close second worktree dialog');
        assert(!confirmBtn2.disabled, 'second dialog confirm button remains enabled');
      });
    } finally {
      appHooks.renderSessions = origRender;
      resetWorktreesForTest();
    }
  });
});
