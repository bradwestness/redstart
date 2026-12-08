/// <reference lib="deno.ns" />
import { formatViewerFileTitle } from '@rs/diff_review';
import { ensureInspectorPanels, switchInspectorTab } from '@rs/inspector';
import { state } from '@rs/state';
import { closeViewerDialog, previewCommit, previewDiff, previewWorkspaceFile } from '@rs/viewer';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('viewer File git history switches to history tab, unhides panel, and fetches filtered history', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shellEl = makeMockEl('div');
  shellEl.dataset.basePrefix = '';
  shellEl.dataset.defaultCwd = '/repo';

  const tabsEl = makeMockEl('div', 'rs-inspector-tabs');
  const tabChips: Record<string, ReturnType<typeof makeMockEl>> = {};
  for (const tab of ['changes', 'files', 'history', 'host']) {
    const chip = makeMockEl('button');
    chip.className = tab === 'changes' ? 'rs-chip active' : 'rs-chip';
    chip.dataset.tab = tab;
    tabsEl.appendChild(chip);
    tabChips[tab] = chip;
  }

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
  const viewerHistBtn = makeMockEl('button', 'rs-viewer-hist-btn');

  const mockDoc = makeMockDocument(
    {
      'rs-inspector-tabs': tabsEl,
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
      'rs-viewer-hist-btn': viewerHistBtn,
    },
    shellEl,
  );

  const ajaxCalls: Array<{ method: string; url: string; targetId: string }> = [];

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        htmx: {
          trigger: () => {},
          ajax: (method: string, url: string, opts: { target?: { id?: string } }) => {
            ajaxCalls.push({ method, url, targetId: opts.target?.id ?? '' });
            return Promise.resolve();
          },
        },
      },
      async () => {
        await withApiClient(
          {
            get: <T>(url: string) => {
              if (url.startsWith('/workspace/diff?')) {
                return Promise.resolve({ path: 'src/lib.rs', diff: '@@ -1 +1 @@\n-a\n+b\n' } as T);
              }
              return Promise.resolve({
                path: 'src/main.rs',
                content: 'fn main() {}\n',
                line_count: 1,
                is_binary: false,
                mime_type: 'text/plain',
                size_bytes: 13,
              } as T);
            },
          },
          async () => {
            state.cwd = '/repo';
            state.inspectorTab = 'changes';
            ensureInspectorPanels();
            assert.strictEqual(changesPanel.hidden, false);
            assert.strictEqual(historyPanel.hidden, true);

            // 1. Trigger File git history from previewDiff while on Changes tab.
            await previewDiff('src/lib.rs');
            assert.strictEqual(viewerDialog.open, true);
            viewerHistBtn.click();

            assert.strictEqual(viewerDialog.open, false);
            assert.strictEqual(state.inspectorTab, 'history');
            assert.strictEqual(state.historyPath, 'src/lib.rs');
            assert.strictEqual(historyPanel.hidden, false);
            assert.strictEqual(changesPanel.hidden, true);
            assert.strictEqual(tabChips.history?.classList.contains('active'), true);
            assert.strictEqual(tabChips.changes?.classList.contains('active'), false);
            assert.deepStrictEqual(ajaxCalls, [
              {
                method: 'GET',
                url: '/partials/git-history?cwd=%2Frepo&path=src%2Flib.rs',
                targetId: 'rs-inspector-panel-history',
              },
            ]);

            // 2. Trigger File git history from previewWorkspaceFile while on Files tab with collapsed inspector.
            ajaxCalls.length = 0;
            switchInspectorTab('files');
            shellEl.classList.add('hide-inspector');
            assert.strictEqual(filesPanel.hidden, false);
            assert.strictEqual(historyPanel.hidden, true);

            await previewWorkspaceFile('src/main.rs');
            assert.strictEqual(viewerDialog.open, true);
            viewerHistBtn.click();

            assert.strictEqual(viewerDialog.open, false);
            assert.strictEqual(shellEl.classList.contains('hide-inspector'), false);
            assert.strictEqual(state.inspectorTab, 'history');
            assert.strictEqual(state.historyPath, 'src/main.rs');
            assert.strictEqual(historyPanel.hidden, false);
            assert.strictEqual(filesPanel.hidden, true);
            assert.strictEqual(tabChips.history?.classList.contains('active'), true);
            assert.strictEqual(tabChips.files?.classList.contains('active'), false);
            assert.deepStrictEqual(ajaxCalls, [
              {
                method: 'GET',
                url: '/partials/git-history?cwd=%2Frepo&path=src%2Fmain.rs',
                targetId: 'rs-inspector-panel-history',
              },
            ]);
          },
        );
      },
    );
  } finally {
    resetAllClientState();
  }
});

Deno.test('viewer: closing or superseding an in-flight preview never reopens dialog or clobbers newer preview', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo-a' });
  const viewerDialog = makeMockEl('dialog', 'rs-viewer-dialog');
  const viewerTitle = makeMockEl('div', 'rs-viewer-title');
  const viewerSubtitle = makeMockEl('div', 'rs-viewer-subtitle');
  const viewerExtra = makeMockEl('div', 'rs-viewer-extra-actions');
  const viewerBody = makeMockEl('div', 'rs-viewer-body');
  const mockDoc = makeMockDocument({
    'rs-viewer-dialog': viewerDialog,
    'rs-viewer-title': viewerTitle,
    'rs-viewer-subtitle': viewerSubtitle,
    'rs-viewer-extra-actions': viewerExtra,
    'rs-viewer-body': viewerBody,
  });

  const pending = new Map<
    string,
    { resolve: (v: unknown) => void; reject: (err: unknown) => void }
  >();

  try {
    await withBrowserEnv({ document: mockDoc }, async () => {
      await withApiClient(
        {
          get: <T>(url: string) =>
            new Promise<T>((resolve, reject) => {
              pending.set(url, {
                resolve: (v) => resolve(v as T),
                reject,
              });
            }),
        },
        async () => {
          state.cwd = '/repo-a';

          // 1. Dismissing dialog while file fetch is in flight prevents both success and error
          // completions from calling showModal() and reopening the closed dialog.
          const pClosed = previewWorkspaceFile('slow.rs');
          assert.strictEqual(viewerDialog.open, true);
          closeViewerDialog();
          assert.strictEqual(viewerDialog.open, false);

          const slowUrl = '/workspace/file?cwd=%2Frepo-a&path=slow.rs';
          pending.get(slowUrl)?.resolve({
            path: 'slow.rs',
            content: 'fn stale() {}\n',
            line_count: 1,
            is_binary: false,
            mime_type: 'text/plain',
            size_bytes: 14,
          });
          await pClosed;
          assert.strictEqual(viewerDialog.open, false);
          assert.strictEqual(viewerBody.innerHTML, '');

          // Same for an error rejection after close (diff preview).
          const pErrClosed = previewDiff('broken.rs');
          assert.strictEqual(viewerDialog.open, true);
          closeViewerDialog();
          assert.strictEqual(viewerDialog.open, false);
          pending.get('/workspace/diff?cwd=%2Frepo-a&path=broken.rs')?.reject(new Error('500'));
          await pErrClosed;
          assert.strictEqual(viewerDialog.open, false);

          // 2. Slow preview A superseded by fast preview B: A resolving last must not overwrite B.
          const pSlowA = previewCommit('aaaaaaa');
          const pFastB = previewWorkspaceFile('fast.rs');
          pending.get('/workspace/file?cwd=%2Frepo-a&path=fast.rs')?.resolve({
            path: 'fast.rs',
            content: 'fn fresh() {}\n',
            line_count: 1,
            is_binary: false,
            mime_type: 'text/plain',
            size_bytes: 14,
          });
          await pFastB;
          assert.strictEqual(viewerTitle.textContent, 'fast.rs');

          pending.get('/workspace/commit?cwd=%2Frepo-a&hash=aaaaaaa')?.resolve({
            hash: 'aaaaaaa1234',
            short_hash: 'aaaaaaa',
            subject: 'Stale commit',
            author: 'Dev',
            author_email: 'dev@example.com',
            timestamp: 1,
            body: '',
            parents: [],
            files: [],
            diff: '',
          });
          await pSlowA;
          assert.strictEqual(viewerDialog.open, true);
          assert.strictEqual(viewerTitle.textContent, 'fast.rs');
        },
      );
    });
  } finally {
    resetAllClientState();
  }
});

Deno.test('viewer: previewDiff treats git rm --cached (D + ??) as present on disk, and D-only as deleted', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const viewerDialog = makeMockEl('dialog', 'rs-viewer-dialog');
  const viewerTitle = makeMockEl('div', 'rs-viewer-title');
  const viewerSubtitle = makeMockEl('div', 'rs-viewer-subtitle');
  const viewerExtra = makeMockEl('div', 'rs-viewer-extra-actions');
  const viewerBody = makeMockEl('div', 'rs-viewer-body');
  const mockDoc = makeMockDocument({
    'rs-viewer-dialog': viewerDialog,
    'rs-viewer-title': viewerTitle,
    'rs-viewer-subtitle': viewerSubtitle,
    'rs-viewer-extra-actions': viewerExtra,
    'rs-viewer-body': viewerBody,
  });

  try {
    await withBrowserEnv({ document: mockDoc }, async () => {
      await withApiClient(
        {
          get: <T>() =>
            Promise.resolve({
              path: 'config.env',
              diff: '@@ -1 +0,0 @@\n-SECRET=1\n',
            } as T),
        },
        async () => {
          state.cwd = '/repo';
          state.gitStatus = {
            is_repo: true,
            files: [
              { path: 'config.env', status: 'D' },
              { path: 'config.env', status: '??' },
              { path: 'gone.txt', status: 'D' },
            ],
          };

          await previewDiff('config.env');
          assert.strictEqual(
            viewerExtra.innerHTML.includes('id="rs-viewer-open-file"'),
            true,
            'expected View full file button when D and ?? coexist for config.env',
          );
          assert.strictEqual(
            viewerExtra.innerHTML.includes('class="rs-toolbar-ask-btn"'),
            true,
            'expected soft-tinted Ask toolbar button',
          );
          assert.strictEqual(
            viewerExtra.innerHTML.includes('class="rs-toolbar-sep"'),
            true,
            'expected hairline toolbar group separators',
          );

          const nested = formatViewerFileTitle(
            'android/app/src/main/RedstartViewModel.kt',
            'Working tree diff',
          );
          assert.strictEqual(nested.title, 'RedstartViewModel.kt');
          assert.strictEqual(
            nested.subtitle,
            'android/app/src/main · Working tree diff',
          );

          await previewDiff('gone.txt');
          assert.strictEqual(
            viewerExtra.innerHTML.includes('id="rs-viewer-open-file"'),
            false,
            'expected View full file button hidden when only D exists for gone.txt',
          );
        },
      );
    });
  } finally {
    resetAllClientState();
  }
});
