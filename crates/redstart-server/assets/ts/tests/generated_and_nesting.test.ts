/// <reference lib="deno.ns" />
import {
  type ChangeFileItem,
  enhanceChangesPanel,
  groupChangeSections,
  resetChangesPanelState,
} from '@rs/changes_panel';
import { buildFileTree } from '@rs/git_visuals';
import {
  extractNestedChildrenMap,
  renderFilesPanel,
  resetInspectorFilesForTest,
} from '@rs/inspector_files';
import { state } from '@rs/state';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

function mkItem(overrides: Partial<ChangeFileItem> & { path: string }): ChangeFileItem {
  return {
    status: 'M',
    staged: false,
    indexStatus: null,
    worktreeStatus: 'M',
    added: 1,
    removed: 0,
    binary: false,
    generated: false,
    oldPath: null,
    tooltip: overrides.path,
    ...overrides,
  };
}

Deno.test('changes_panel: collapses linguist-generated files by default and expands on click or filter', async () => {
  resetAllClientState();
  resetChangesPanelState();

  const sections = groupChangeSections([
    mkItem({ path: 'plates/std/math.trn.v.md', generated: false }),
    mkItem({ path: 'plates/std/.trn/math.trn', generated: true }),
    mkItem({ path: 'Cargo.lock', generated: true }),
  ]);
  assertStrictEqual(sections.length, 2);
  assertStrictEqual(sections[0]?.key, 'all');
  assertStrictEqual(sections[0]?.items.length, 1);
  assertStrictEqual(sections[1]?.key, 'generated');
  assertStrictEqual(sections[1]?.items.length, 2);

  const doc = makeMockDocument({});
  const panel = makeMockEl('div', 'rs-inspector-panel-changes');
  const listEl = makeMockEl('div');
  listEl.className = 'rs-file-list';
  const rowPrimary = makeMockEl('div');
  rowPrimary.className = 'rs-file-row';
  rowPrimary.dataset.previewDiff = 'plates/std/math.trn.v.md';
  rowPrimary.dataset.gitStatus = 'M';
  rowPrimary.dataset.gitStaged = '0';
  rowPrimary.dataset.gitGenerated = '0';
  rowPrimary.title = 'plates/std/math.trn.v.md';

  const rowGen = makeMockEl('div');
  rowGen.className = 'rs-file-row rs-file-generated';
  rowGen.dataset.previewDiff = 'plates/std/.trn/math.trn';
  rowGen.dataset.gitStatus = 'M';
  rowGen.dataset.gitStaged = '0';
  rowGen.dataset.gitGenerated = '1';
  rowGen.title = 'Generated · plates/std/.trn/math.trn';

  listEl.append(rowPrimary, rowGen);
  panel.append(listEl);

  await withBrowserEnv({ document: doc }, () => {
    enhanceChangesPanel(panel as unknown as HTMLElement, '/repo/terrane');

    // Primary file is visible; generated section starts collapsed.
    assert(listEl.innerHTML.includes('math.trn.v.md'));
    assert(listEl.innerHTML.includes('data-changes-sec="generated"'));
    assert(listEl.innerHTML.includes('aria-expanded="false"'));
    assert(!listEl.innerHTML.includes('plates/std/.trn/math.trn'));
    assert(listEl.innerHTML.includes('data-git-bulk-scope="generated"'));
    assert(listEl.innerHTML.includes('data-git-bulk-scope="primary"'));

    // Typing a filter query auto-expands generated matches with GEN badge.
    const search = panel.querySelector('input') as MockElement | null;
    assert(Boolean(search));
    search!.value = 'math.trn';
    search!.oninput?.(new Event('input'));
    assert(listEl.innerHTML.includes('plates/std/.trn/math.trn'));
    assert(listEl.innerHTML.includes('rs-diff-gen'));

    // Clearing the filter collapses generated again.
    search!.value = '';
    search!.oninput?.(new Event('input'));
    assert(!listEl.innerHTML.includes('plates/std/.trn/math.trn'));
  });
});

Deno.test('git_visuals & inspector_files: nests VS Code sibling files and auto-expands on search', async () => {
  resetAllClientState();
  resetInspectorFilesForTest();

  const nestedMap = extractNestedChildrenMap({
    files: ['src/App.cs.v.md', 'src/App.g.cs', 'src/App.Extra.g.cs', 'README.md'],
    nested_children: {
      'src/App.cs.v.md': ['src/App.g.cs', 'src/App.Extra.g.cs'],
    },
  });
  assertDeepEqual(nestedMap, {
    'src/App.cs.v.md': ['src/App.g.cs', 'src/App.Extra.g.cs'],
  });

  const tree = buildFileTree(
    ['src/App.cs.v.md', 'src/App.g.cs', 'src/App.Extra.g.cs', 'README.md'],
    nestedMap,
  );
  assertStrictEqual(tree.fileCount, 4);
  const srcDir = tree.dirs.find((d) => d.path === 'src');
  assert(Boolean(srcDir));
  assertStrictEqual(srcDir!.fileCount, 3);
  assertStrictEqual(srcDir!.files.length, 1);
  assertStrictEqual(srcDir!.files[0]?.path, 'src/App.cs.v.md');
  assertDeepEqual(
    srcDir!.files[0]?.nested?.map((n) => n.path),
    ['src/App.Extra.g.cs', 'src/App.g.cs'],
  );

  const doc = makeMockDocument({});
  const body = makeMockEl('div', 'rs-inspector-panel-files');
  state.cwd = '/repo/floorplan';
  state.wsFiles = ['src/App.cs.v.md', 'src/App.g.cs', 'src/App.Extra.g.cs', 'README.md'];
  state.wsNestedChildren = nestedMap;
  state.wsExpandedDirs = new Set(['src']);

  await withBrowserEnv({ document: doc }, () => {
    renderFilesPanel(body as unknown as HTMLElement);
    const listWrap = body.children[1] as MockElement;
    const rowsHtml = (): string =>
      listWrap.children.map((c) => `${c.className}:${c.title}:${c.innerHTML}`).join('\n');

    // Nested children start collapsed under parent.
    assert(rowsHtml().includes('src/App.cs.v.md'));
    assert(rowsHtml().includes('data-nest-toggle="src/App.cs.v.md"'));
    assert(!rowsHtml().includes('src/App.g.cs'));

    // Expanding nested parent reveals nested child rows.
    state.wsExpandedNestedFiles.add('src/App.cs.v.md');
    const expandedBody = makeMockEl('div', 'rs-inspector-panel-files');
    renderFilesPanel(expandedBody as unknown as HTMLElement);
    const expandedList = expandedBody.children[1] as MockElement;
    const expandedHtml = expandedList.children.map((c) => `${c.className}:${c.title}`).join('\n');
    assert(expandedHtml.includes('rs-tree-nested-child:src/App.g.cs'));
    assert(expandedHtml.includes('rs-tree-nested-child:src/App.Extra.g.cs'));
  });
});

Deno.test('changes_panel & git_visuals: supports linguist-vendored, compactFolders=false, and nestedExpandDefault', async () => {
  resetAllClientState();
  resetChangesPanelState();
  resetInspectorFilesForTest();

  const vendorOnly = groupChangeSections([
    mkItem({ path: 'src/app.ts' }),
    mkItem({ path: 'vendor/htmx.min.js', vendored: true }),
  ]);
  assertStrictEqual(vendorOnly.length, 2);
  assertStrictEqual(vendorOnly[1]?.key, 'generated');
  assertStrictEqual(vendorOnly[1]?.label, 'Vendored');

  const bothSecondary = groupChangeSections([
    mkItem({ path: 'plates/std/.trn/math.trn', generated: true }),
    mkItem({ path: 'vendor/htmx.min.js', vendored: true }),
  ]);
  assertStrictEqual(bothSecondary.length, 1);
  assertStrictEqual(bothSecondary[0]?.label, 'Generated & Vendored');

  const uncompacted = buildFileTree(['a/b/c/file.rs'], undefined, false);
  assertStrictEqual(uncompacted.dirs.length, 1);
  assertStrictEqual(uncompacted.dirs[0]?.name, 'a');
  assertStrictEqual(uncompacted.dirs[0]?.dirs[0]?.name, 'b');

  const doc = makeMockDocument({});
  const body = makeMockEl('div', 'rs-inspector-panel-files');
  state.cwd = '/repo/floorplan';
  state.wsFiles = ['src/App.cs.v.md', 'src/App.g.cs'];
  state.wsNestedChildren = { 'src/App.cs.v.md': ['src/App.g.cs'] };
  state.wsNestedExpandDefault = true;
  state.wsExcludedCount = 4;
  state.wsExpandedDirs = new Set(['src']);

  await withBrowserEnv({ document: doc }, () => {
    renderFilesPanel(body as unknown as HTMLElement);
    const listWrap = body.children[1] as MockElement;
    const html = listWrap.children.map((c) => `${c.className}:${c.title}`).join('\n');
    assert(html.includes('rs-tree-nested-child:src/App.g.cs'));
    const toolbar = body.children[0] as MockElement;
    const exclBtn = toolbar.children[1] as MockElement;
    assertStrictEqual(exclBtn.hidden, false);
    assert(exclBtn.title.includes('4 excluded files'));
  });
});
