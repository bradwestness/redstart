/// <reference lib="deno.ns" />
import { appHooks, state } from '@rs/state';
import {
  cleanupWorktreeSession,
  createWorktreeAndStartSession,
  formatWorktreeStatus,
  getWorktreeForCwd,
  normalizeWorktreePath,
  patchSessionWorktreeUi,
  refreshWorktrees,
  resetWorktreesForTest,
  setWorktreesForTest,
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

Deno.test('worktrees: path normalization, nested lookup, and status badge labels', () => {
  resetWorktreesForTest();
  const wt = sampleWorktree();
  setWorktreesForTest([wt]);

  assertStrictEqual(normalizeWorktreePath('/repos/demo///'), '/repos/demo');
  assertStrictEqual(
    getWorktreeForCwd('/repos/.redstart-worktrees/demo/feat-auth')?.branch,
    'feat/auth',
  );
  assertStrictEqual(
    getWorktreeForCwd('/repos/.redstart-worktrees/demo/feat-auth/src/lib')?.branch,
    'feat/auth',
  );
  assertStrictEqual(getWorktreeForCwd('/repos/demo'), null);

  assertStrictEqual(
    formatWorktreeStatus(sampleWorktree({ is_merged: true, is_dirty: false })).tone,
    'merged',
  );
  assertStrictEqual(formatWorktreeStatus(sampleWorktree({ is_dirty: true })).tone, 'dirty');
  assertStrictEqual(
    formatWorktreeStatus(sampleWorktree({ is_merged: false, ahead: 3 })).label,
    '+3',
  );
  resetWorktreesForTest();
});

Deno.test('worktrees: creates worktree session, tags drawer row, and cleans up safely', async () => {
  resetAllClientState();
  const wt = sampleWorktree();
  const startedCwds: string[] = [];
  const origStart = appHooks.startNewSession;
  const origRefreshInsp = appHooks.refreshInspector;
  const origRenderSessions = appHooks.renderSessions;
  let inspectorRefreshed = 0;

  const doc = makeMockDocument({});
  await withBrowserEnv({ document: doc }, async () => {
    try {
      appHooks.startNewSession = (cwd?: string | null) => {
        if (cwd) startedCwds.push(cwd);
        return Promise.resolve('sess-wt');
      };
      appHooks.refreshInspector = () => {
        inspectorRefreshed += 1;
        return Promise.resolve();
      };
      appHooks.renderSessions = () => {};

      let serverWorktrees: WorktreeInfo[] = [wt];
      await withApiClient({
        get: <T>(url: string) => {
          if (url.startsWith('/api/worktrees')) {
            return Promise.resolve({ worktrees: serverWorktrees.slice() } as T);
          }
          return Promise.resolve({} as T);
        },
        post: <T>(url: string) => {
          if (url === '/workspace/worktrees') {
            return Promise.resolve({ worktree: wt } as T);
          }
          if (url === '/workspace/worktrees/cleanup') {
            serverWorktrees = [];
            return Promise.resolve({
              removed_path: wt.path,
              main_repo_path: wt.main_repo_path,
              deleted_branch: wt.branch,
              pruned: true,
            } as T);
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        const created = await createWorktreeAndStartSession('/repos/demo', 'feat/auth', 'main');
        assertStrictEqual(created.path, wt.path);
        assertStrictEqual(startedCwds.length, 1);
        assertStrictEqual(startedCwds[0], wt.path);

        const refreshed = await refreshWorktrees(wt.path);
        assertStrictEqual(refreshed.length, 1);

        // Verify drawer row patching escapes branch and reveals cleanup button
        const row = document.createElement('div');
        const wtBadge = document.createElement('div');
        wtBadge.className = 'rs-session-wt';
        const cleanBtn = document.createElement('button');
        cleanBtn.dataset.action = 'cleanup-worktree';
        row.append(wtBadge, cleanBtn);
        patchSessionWorktreeUi(row, {
          sessionId: 'sess-wt',
          cwd: wt.path,
        });
        assert(!wtBadge.hidden, 'worktree badge shown for worktree session');
        assert(wtBadge.innerHTML.includes('feat/auth'), 'shows worktree branch name');
        assert(wtBadge.innerHTML.includes('Merged'), 'shows Merged status');
        assert(!cleanBtn.hidden, 'cleanup action shown for worktree session');

        // Cleanup switches active cwd back to main repo & archives session
        state.cwd = wt.path;
        await cleanupWorktreeSession(wt, {
          deleteBranch: true,
          force: false,
          archiveSessionId: 'sess-wt',
        });
        assertStrictEqual(state.cwd, '/repos/demo');
        assertStrictEqual(state.meta['sess-wt']?.archived, true);
        assertStrictEqual(getWorktreeForCwd(wt.path), null);
        assert(inspectorRefreshed > 0, 'inspector refreshed after switching back to main repo');
      });
    } finally {
      appHooks.startNewSession = origStart;
      appHooks.refreshInspector = origRefreshInsp;
      appHooks.renderSessions = origRenderSessions;
      resetWorktreesForTest();
    }
  });
});

Deno.test('worktrees: rolls back orphaned worktree if startNewSession returns null', async () => {
  resetAllClientState();
  const wt = sampleWorktree();
  const origStart = appHooks.startNewSession;
  const cleanupBodies: Array<Record<string, unknown>> = [];

  const doc = makeMockDocument({});
  await withBrowserEnv({ document: doc }, async () => {
    try {
      appHooks.startNewSession = () => Promise.resolve(null);
      await withApiClient({
        get: <T>() => Promise.resolve({ worktrees: [] } as T),
        post: <T>(url: string, body?: unknown) => {
          if (url === '/workspace/worktrees') {
            return Promise.resolve({ worktree: wt } as T);
          }
          if (url === '/workspace/worktrees/cleanup') {
            cleanupBodies.push((body ?? {}) as Record<string, unknown>);
            return Promise.resolve({
              removed_path: wt.path,
              main_repo_path: wt.main_repo_path,
              deleted_branch: wt.branch,
              pruned: true,
            } as T);
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        let threw = false;
        try {
          await createWorktreeAndStartSession('/repos/demo', 'feat/auth', 'main');
        } catch {
          threw = true;
        }
        assert(threw, 'must throw when startNewSession returns null');
        assertStrictEqual(cleanupBodies.length, 1);
        assertStrictEqual(cleanupBodies[0]?.path, wt.path);
        assertStrictEqual(cleanupBodies[0]?.main_repo_path, wt.main_repo_path);
        assertStrictEqual(getWorktreeForCwd(wt.path), null);
      });
    } finally {
      appHooks.startNewSession = origStart;
      resetWorktreesForTest();
    }
  });
});

Deno.test('worktrees: dialog probes repo base ref on change without sticking to stale repo ref', async () => {
  resetAllClientState();
  const origOpenNew = appHooks.openNewSessionDialog;
  const newBtn = makeMockEl('button', 'rs-new-session-btn');
  const headerWrap = makeMockEl('div');
  headerWrap.appendChild(newBtn);
  const form = makeMockEl('form', 'rs-new-session-form');
  const footer = makeMockEl('footer');
  const submitBtn = makeMockEl('button');
  submitBtn.setAttribute('type', 'submit');
  footer.appendChild(submitBtn);
  form.appendChild(footer);
  const cwdInp = makeMockEl('input', 'rs-new-cwd-input');
  cwdInp.value = '/repos/repo-a';
  const baseInp = makeMockEl('input', 'rs-wt-base-input');
  const branchInp = makeMockEl('input', 'rs-wt-branch-input');
  const noteEl = makeMockEl('div', 'rs-wt-repo-note');
  const errEl = makeMockEl('div', 'rs-wt-create-err');
  const doc = makeMockDocument({
    'rs-new-session-btn': newBtn,
    'rs-new-session-form': form,
    'rs-new-cwd-input': cwdInp,
    'rs-wt-base-input': baseInp,
    'rs-wt-branch-input': branchInp,
    'rs-wt-repo-note': noteEl,
    'rs-wt-create-err': errEl,
  });

  await withBrowserEnv({ document: doc }, async () => {
    try {
      const { initWorktreesUi, openNewWorktreeDialog } = await import('@rs/worktrees');
      appHooks.openNewSessionDialog = () => {};
      await withApiClient({
        get: <T>(url: string) => {
          if (url.includes('repo-a')) {
            return Promise.resolve({
              is_repo: true,
              main_repo_path: '/repos/repo-a',
              default_base_ref: 'main',
              worktrees: [],
            } as T);
          }
          if (url.includes('repo-b')) {
            return Promise.resolve({
              is_repo: true,
              main_repo_path: '/repos/repo-b',
              default_base_ref: 'develop',
              worktrees: [],
            } as T);
          }
          return Promise.resolve({ worktrees: [] } as T);
        },
      }, async () => {
        initWorktreesUi();
        openNewWorktreeDialog();
        await flushAsync();
        assertStrictEqual(baseInp.value, 'main');

        // Switching repo via change event updates auto-filled base ref from main -> develop
        cwdInp.value = '/repos/repo-b';
        cwdInp.dispatchEvent({ type: 'change' });
        await flushAsync();
        assertStrictEqual(baseInp.value, 'develop');

        // Manually customized base ref is preserved across repo probes
        baseInp.value = 'release/1.0';
        cwdInp.value = '/repos/repo-a';
        cwdInp.dispatchEvent({ type: 'change' });
        await flushAsync();
        assertStrictEqual(baseInp.value, 'release/1.0');
      });
    } finally {
      appHooks.openNewSessionDialog = origOpenNew;
      resetWorktreesForTest();
    }
  });
});
