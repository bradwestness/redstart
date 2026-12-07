/// <reference lib="deno.ns" />
import { enhanceChangesPanel, resetChangesPanelState } from '@rs/changes_panel';
import { renderAllChangesReviewHtml } from '@rs/diff_review';
import { renderCommitDetailHtml } from '@rs/diff_table';
import {
  ensureInspectorPanels,
  refreshInspector,
  renderFilesPanel,
  syncGitStatusFromChangesDom,
} from '@rs/inspector';
import { state } from '@rs/state';
import {
  closeViewerDialog,
  openViewerDialog,
  previewAllChanges,
  previewCommit,
  previewDiff,
  previewWorkspaceFile,
} from '@rs/viewer';
import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('diff_review & diff_table: file-jump pills map by parsed path instead of files array index', () => {
  const diff = [
    'diff --git a/z_mod.rs b/z_mod.rs',
    'index 111..222 100644',
    '--- a/z_mod.rs',
    '+++ b/z_mod.rs',
    '@@ -1 +1 @@',
    '-old',
    '+new',
    'diff --git a/a_new.rs b/a_new.rs',
    'new file mode 100644',
    '--- /dev/null',
    '+++ b/a_new.rs',
    '@@ -0,0 +1 @@',
    '+hello',
  ].join('\n');

  const files = [
    { path: 'a_new.rs', status: 'A', added: 1, removed: 0, binary: false },
    { path: 'm_truncated.rs', status: 'M', added: 4, removed: 2, binary: false },
    { path: 'z_mod.rs', status: 'M', added: 1, removed: 1, binary: false },
  ];

  const allHtml = renderAllChangesReviewHtml(
    { mode: 'working', base_ref: 'HEAD', head_ref: 'main', files, diff, truncated: true },
    'review:/repo:working',
  );
  assert(allHtml.includes('class="rs-file-pill" data-file-idx="1" title="a_new.rs"'));
  assert(allHtml.includes('class="rs-file-pill" data-file-idx="0" title="z_mod.rs"'));
  assert(allHtml.includes('class="rs-file-pill" disabled title="m_truncated.rs"'));

  const commitHtml = renderCommitDetailHtml(
    { hash: 'abc1234', short_hash: 'abc1234', subject: 'Test', author: 'A', files, diff },
    'abc1234',
  );
  assert(commitHtml.includes('class="rs-file-pill" data-file-idx="1" title="a_new.rs"'));
  assert(commitHtml.includes('class="rs-file-pill" data-file-idx="0" title="z_mod.rs"'));
  assert(commitHtml.includes('class="rs-file-pill" disabled title="m_truncated.rs"'));
});

function buildViewerTestEnv(cwd = '/repo-a') {
  resetAllClientState({ basePrefix: '', defaultCwd: cwd });
  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = cwd;

  const inspectorBody = makeMockEl('div', 'rs-inspector-body');
  const changesPanel = makeMockEl('div', 'rs-inspector-panel-changes');
  changesPanel.className = 'rs-inspector-panel';
  changesPanel.dataset.panel = 'changes';
  const filesPanel = makeMockEl('div', 'rs-inspector-panel-files');
  filesPanel.className = 'rs-inspector-panel';
  filesPanel.dataset.panel = 'files';
  const historyPanel = makeMockEl('div', 'rs-inspector-panel-history');
  historyPanel.className = 'rs-inspector-panel';
  historyPanel.dataset.panel = 'history';
  const hostPanel = makeMockEl('div', 'rs-inspector-panel-host');
  hostPanel.className = 'rs-inspector-panel';
  hostPanel.dataset.panel = 'host';
  inspectorBody.append(changesPanel, filesPanel, historyPanel, hostPanel);

  const viewerDialog = makeMockEl('dialog', 'rs-viewer-dialog');
  const viewerTitle = makeMockEl('div', 'rs-viewer-title');
  const viewerSubtitle = makeMockEl('div', 'rs-viewer-subtitle');
  const viewerExtra = makeMockEl('div', 'rs-viewer-extra-actions');
  const viewerBody = makeMockEl('div', 'rs-viewer-body');

  const mockDoc = makeMockDocument(
    {
      'rs-inspector-body': inspectorBody,
      'rs-inspector-panel-changes': changesPanel,
      'rs-inspector-panel-files': filesPanel,
      'rs-inspector-panel-history': historyPanel,
      'rs-inspector-panel-host': hostPanel,
      'rs-viewer-dialog': viewerDialog,
      'rs-viewer-title': viewerTitle,
      'rs-viewer-subtitle': viewerSubtitle,
      'rs-viewer-extra-actions': viewerExtra,
      'rs-viewer-body': viewerBody,
    },
    shellEl,
  );
  return {
    mockDoc,
    inspectorBody,
    changesPanel,
    filesPanel,
    viewerDialog,
    viewerTitle,
    viewerBody,
  };
}

Deno.test('viewer & diff_review: clears activeDiffNav on full-file/openViewerDialog and guards IME/contentEditable/cwd', async () => {
  const env = buildViewerTestEnv('/repo-a');
  const fetchedUrls: string[] = [];

  try {
    await withBrowserEnv({ document: env.mockDoc }, async () => {
      await withApiClient(
        {
          get: <T>(url: string) => {
            fetchedUrls.push(url);
            if (url.startsWith('/workspace/diff?')) {
              return Promise.resolve({ path: 'a.rs', diff: '@@ -1 +1 @@\n-x\n+y\n' } as T);
            }
            return Promise.resolve({
              path: 'a.rs',
              content: 'fn main() {}\n',
              line_count: 1,
              is_binary: false,
              mime_type: 'text/plain',
              size_bytes: 13,
            } as T);
          },
        },
        async () => {
          state.cwd = '/repo-a';
          state.gitStatus = {
            is_repo: true,
            files: [{ path: 'a.rs', status: 'M' }, { path: 'b.rs', status: 'M' }],
          };

          await previewDiff('a.rs');
          assertStrictEqual(env.viewerDialog.open, true);
          assertStrictEqual(fetchedUrls.length, 1);

          // IME composing and contentEditable elements must NOT trigger diff cycling.
          env.mockDoc.dispatchEvent({
            type: 'keydown',
            key: 'j',
            isComposing: true,
            preventDefault: () => {},
          });
          assertStrictEqual(fetchedUrls.length, 1);

          const editable = makeMockEl('div');
          editable.isContentEditable = true;
          env.mockDoc.activeElement = editable;
          env.mockDoc.dispatchEvent({
            type: 'keydown',
            key: 'j',
            isComposing: false,
            preventDefault: () => {},
          });
          assertStrictEqual(fetchedUrls.length, 1);
          env.mockDoc.activeElement = null;

          // Switching from single-file diff to full-file view must clear activeDiffNav.
          await previewWorkspaceFile('a.rs');
          assertStrictEqual(env.viewerDialog.open, true);
          const countAfterFullFile = fetchedUrls.length;
          env.mockDoc.dispatchEvent({
            type: 'keydown',
            key: 'j',
            isComposing: false,
            preventDefault: () => {},
          });
          assertStrictEqual(fetchedUrls.length, countAfterFullFile);

          // Replacing dialog via openViewerDialog (e.g. error/media) must clear activeDiffNav.
          await previewDiff('a.rs');
          openViewerDialog({ title: 'Image', bodyHtml: '<img/>' });
          const countAfterModalReplace = fetchedUrls.length;
          env.mockDoc.dispatchEvent({
            type: 'keydown',
            key: ']',
            isComposing: false,
            preventDefault: () => {},
          });
          assertStrictEqual(fetchedUrls.length, countAfterModalReplace);

          // Changing cwd must cause keydown to ignore and clear stale nav.
          await previewDiff('a.rs');
          state.cwd = '/repo-b';
          const countAfterCwdSwitch = fetchedUrls.length;
          env.mockDoc.dispatchEvent({
            type: 'keydown',
            key: 'j',
            isComposing: false,
            preventDefault: () => {},
          });
          assertStrictEqual(fetchedUrls.length, countAfterCwdSwitch);
        },
      );
    });
  } finally {
    closeViewerDialog();
    resetAllClientState();
  }
});

Deno.test('viewer & diff_review: in-flight fetches abort across cwd switches and refreshInspector closes viewer', async () => {
  const env = buildViewerTestEnv('/repo-a');
  let resolveDiff!: (v: unknown) => void;
  let resolveAll!: (v: unknown) => void;
  let resolveCommit!: (v: unknown) => void;
  let resolveFile!: (v: unknown) => void;

  try {
    await withBrowserEnv(
      {
        document: env.mockDoc,
        htmx: { trigger: () => {}, ajax: () => Promise.resolve() },
      },
      async () => {
        await withApiClient(
          {
            get: <T>(url: string) => {
              if (url.startsWith('/workspace/diff-all?')) {
                return new Promise<T>((r) => (resolveAll = r as (v: unknown) => void));
              }
              if (url.startsWith('/workspace/diff?')) {
                return new Promise<T>((r) => (resolveDiff = r as (v: unknown) => void));
              }
              if (url.startsWith('/workspace/commit?')) {
                return new Promise<T>((r) => (resolveCommit = r as (v: unknown) => void));
              }
              if (url.startsWith('/workspace/file?')) {
                return new Promise<T>((r) => (resolveFile = r as (v: unknown) => void));
              }
              return Promise.resolve({ files: [] } as T);
            },
          },
          async () => {
            state.cwd = '/repo-a';
            await refreshInspector();

            const pDiff = previewDiff('stale.rs');
            state.cwd = '/repo-b';
            resolveDiff({ path: 'stale.rs', diff: '@@ -1 +1 @@\n-old\n+stale-from-a\n' });
            await pDiff;
            assert(!env.viewerBody.innerHTML.includes('stale-from-a'));

            state.cwd = '/repo-a';
            const pAll = previewAllChanges('working');
            state.cwd = '/repo-b';
            resolveAll({
              mode: 'working',
              files: [{ path: 'stale.rs', status: 'M', added: 1, removed: 0 }],
              diff: 'diff --git a/stale.rs b/stale.rs\n@@ -1 +1 @@\n+from-repo-a\n',
            });
            await pAll;
            assert(!env.viewerBody.innerHTML.includes('from-repo-a'));

            state.cwd = '/repo-a';
            const pCommit = previewCommit('deadbeef');
            state.cwd = '/repo-b';
            resolveCommit({ hash: 'deadbeef', subject: 'Stale commit A', diff: '' });
            await pCommit;
            assert(!env.viewerTitle.textContent.includes('Stale commit A'));

            state.cwd = '/repo-a';
            const pFile = previewWorkspaceFile('a.txt');
            state.cwd = '/repo-b';
            resolveFile({
              path: 'a.txt',
              content: 'LEAKED_CONTENT',
              line_count: 1,
              is_binary: false,
              mime_type: 'text/plain',
              size_bytes: 14,
            });
            await pFile;
            assert(!env.viewerBody.innerHTML.includes('LEAKED_CONTENT'));

            state.cwd = '/repo-a';
            await refreshInspector();
            openViewerDialog({ title: 'Open in A', bodyHtml: '<p>A</p>' });
            assertStrictEqual(env.viewerDialog.open, true);
            state.cwd = '/repo-b';
            await refreshInspector();
            assertStrictEqual(env.viewerDialog.open, false);
          },
        );
      },
    );
  } finally {
    closeViewerDialog();
    resetAllClientState();
  }
});

function populateMockChangesDom(panel: MockElement, paths: string[]): void {
  panel.children = [];
  const list = makeMockEl('div');
  list.className = 'rs-file-list';
  for (const p of paths) {
    const row = makeMockEl('div');
    row.className = 'rs-file-row';
    row.dataset.previewDiff = p;
    row.dataset.gitStatus = 'M';
    row.dataset.gitStaged = '0';
    row.dataset.gitWorktreeStatus = 'M';
    list.appendChild(row);
  }
  panel.appendChild(list);
}

Deno.test('changes_panel & inspector: resets filter on cwd switch, preserves focus across same-cwd swaps, and respects typingInFiles', async () => {
  const env = buildViewerTestEnv('/repo-a');

  try {
    await withBrowserEnv(
      {
        document: env.mockDoc,
        htmx: { trigger: () => {}, ajax: () => Promise.resolve() },
      },
      () => {
        state.cwd = '/repo-a';
        ensureInspectorPanels();

        populateMockChangesDom(env.changesPanel, ['Cargo.toml', 'src/main.rs']);
        enhanceChangesPanel(env.changesPanel as unknown as HTMLElement, '/repo-a');
        const inputA = env.changesPanel.querySelector('input');
        assert(inputA !== null);
        inputA.value = 'Cargo';
        inputA.oninput?.();
        inputA.selectionStart = 5;
        inputA.selectionEnd = 5;
        env.mockDoc.activeElement = inputA;

        // Background HTMX swap for SAME cwd preserves focus and selection cursor.
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeSwap',
          detail: { target: env.changesPanel, shouldSwap: true },
          preventDefault: () => {},
        });
        populateMockChangesDom(env.changesPanel, ['Cargo.toml', 'src/main.rs']);
        env.inspectorBody.dispatchEvent({
          type: 'htmx:afterSwap',
          detail: { target: env.changesPanel },
        });
        const inputAfterSameCwd = env.changesPanel.querySelector('input');
        assert(inputAfterSameCwd !== null);
        assertStrictEqual(inputAfterSameCwd.value, 'Cargo');
        assertStrictEqual(inputAfterSameCwd.focused, true);
        assertStrictEqual(inputAfterSameCwd.selectionStart, 5);
        assertStrictEqual(inputAfterSameCwd.selectionEnd, 5);

        // Switching to /repo-b resets stale filter query and does NOT steal focus.
        env.mockDoc.activeElement = inputAfterSameCwd;
        state.cwd = '/repo-b';
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeSwap',
          detail: { target: env.changesPanel, shouldSwap: true },
          preventDefault: () => {},
        });
        populateMockChangesDom(env.changesPanel, ['App.kt']);
        env.inspectorBody.dispatchEvent({
          type: 'htmx:afterSwap',
          detail: { target: env.changesPanel },
        });
        const inputB = env.changesPanel.querySelector('input');
        assert(inputB !== null);
        assertStrictEqual(inputB.value, '');
        assertStrictEqual(inputB.focused, false);

        // syncGitStatusFromChangesDom must NOT re-render Files panel while typing in Files filter.
        state.inspectorTab = 'files';
        state.wsFiles = ['App.kt', 'README.md'];
        renderFilesPanel(env.filesPanel as unknown as HTMLElement);
        const filesInput = env.filesPanel.querySelector('input');
        assert(filesInput !== null);
        env.mockDoc.activeElement = filesInput;
        populateMockChangesDom(env.changesPanel, ['App.kt', 'NewFile.kt']);
        syncGitStatusFromChangesDom(env.changesPanel as unknown as HTMLElement);
        assertStrictEqual(env.filesPanel.querySelector('input'), filesInput);
      },
    );
  } finally {
    resetChangesPanelState();
    resetAllClientState();
  }
});
