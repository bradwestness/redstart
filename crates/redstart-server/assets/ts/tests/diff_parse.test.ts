/// <reference lib="deno.ns" />
import {
  classifyDiffLineRoles,
  isDiffFileBoundary,
  isDiffFileHeaderTransition,
  isDiffHunkHeader,
  parseDiffFileBoundary,
  parseDiffHunkCounts,
} from '@rs/diff_parse';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';

Deno.test('diff_parse: identifies git, cc, and combined file boundaries', () => {
  assert(isDiffFileBoundary('diff --git a/src/a.rs b/src/b.rs'));
  assert(isDiffFileBoundary('diff --cc src/merge.rs'));
  assert(isDiffFileBoundary('diff --combined src/merge.rs'));
  assert(!isDiffFileBoundary('--- a/src/a.rs'));

  assertDeepEqual(parseDiffFileBoundary('diff --git a/src/old.rs b/src/new.rs'), {
    path: 'src/new.rs',
    oldPath: 'src/old.rs',
  });
  assertDeepEqual(
    parseDiffFileBoundary('diff --git a/docs/part b/spec.md b/docs/part b/spec.md'),
    {
      path: 'docs/part b/spec.md',
      oldPath: 'docs/part b/spec.md',
    },
  );
  assertDeepEqual(parseDiffFileBoundary('diff --git CHANGELOG.md CHANGELOG.md'), {
    path: 'CHANGELOG.md',
    oldPath: 'CHANGELOG.md',
  });
  assertDeepEqual(parseDiffFileBoundary('diff --cc src/merge.rs'), {
    path: 'src/merge.rs',
    oldPath: null,
  });
  assertDeepEqual(parseDiffFileBoundary('diff --combined '), {
    path: 'diff',
    oldPath: null,
  });
  assertStrictEqual(parseDiffFileBoundary('@@ -1,2 +1,2 @@'), null);
});

Deno.test('diff_parse: parses hunk headers and classifies in-hunk --- / +++ lines', () => {
  assert(isDiffHunkHeader('@@ -1,3 +1,4 @@'));
  assert(isDiffHunkHeader('@@@ -1,2 -1,2 +1,3 @@@'));
  assert(!isDiffHunkHeader('@notahunk'));

  assertDeepEqual(parseDiffHunkCounts('@@ -10,4 +12,7 @@ fn main()'), [4, 7]);
  assertDeepEqual(parseDiffHunkCounts('@@ -1 +1 @@'), [1, 1]);
  assertStrictEqual(parseDiffHunkCounts('@@@ -1,2 -1,2 +1,3 @@@'), null);

  const lines = [
    '--- a/doc.md',
    '+++ b/doc.md',
    '@@ -1,2 +1,2 @@',
    '---',
    '+++',
    ' keep',
    '--- a/next.md',
    '+++ b/next.md',
    '@@ -1,1 +1,1 @@',
    '-old',
    '+new',
  ];
  assert(isDiffFileHeaderTransition(lines, 0));
  assert(isDiffFileHeaderTransition(lines, 6));
  assert(!isDiffFileHeaderTransition(lines, 3));

  assertDeepEqual(classifyDiffLineRoles(lines), [
    'meta',
    'meta',
    'hunk',
    'del',
    'add',
    '',
    'meta',
    'meta',
    'hunk',
    'del',
    'add',
  ]);
});
