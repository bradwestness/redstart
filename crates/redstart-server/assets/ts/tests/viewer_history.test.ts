/// <reference lib="deno.ns" />
import { ensureInspectorPanels, switchInspectorTab } from '@rs/inspector';
import { state } from '@rs/state';
import { previewDiff, previewWorkspaceFile } from '@rs/viewer';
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
