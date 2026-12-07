/// <reference lib="deno.ns" />
import { resetChangesPanelState } from '@rs/changes_panel';
import { ensureInspectorPanels, refreshInspector } from '@rs/inspector';
import { state } from '@rs/state';
import { closeViewerDialog, previewDiff } from '@rs/viewer';
import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

function buildInspectorTestEnv(cwd = '/repo-a') {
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
    historyPanel,
    viewerExtra,
  };
}

function populateMockChangesDom(
  panel: MockElement,
  entries: Array<{ path: string; status: string }>,
): void {
  panel.children = [];
  const list = makeMockEl('div');
  list.className = 'rs-file-list';
  for (const e of entries) {
    const row = makeMockEl('div');
    row.className = 'rs-file-row';
    row.dataset.previewDiff = e.path;
    row.dataset.gitStatus = e.status;
    row.dataset.gitStaged = '0';
    row.dataset.gitWorktreeStatus = e.status;
    list.appendChild(row);
  }
  panel.appendChild(list);
}

Deno.test('inspector: HTMX beforeSwap and afterSwap reject stale-cwd changes/history XHRs even with matching seq', async () => {
  const env = buildInspectorTestEnv('/repo-a');
  try {
    await withBrowserEnv(
      {
        document: env.mockDoc,
        htmx: { trigger: () => {}, ajax: () => Promise.resolve() },
      },
      () => {
        state.cwd = '/repo-a';
        state.gitStatus = null;
        ensureInspectorPanels();

        // Simulate in-flight changes and history requests started under /repo-a.
        const changesXhr: Record<string, unknown> = {};
        const historyXhr: Record<string, unknown> = {};
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeRequest',
          detail: { target: env.changesPanel, xhr: changesXhr },
        });
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeRequest',
          detail: { target: env.historyPanel, xhr: historyXhr },
        });
        assertStrictEqual(changesXhr._rsPanelCwd, '/repo-a');
        assertStrictEqual(historyXhr._rsPanelCwd, '/repo-a');

        // Session switch updates state.cwd immediately BEFORE refreshInspector() runs.
        state.cwd = '/repo-b';

        // Late /repo-a changes response arrives with still-matching _rsPanelSeq.
        let changesPrevented = false;
        const changesBeforeDetail = {
          target: env.changesPanel,
          xhr: changesXhr,
          shouldSwap: true,
        };
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeSwap',
          detail: changesBeforeDetail,
          preventDefault: () => {
            changesPrevented = true;
          },
        });
        assertStrictEqual(changesBeforeDetail.shouldSwap, false);
        assertStrictEqual(changesPrevented, true);

        // Late /repo-a history response arrives with still-matching _rsPanelSeq.
        let historyPrevented = false;
        const historyBeforeDetail = {
          target: env.historyPanel,
          xhr: historyXhr,
          shouldSwap: true,
        };
        env.inspectorBody.dispatchEvent({
          type: 'htmx:beforeSwap',
          detail: historyBeforeDetail,
          preventDefault: () => {
            historyPrevented = true;
          },
        });
        assertStrictEqual(historyBeforeDetail.shouldSwap, false);
        assertStrictEqual(historyPrevented, true);

        // Even if htmx:afterSwap is dispatched with the stale-cwd XHR, state.gitStatus is untouched.
        populateMockChangesDom(env.changesPanel, [{ path: 'repo_a_only.rs', status: 'D' }]);
        env.inspectorBody.dispatchEvent({
          type: 'htmx:afterSwap',
          detail: { target: env.changesPanel, xhr: changesXhr },
        });
        assertStrictEqual(state.gitStatus, null);
      },
    );
  } finally {
    resetChangesPanelState();
    resetAllClientState();
  }
});

Deno.test('inspector: refreshInspector clears stale state.gitStatus across cwd switches before changes partial resolves', async () => {
  const env = buildInspectorTestEnv('/repo-a');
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
              if (url.startsWith('/workspace/files?cwd=%2Frepo-a')) {
                return Promise.resolve({ files: ['shared.rs'] } as T);
              }
              if (url.startsWith('/workspace/files?cwd=%2Frepo-b')) {
                return Promise.resolve({ files: ['shared.rs', 'other.rs'] } as T);
              }
              if (url.startsWith('/workspace/diff?')) {
                return Promise.resolve({
                  path: 'shared.rs',
                  diff: '@@ -1 +1 @@\n-old\n+new\n',
                } as T);
              }
              return Promise.resolve({} as T);
            },
          },
          async () => {
            state.cwd = '/repo-a';
            state.inspectorTab = 'files';
            await refreshInspector();
            state.gitStatus = {
              is_repo: true,
              files: [
                { path: 'shared.rs', status: 'D' },
                { path: 'repo_a_second.rs', status: 'M' },
              ],
            };

            // Switch to /repo-b while HTMX git-changes partial has NOT resolved yet.
            env.filesPanel.children = [];
            state.cwd = '/repo-b';
            await refreshInspector();

            // Stale gitStatus from /repo-a must be cleared immediately on cwd change.
            assertStrictEqual(state.gitStatus, null);

            // Files panel rendered for /repo-b must NOT carry /repo-a's deleted marker on shared.rs.
            const fileRows = env.filesPanel.querySelectorAll('.rs-tree-file');
            assertStrictEqual(fileRows.length, 2);
            const sharedRow = fileRows.find((r) => r.title === 'shared.rs');
            assert(sharedRow !== undefined);
            assert(!sharedRow.className.includes('is-deleted'));

            // previewDiff in /repo-b must NOT build prev/next diff nav from /repo-a's gitStatus.
            await previewDiff('shared.rs');
            assert(!env.viewerExtra.innerHTML.includes('rs-diff-nav'));
          },
        );
      },
    );
  } finally {
    closeViewerDialog();
    resetChangesPanelState();
    resetAllClientState();
  }
});
