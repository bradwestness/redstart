import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl } from './mock_dom.ts';
type MockEl = ReturnType<typeof makeMockEl>;
import { resetAllClientState, withApiClient, withBrowserEnv } from './test_env.ts';
import { apiGet, ApiHttpError, apiPost } from '@rs/api';
import type { ChangeFileItem } from '@rs/changes_panel';
import {
  enhanceGitActionsPanel,
  type GitActionResult,
  isSafeRemoteActionUrl,
  resetGitActionsStateForTest,
} from '@rs/git_actions';
import { type GitRepoMeta, isGitActionDialogOpen } from '@rs/git_actions_dialogs';
import { refreshInspector, resetInspectorForTest } from '@rs/inspector';
import { appHooks, state } from '@rs/state';

function makeBtn(dataset: Record<string, string>, attrs: Record<string, string>): MockEl {
  const btn = makeMockEl('button');
  for (const [k, v] of Object.entries(attrs)) btn.setAttribute(k, v);
  Object.assign(btn.dataset, dataset);
  return btn;
}

function clickOn(panel: MockEl, target: MockEl): void {
  panel.dispatchEvent({
    type: 'click',
    target,
    preventDefault() {},
    stopPropagation() {},
  });
}

function makeSampleItem(path: string, added = 5, removed = 1): ChangeFileItem {
  return {
    path,
    status: 'M',
    staged: false,
    indexStatus: null,
    worktreeStatus: 'M',
    added,
    removed,
    binary: false,
    oldPath: null,
    tooltip: `Modified: ${path}`,
  };
}

Deno.test('isSafeRemoteActionUrl allows https and loopback http while blocking unsafe URLs', () => {
  assert(isSafeRemoteActionUrl('https://github.com/acme/repo/pull/new/feat/x'));
  assert(isSafeRemoteActionUrl('https://gitlab.example.com/acme/repo/-/merge_requests/new'));
  assert(isSafeRemoteActionUrl('http://127.0.0.1:3000/acme/repo/compare/main...feat'));
  assert(isSafeRemoteActionUrl('http://localhost:8080/pr'));
  assert(!isSafeRemoteActionUrl('http://evil.example/pr'));
  assert(!isSafeRemoteActionUrl('javascript:alert(1)'));
  assert(!isSafeRemoteActionUrl('https://user:pass@github.com/acme/repo/pull/new/x'));
  assert(!isSafeRemoteActionUrl(''));
});

Deno.test('enhanceGitActionsPanel mounts actions bar on clean & dirty repos and handles stage + PR banner', async () => {
  resetAllClientState();
  resetGitActionsStateForTest();
  const origRefresh = appHooks.refreshInspector;
  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  const hdr = makeMockEl('div');
  hdr.className = 'rs-git-header rs-mono';
  hdr.dataset.gitIsRepo = '1';
  hdr.dataset.gitBranch = 'feat/quick';
  hdr.dataset.gitAhead = '2';
  hdr.dataset.gitBehind = '1';
  panel.appendChild(hdr);

  const stageBtn = makeBtn(
    { gitFileAction: 'stage', gitPath: 'src/main.rs' },
    { 'data-git-file-action': 'stage', 'data-git-path': 'src/main.rs' },
  );
  const fetchBtn = makeBtn({ gitAction: 'fetch' }, { 'data-git-action': 'fetch' });
  panel.appendChild(stageBtn);
  panel.appendChild(fetchBtn);

  const doc = makeMockDocument({ 'rs-inspector-panel-changes': panel });
  doc.body.appendChild(panel);
  state.cwd = '/repos/demo';

  const items: ChangeFileItem[] = [makeSampleItem('src/main.rs')];

  let refreshCount = 0;
  const posted: Array<{ path: string; body: unknown }> = [];

  await withBrowserEnv({ document: doc }, async () => {
    try {
      appHooks.refreshInspector = () => {
        refreshCount += 1;
      };
      await withApiClient({
        post: <T>(path: string, body: unknown) => {
          posted.push({ path, body });
          const res: GitActionResult = {
            ok: true,
            action: path.endsWith('/stage') ? 'stage' : 'sync:fetch',
            summary: path.endsWith('/stage') ? 'Staged src/main.rs.' : 'Fetched updates.',
            output: '',
            remote_urls: path.endsWith('/sync')
              ? [
                {
                  url: 'https://github.com/acme/repo/pull/new/feat/quick',
                  label: 'Create Pull Request',
                },
                { url: 'javascript:alert(1)', label: 'Bad' },
              ]
              : [],
          };
          return Promise.resolve(res as T);
        },
      }, async () => {
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/demo', items);
        const mount = panel.querySelector('.rs-git-actions-mount');
        assert(mount !== null, 'quick git actions bar mounted');
        assert(
          mount!.innerHTML.includes('Pull <span class="rs-mono">1</span>'),
          'pull button displays behind count',
        );
        assert(
          mount!.innerHTML.includes('Push <span class="rs-mono">2</span>'),
          'push button displays ahead count',
        );

        // Trigger stage click via delegated handler.
        clickOn(panel, stageBtn);
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(posted.length, 1);
        assertStrictEqual(posted[0]?.path, '/workspace/git/stage');
        assertStrictEqual(refreshCount, 1);

        // Trigger fetch click and confirm safe remote_urls rendered while unsafe scheme stripped.
        clickOn(panel, fetchBtn);
        await Promise.resolve();
        await Promise.resolve();
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/demo', []);
        const updatedMount = panel.querySelector('.rs-git-actions-mount');
        assert(updatedMount!.innerHTML.includes('Create Pull Request'), 'safe PR link rendered');
        assert(!updatedMount!.innerHTML.includes('javascript:alert'), 'unsafe URL filtered out');

        // Banner is scoped by cwd and does not bleed into another repo.
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/other', []);
        const otherMount = panel.querySelector('.rs-git-actions-mount');
        assert(!otherMount!.innerHTML.includes('Create Pull Request'), 'banner scoped to cwd');
      });
    } finally {
      appHooks.refreshInspector = origRefresh;
      resetGitActionsStateForTest();
    }
  });
});

function makeMeta(repoRoot: string): GitRepoMeta {
  return {
    is_repo: true,
    repo_root: repoRoot,
    branch: 'main',
    detached: false,
    upstream: 'origin/main',
    remotes: ['origin'],
    ahead: 1,
    behind: 0,
    branches: [{ name: 'main', is_current: true, upstream: 'origin/main', ahead: 1, behind: 0 }],
    stashes: [],
    staged_count: 0,
    unstaged_count: 1,
    untracked_count: 0,
  };
}

Deno.test('git_actions blocks stale cwd DOM clicks, cancels stale fetchRepoMeta, and closes modal on cwd switch', async () => {
  resetAllClientState();
  resetInspectorForTest();
  resetGitActionsStateForTest();

  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  const hdr = makeMockEl('div');
  hdr.className = 'rs-git-header rs-mono';
  hdr.dataset.gitIsRepo = '1';
  panel.appendChild(hdr);

  const stageBtn = makeBtn(
    { gitFileAction: 'stage', gitPath: 'README.md' },
    { 'data-git-file-action': 'stage' },
  );
  const discardBtn = makeBtn(
    { gitFileAction: 'discard', gitPath: 'README.md' },
    { 'data-git-file-action': 'discard' },
  );
  const pushBtn = makeBtn({ gitAction: 'push' }, { 'data-git-action': 'push' });
  const commitBtn = makeBtn({ gitAction: 'commit' }, { 'data-git-action': 'commit' });
  panel.appendChild(stageBtn);
  panel.appendChild(discardBtn);
  panel.appendChild(pushBtn);
  panel.appendChild(commitBtn);

  const inspectorBody = makeMockEl('div', 'rs-inspector-body');
  inspectorBody.appendChild(panel);
  const doc = makeMockDocument({
    'rs-inspector-body': inspectorBody,
    'rs-inspector-panel-changes': panel,
  });
  doc.body.appendChild(inspectorBody);

  state.cwd = '/repos/alpha';
  const posted: Array<{ path: string; body: unknown }> = [];
  let resolveMeta: ((meta: GitRepoMeta) => void) | null = null;
  let metaCalls = 0;

  await withBrowserEnv({ document: doc }, async () => {
    try {
      await withApiClient({
        get: <T>(path: string) => {
          if (path.startsWith('/workspace/git/meta')) {
            metaCalls += 1;
            return new Promise<T>((resolve) => {
              resolveMeta = (m) => resolve(m as T);
            });
          }
          return Promise.resolve({ files: [] } as T);
        },
        post: <T>(path: string, body: unknown) => {
          posted.push({ path, body });
          return Promise.resolve({ ok: true, action: 'stage', summary: 'ok', output: '' } as T);
        },
      }, async () => {
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/alpha', []);
        await refreshInspector();

        // 1. Start Push (pending fetchRepoMeta) and verify overlapping Commit/Push clicks are ignored.
        clickOn(panel, pushBtn);
        clickOn(panel, commitBtn);
        assertStrictEqual(
          metaCalls,
          1,
          'overlapping meta/commit actions blocked while meta in flight',
        );
        assert(!isGitActionDialogOpen(), 'commit dialog must not open while push meta is pending');

        // 2. Switch workspace to /repos/beta BEFORE fetchRepoMeta resolves; stale meta must NOT open modal.
        state.cwd = '/repos/beta';
        await refreshInspector();
        assert(resolveMeta !== null, 'meta resolver registered');
        resolveMeta!(makeMeta('/repos/alpha'));
        await Promise.resolve();
        await Promise.resolve();
        assert(
          !isGitActionDialogOpen(),
          'stale fetchRepoMeta must not open dialog over /repos/beta',
        );

        // 3. Stale /repos/alpha DOM click while state.cwd is /repos/beta must NOT post to /repos/beta.
        clickOn(panel, stageBtn);
        await Promise.resolve();
        assertStrictEqual(posted.length, 0, 'stale DOM click must not mutate switched workspace');

        // 4. Re-render for /repos/beta, open Discard dialog (shows repo path), then switch cwd -> dialog closes.
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/beta', []);
        clickOn(panel, discardBtn);
        assert(isGitActionDialogOpen(), 'discard confirm dialog opened for /repos/beta');
        const dlg = doc.getElementById('rs-git-action-dialog');
        assert(
          dlg !== null && dlg.innerHTML.includes('/repos/beta'),
          'discard modal displays target repo path',
        );

        state.cwd = '/repos/gamma';
        await refreshInspector();
        assert(
          !isGitActionDialogOpen(),
          'refreshInspector must close git action modal on cwd change',
        );
      });
    } finally {
      resetInspectorForTest();
      resetGitActionsStateForTest();
    }
  });
});

Deno.test('default apiPost and apiGet extract JSON server error details instead of raw HTTP status', async () => {
  resetAllClientState();
  const doc = makeMockDocument({});
  await withBrowserEnv({
    document: doc,
    fetch: (input: string | URL | Request): Promise<Response> => {
      const url = String(input);
      if (url.includes('/workspace/git/sync')) {
        return Promise.resolve(
          new Response(
            JSON.stringify({ error: 'Branch has diverged; fast-forward pull refused.' }),
            { status: 422, headers: { 'Content-Type': 'application/json' } },
          ),
        );
      }
      if (url.includes('/workspace/git/meta')) {
        return Promise.resolve(
          new Response(
            JSON.stringify({ error: 'Another Git action is already running for this repository.' }),
            { status: 409, headers: { 'Content-Type': 'application/json' } },
          ),
        );
      }
      return Promise.resolve(new Response('', { status: 500 }));
    },
  }, async () => {
    let postErr: unknown = null;
    try {
      await apiPost('/workspace/git/sync', { cwd: '/repos/demo', action: 'pull' });
    } catch (e) {
      postErr = e;
    }
    assert(postErr instanceof ApiHttpError, 'apiPost throws ApiHttpError');
    assertStrictEqual((postErr as ApiHttpError).status, 422);
    assertStrictEqual(
      (postErr as ApiHttpError).message,
      'Branch has diverged; fast-forward pull refused.',
    );

    let getErr: unknown = null;
    try {
      await apiGet('/workspace/git/meta?cwd=%2Frepos%2Fdemo');
    } catch (e) {
      getErr = e;
    }
    assert(getErr instanceof ApiHttpError, 'apiGet throws ApiHttpError');
    assertStrictEqual((getErr as ApiHttpError).status, 409);
    assertStrictEqual(
      (getErr as ApiHttpError).message,
      'Another Git action is already running for this repository.',
    );

    let emptyErr: unknown = null;
    try {
      await apiPost('/workspace/git/stage', { cwd: '/repos/demo' });
    } catch (e) {
      emptyErr = e;
    }
    assert(emptyErr instanceof ApiHttpError, 'empty 500 throws ApiHttpError');
    assertStrictEqual((emptyErr as ApiHttpError).status, 500);
    assertStrictEqual((emptyErr as ApiHttpError).message, '500');
  });
});

Deno.test('git_actions tracks in-flight locks and result banners per cwd without blocking other workspaces', async () => {
  resetAllClientState();
  resetInspectorForTest();
  resetGitActionsStateForTest();

  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  const hdr = makeMockEl('div');
  hdr.className = 'rs-git-header rs-mono';
  hdr.dataset.gitIsRepo = '1';
  panel.appendChild(hdr);

  const fetchBtn = makeBtn({ gitAction: 'fetch' }, { 'data-git-action': 'fetch' });
  const stageBtn = makeBtn(
    { gitFileAction: 'stage', gitPath: 'lib.rs' },
    { 'data-git-file-action': 'stage' },
  );
  const commitBtn = makeBtn({ gitAction: 'commit' }, { 'data-git-action': 'commit' });
  panel.appendChild(fetchBtn);
  panel.appendChild(stageBtn);
  panel.appendChild(commitBtn);

  const inspectorBody = makeMockEl('div', 'rs-inspector-body');
  inspectorBody.appendChild(panel);
  const doc = makeMockDocument({
    'rs-inspector-body': inspectorBody,
    'rs-inspector-panel-changes': panel,
  });
  doc.body.appendChild(inspectorBody);

  const sampleItems: ChangeFileItem[] = [makeSampleItem('lib.rs', 2, 0)];
  const posted: Array<{ path: string; body: Record<string, unknown> }> = [];
  let resolveAlphaFetch: ((res: GitActionResult) => void) | null = null;
  state.cwd = '/repos/alpha';

  await withBrowserEnv({ document: doc }, async () => {
    try {
      await withApiClient({
        get: <T>() => Promise.resolve({ files: [] } as T),
        post: <T>(path: string, body: unknown) => {
          const rec = (body || {}) as Record<string, unknown>;
          posted.push({ path, body: rec });
          if (path === '/workspace/git/sync' && rec.cwd === '/repos/alpha') {
            return new Promise<T>((resolve) => {
              resolveAlphaFetch = (res) => resolve(res as T);
            });
          }
          return Promise.resolve({
            ok: true,
            action: 'stage',
            summary: `Staged in ${String(rec.cwd)}`,
            output: '',
          } as T);
        },
      }, async () => {
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/alpha', sampleItems);
        await refreshInspector();

        // 1. Start a slow Fetch in /repos/alpha.
        clickOn(panel, fetchBtn);
        assert(resolveAlphaFetch !== null, 'alpha fetch started and is in flight');

        // 2. Switch to /repos/beta while /repos/alpha's fetch is still running.
        state.cwd = '/repos/beta';
        await refreshInspector();
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/beta', sampleItems);

        // 3. /repos/beta must NOT be locked out: Stage succeeds and sets /repos/beta's banner.
        clickOn(panel, stageBtn);
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(posted.length, 2, 'beta stage posted while alpha fetch is in flight');
        assertStrictEqual(posted[1]?.body.cwd, '/repos/beta');

        // 4. Dialog actions (Commit) in /repos/beta also remain responsive.
        clickOn(panel, commitBtn);
        assert(isGitActionDialogOpen(), 'commit dialog opens in /repos/beta while alpha is busy');

        // 5. Switch back to /repos/alpha while its fetch is STILL in flight: same-cwd actions stay blocked.
        state.cwd = '/repos/alpha';
        await refreshInspector();
        assert(!isGitActionDialogOpen(), 'beta commit dialog closed on switch back to alpha');
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/alpha', sampleItems);
        clickOn(panel, commitBtn);
        assert(!isGitActionDialogOpen(), 'alpha commit dialog blocked while alpha fetch in flight');
        clickOn(panel, stageBtn);
        await Promise.resolve();
        assertStrictEqual(posted.length, 2, 'alpha stage blocked while alpha fetch in flight');

        // 6. Switch back to /repos/beta, then resolve /repos/alpha's fetch: banners stay isolated per cwd.
        state.cwd = '/repos/beta';
        await refreshInspector();
        resolveAlphaFetch!({
          ok: true,
          action: 'sync:fetch',
          summary: 'Alpha fetched cleanly.',
          output: '',
          remote_urls: [{
            url: 'https://github.com/acme/alpha/pull/new/feat',
            label: 'Alpha PR',
          }],
        });
        await Promise.resolve();
        await Promise.resolve();

        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/beta', sampleItems);
        const betaMount = panel.querySelector('.rs-git-actions-mount');
        assert(
          betaMount!.innerHTML.includes('Staged in /repos/beta'),
          'beta banner preserved after alpha background action resolves',
        );
        assert(
          !betaMount!.innerHTML.includes('Alpha fetched cleanly.'),
          'alpha banner does not bleed into beta',
        );

        state.cwd = '/repos/alpha';
        await refreshInspector();
        enhanceGitActionsPanel(panel as unknown as HTMLElement, '/repos/alpha', sampleItems);
        const alphaMount = panel.querySelector('.rs-git-actions-mount');
        assert(
          alphaMount!.innerHTML.includes('Alpha fetched cleanly.') &&
            alphaMount!.innerHTML.includes('Alpha PR'),
          'alpha banner and PR link preserved for /repos/alpha',
        );
      });
    } finally {
      resetInspectorForTest();
      resetGitActionsStateForTest();
    }
  });
});
