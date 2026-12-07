/// <reference lib="deno.ns" />
import { buildChangesTree, type ChangeFileItem, groupChangeSections } from '@rs/changes_panel';
import { renderAllChangesReviewHtml, resolveDiffNavContext } from '@rs/diff_review';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';

function mkItem(overrides: Partial<ChangeFileItem> & { path: string }): ChangeFileItem {
  return {
    status: 'M',
    staged: false,
    indexStatus: null,
    worktreeStatus: 'M',
    added: 1,
    removed: 0,
    binary: false,
    oldPath: null,
    tooltip: overrides.path,
    ...overrides,
  };
}

Deno.test('changes_panel: groups Staged vs Unstaged when both exist and compacts folder chains', () => {
  const onlyUnstaged = [mkItem({ path: 'src/a.rs' }), mkItem({ path: 'src/b.rs' })];
  const singleSec = groupChangeSections(onlyUnstaged);
  assertStrictEqual(singleSec.length, 1);
  assertStrictEqual(singleSec[0]?.key, 'all');

  const mixed = [
    mkItem({
      path: 'src/staged.rs',
      staged: true,
      indexStatus: 'A',
      worktreeStatus: null,
      status: 'A',
    }),
    mkItem({
      path: 'src/both.rs',
      staged: true,
      indexStatus: 'M',
      worktreeStatus: 'M',
      status: 'MM',
    }),
    mkItem({
      path: 'src/work.rs',
      staged: false,
      indexStatus: null,
      worktreeStatus: 'M',
      status: 'M',
    }),
  ];
  const grouped = groupChangeSections(mixed);
  assertStrictEqual(grouped.length, 2);
  assertStrictEqual(grouped[0]?.key, 'staged');
  assertStrictEqual(grouped[0]?.items.length, 2);
  assertStrictEqual(grouped[1]?.key, 'unstaged');
  assertStrictEqual(grouped[1]?.items.length, 2);

  const tree = buildChangesTree([
    mkItem({ path: 'android/app/src/main/MainActivity.kt' }),
    mkItem({ path: 'android/app/src/main/GitVisuals.kt' }),
  ]);
  assertStrictEqual(tree.dirs.length, 1);
  assertStrictEqual(tree.dirs[0]?.name, 'android/app/src/main');
  assertStrictEqual(tree.dirs[0]?.files.length, 2);
});

Deno.test('diff_review: resolves Prev/Next nav context and renders stacked Branch Compare HTML', () => {
  assertStrictEqual(resolveDiffNavContext('a.rs', ['a.rs']), null);
  assertDeepEqual(resolveDiffNavContext('b.rs', ['a.rs', 'b.rs', 'c.rs']), {
    paths: ['a.rs', 'b.rs', 'c.rs'],
    index: 1,
    prevPath: 'a.rs',
    nextPath: 'c.rs',
  });
  assertDeepEqual(resolveDiffNavContext('a.rs', ['a.rs', 'b.rs']), {
    paths: ['a.rs', 'b.rs'],
    index: 0,
    prevPath: null,
    nextPath: 'b.rs',
  });

  const html = renderAllChangesReviewHtml(
    {
      mode: 'branch',
      base_ref: 'main',
      head_ref: 'feat/phase2',
      files: [
        { path: 'src/new.rs', status: 'A', added: 5, removed: 0, binary: false },
        { path: 'src/mod.rs', status: 'M', added: 2, removed: 1, binary: false },
      ],
      diff: [
        'diff --git a/src/new.rs b/src/new.rs',
        'new file mode 100644',
        '--- /dev/null',
        '+++ b/src/new.rs',
        '@@ -0,0 +1,2 @@',
        '+fn a() {}',
        '+fn b() {}',
      ].join('\n'),
    },
    'review:branch',
  );
  assert(html.includes('data-review-mode="working"'));
  assert(html.includes('data-review-mode="branch"'));
  assert(html.includes('main → <strong>feat/phase2</strong>'));
  assert(html.includes('rs-file-pill'));
  assert(html.includes('rs-copy-path-btn'));
  assert(html.includes('rs-viewed-cb'));
  assert(html.includes('id="rs-viewed-progress"'));
});
