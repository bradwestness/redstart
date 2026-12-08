/// <reference lib="deno.ns" />
import {
  getChangesPillScope,
  renderChangesPill,
  resetChangesPillForTest,
  resolveActiveChangesSummary,
  setChangesPillScope,
} from '@rs/changes_pill';
import { renderAllChangesReviewHtml } from '@rs/diff_review';
import { renderStructuredDiffTable } from '@rs/diff_table';
import {
  clearReviewComments,
  computeTurnEditStats,
  computeUncommittedStats,
  formatInlineReviewPrompt,
  getReviewComments,
  MAX_INLINE_REVIEW_COMMENTS,
  normalizeDiffPath,
  removeReviewComment,
  resetInlineReviewForTest,
  sendQueuedInlineReview,
  upsertReviewComment,
} from '@rs/inline_review';
import {
  buildCommentThreadRowHtml,
  syncInlineReviewDom,
  wireInlineDiffComments,
} from '@rs/inline_review_dom';
import { appHooks, state } from '@rs/state';
import type { TimelineItem } from '@rs/types';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl, withBrowserEnv } from './test_env.ts';

Deno.test('inline_review: computes turn vs uncommitted edit stats accurately', () => {
  const gitStatus = {
    is_repo: true,
    files: [
      { path: 'src/a.rs', status: 'M', added: 10, removed: 2 },
      { path: 'src/b.rs', status: 'A', added: 25, removed: 0 },
    ],
  };
  const uncommitted = computeUncommittedStats(gitStatus);
  assertStrictEqual(uncommitted.scope, 'uncommitted');
  assertStrictEqual(uncommitted.fileCount, 2);
  assertStrictEqual(uncommitted.added, 35);
  assertStrictEqual(uncommitted.removed, 2);
  assertDeepEqual(uncommitted.paths, ['src/a.rs', 'src/b.rs']);

  const items: TimelineItem[] = [
    { type: 'user', body: 'first turn' },
    {
      type: 'tool',
      toolCallId: 'old-edit',
      title: 'edit_file',
      kind: 'edit',
      status: 'completed',
      detail: '--- a/src/old.rs\n+++ b/src/old.rs\n@@ -1 +1 @@\n-old\n+new',
    },
    { type: 'user', body: 'second turn' },
    {
      type: 'tool',
      toolCallId: 't1',
      title: 'edit_file',
      kind: 'edit',
      status: 'completed',
      detail: [
        'diff --git a/src/a.rs b/src/a.rs',
        '--- a/src/a.rs',
        '+++ b/src/a.rs',
        '@@ -1,2 +1,3 @@',
        ' fn main() {',
        '-  old();',
        '+  new_one();',
        '+  new_two();',
      ].join('\n'),
    },
    {
      type: 'tool',
      toolCallId: 't2',
      title: 'write_file',
      kind: 'write',
      status: 'completed',
      detail: 'ok',
      rawObj: { path: '/repo/src/b.rs' },
    },
  ];

  const turn = computeTurnEditStats(items, '/repo', gitStatus);
  assertStrictEqual(turn.scope, 'turn');
  assertStrictEqual(turn.fileCount, 2);
  // src/a.rs has +2 -1 from diff lines; src/b.rs falls back to gitStatus (+25 -0).
  assertStrictEqual(turn.added, 27);
  assertStrictEqual(turn.removed, 1);
  assertDeepEqual(turn.paths, ['src/a.rs', 'src/b.rs']);
  assertStrictEqual(normalizeDiffPath('/repo/src/a.rs', '/repo'), 'src/a.rs');
});

Deno.test('inline_review: queues, edits, scopes by cwd, caps, and formats multi-file prompt', () => {
  resetInlineReviewForTest();

  const c1 = upsertReviewComment(
    { path: 'src/z.rs', side: 'new', lineStart: 42, codeSnippet: 'let x = foo();' },
    'Handle None instead of unwrap.',
    null,
    '/repo-a',
  );
  const c2 = upsertReviewComment(
    { path: 'src/a.rs', side: 'old', lineStart: 12, codeSnippet: 'const s = "```code```";' },
    'Keep backwards compatibility.',
    null,
    '/repo-a',
  );
  const c3 = upsertReviewComment(
    {
      path: 'src/a.rs',
      side: 'hunk',
      lineStart: 5,
      hunkHeader: '@@ -5,3 +5,4 @@ fn run()',
      codeSnippet: '@@ -5,3 +5,4 @@ fn run()',
    },
    'Split helper into smaller functions.',
    null,
    '/repo-a',
  );
  const otherRepo = upsertReviewComment(
    { path: 'other.rs', side: 'new', lineStart: 1, codeSnippet: 'fn other() {}' },
    'Should stay isolated to repo-b.',
    null,
    '/repo-b',
  );

  assert(c1 !== null && c2 !== null && c3 !== null && otherRepo !== null);
  assertStrictEqual(getReviewComments('/repo-a').length, 3);
  assertStrictEqual(getReviewComments('/repo-b').length, 1);

  // Edit existing comment
  const edited = upsertReviewComment(c1!, 'Use ok_or_else here.', c1!.id, '/repo-a');
  assertStrictEqual(edited?.comment, 'Use ok_or_else here.');

  // Reject blank comments
  assertStrictEqual(upsertReviewComment(c1!, '   ', null, '/repo-a'), null);

  const prompt = formatInlineReviewPrompt(getReviewComments('/repo-a'));
  assert(prompt.includes('### `src/a.rs`'), 'prompt groups by file path');
  assert(prompt.includes('### `src/z.rs`'), 'prompt includes second file');
  assert(
    prompt.indexOf('### `src/a.rs`') < prompt.indexOf('### `src/z.rs`'),
    'files sorted lexicographically',
  );
  assert(prompt.includes('**Hunk** (`@@ -5,3 +5,4 @@ fn run()`)'), 'formats hunk anchor');
  assert(
    prompt.includes('**Old line 12** (`src/a.rs:12`, removed)'),
    'formats removed line anchor',
  );
  assert(prompt.includes('````'), 'uses dynamic 4-backtick fence when snippet contains ```');
  assert(prompt.includes('**Line 42** (`src/z.rs:42`)'), 'formats new line anchor');
  assert(prompt.includes('Use ok_or_else here.'), 'uses updated comment text');
  assert(!prompt.includes('other.rs'), 'does not leak comments from other cwd');

  // Remove one & test cap
  assertStrictEqual(removeReviewComment(c2!.id), true);
  assertStrictEqual(getReviewComments('/repo-a').length, 2);
  for (let i = 0; i < MAX_INLINE_REVIEW_COMMENTS + 5; i++) {
    upsertReviewComment(
      { path: 'src/cap.rs', side: 'new', lineStart: i + 1, codeSnippet: `line ${i}` },
      `note ${i}`,
      null,
      '/repo-a',
    );
  }
  assertStrictEqual(getReviewComments('/repo-a').length, MAX_INLINE_REVIEW_COMMENTS);

  clearReviewComments('/repo-a');
  assertStrictEqual(getReviewComments('/repo-a').length, 0);
  assertStrictEqual(getReviewComments('/repo-b').length, 1);
  resetInlineReviewForTest();
});

Deno.test('inline_review: dispatch clears comments and respects hard-incompatible lockout', () => {
  resetInlineReviewForTest();
  state.cwd = '/repo-send';
  const origDispatch = appHooks.dispatchPrompt;
  const origIncompat = appHooks.isHardIncompatibleServer;
  const dispatched: string[] = [];
  let closed = false;
  try {
    appHooks.dispatchPrompt = (opts: { text?: string }) => {
      if (opts.text) dispatched.push(opts.text);
    };
    appHooks.isHardIncompatibleServer = () => true;
    upsertReviewComment(
      { path: 'src/lib.rs', side: 'new', lineStart: 7, codeSnippet: 'pub fn x() {}' },
      'Add doc comment',
      null,
      '/repo-send',
    );
    assertStrictEqual(sendQueuedInlineReview(() => (closed = true), '/repo-send'), false);
    assertStrictEqual(dispatched.length, 0);
    assertStrictEqual(closed, false);
    assertStrictEqual(getReviewComments('/repo-send').length, 1);

    appHooks.isHardIncompatibleServer = () => false;
    assertStrictEqual(sendQueuedInlineReview(() => (closed = true), '/repo-send'), true);
    assertStrictEqual(dispatched.length, 1);
    assert(dispatched[0]!.includes('src/lib.rs:7'));
    assertStrictEqual(closed, true);
    assertStrictEqual(getReviewComments('/repo-send').length, 0);
  } finally {
    appHooks.dispatchPrompt = origDispatch;
    appHooks.isHardIncompatibleServer = origIncompat;
    resetInlineReviewForTest();
  }
});

Deno.test('inline_review_dom & changes_pill: renders inline comments safely and toggles pill scope', async () => {
  const strip = makeMockEl('div', 'rs-status-strip');
  const branch = makeMockEl('span', 'rs-branch-pill');
  strip.appendChild(branch);
  const doc = makeMockDocument({ 'rs-status-strip': strip, 'rs-branch-pill': branch });

  await withBrowserEnv({ document: doc }, () => {
    resetInlineReviewForTest();
    resetChangesPillForTest();
    state.cwd = '/ws';
    state.gitStatus = {
      is_repo: true,
      files: [
        { path: 'src/app.ts', status: 'M', added: 8, removed: 3 },
        { path: 'src/other.ts', status: 'M', added: 4, removed: 1 },
      ],
    };
    state.items = [
      { type: 'user', body: 'edit app' },
      {
        type: 'tool',
        toolCallId: 'ed-1',
        title: 'edit_file',
        kind: 'edit',
        status: 'completed',
        detail:
          '--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1,2 +1,3 @@\n const a = 1;\n+const b = 2;\n',
      },
    ];

    renderChangesPill();
    const pill = strip.children.find((c) => c.id === 'rs-changes-pill') ?? null;
    assert(pill !== null && !pill.hidden, 'changes pill is visible');
    assert(
      pill.innerHTML.includes('+12') && pill.innerHTML.includes('-4'),
      'shows uncommitted totals',
    );
    assert(pill.innerHTML.includes('2 files'), 'shows uncommitted file count');

    setChangesPillScope('turn');
    assertStrictEqual(getChangesPillScope(), 'turn');
    const summary = resolveActiveChangesSummary();
    assertStrictEqual(summary.active.scope, 'turn');
    assertStrictEqual(summary.active.fileCount, 1);
    assert(
      pill.innerHTML.includes('+1') && pill.innerHTML.includes('1 file'),
      'switches to turn stats',
    );

    // Add an inline comment with HTML characters to verify escaping
    const xssComment = upsertReviewComment(
      { path: 'src/app.ts', side: 'new', lineStart: 2, codeSnippet: 'const b = 2;' },
      '<img src=x onerror=alert(1)> check bounds',
      null,
      '/ws',
    );
    assert(xssComment !== null);
    const commentRowHtml = buildCommentThreadRowHtml(xssComment!, 4);
    assert(
      commentRowHtml.includes('&lt;img src=x onerror=alert(1)&gt;'),
      'inline comment row escapes HTML payload',
    );
    assert(
      !commentRowHtml.includes('<img src=x'),
      'inline comment row never emits raw HTML',
    );

    renderChangesPill();
    const reviewPill = strip.children.find((c) => c.id === 'rs-review-pill') ?? null;
    assert(reviewPill !== null && !reviewPill.hidden, 'review pill appears when comment queued');
    assert(reviewPill.innerHTML.includes('Review (1)'), 'shows queued count');

    // Verify unified and split diff tables render comment triggers and review bar cleanly
    for (const layout of ['unified', 'split'] as const) {
      const tableHtml = renderStructuredDiffTable(
        ['@@ -1,1 +1,2 @@', ' const a = 1;', '+const b = 2;'],
        null,
        null,
        { layout },
      );
      assert(
        tableHtml.includes('rs-diff-comment-trigger'),
        `${layout} table includes comment trigger button`,
      );
      assert(
        tableHtml.includes('data-comment-side="new" data-comment-line="2"'),
        `${layout} table emits line comment attributes`,
      );
      const wrap = document.createElement('div');
      wrap.innerHTML = `<div class="rs-diff-file" data-diff-file="src/app.ts">${tableHtml}</div>`;
      wireInlineDiffComments(wrap, '/ws', 'src/app.ts');
      syncInlineReviewDom(wrap, '/ws', 'src/app.ts');
      const bar = Array.from(wrap.children).find((c) => c.className === 'rs-review-queue-bar') ??
        null;
      assert(bar !== null, `${layout} viewer mounts review queue bar`);
      assert(
        bar.innerHTML.includes('1 review comment') && bar.innerHTML.includes('Send review'),
        `${layout} review queue bar renders count and Send review button`,
      );
    }

    resetChangesPillForTest();
    resetInlineReviewForTest();
  });
});

Deno.test('inline_review: preserves top-level a/ and b/ directories across stats, prompts, and filtered review', () => {
  resetInlineReviewForTest();
  assertStrictEqual(normalizeDiffPath('a/foo.ts'), 'a/foo.ts');
  assertStrictEqual(normalizeDiffPath('b/bar.ts'), 'b/bar.ts');
  assertStrictEqual(normalizeDiffPath('/repo/a/foo.ts', '/repo'), 'a/foo.ts');
  assertStrictEqual(normalizeDiffPath('./b/bar.ts', '/repo'), 'b/bar.ts');

  const gitStatus = {
    is_repo: true,
    files: [
      { path: 'a/foo.ts', status: 'M', added: 3, removed: 1 },
      { path: 'b/bar.ts', status: 'M', added: 2, removed: 0 },
      { path: 'src/other.ts', status: 'M', added: 9, removed: 4 },
    ],
  };
  const uncommitted = computeUncommittedStats(gitStatus);
  assertDeepEqual(uncommitted.paths, ['a/foo.ts', 'b/bar.ts', 'src/other.ts']);

  const diff = [
    'diff --git a/a/foo.ts b/a/foo.ts',
    '--- a/a/foo.ts',
    '+++ b/a/foo.ts',
    '@@ -1,2 +1,3 @@',
    ' const x = 1;',
    '-const y = 2;',
    '+const y = 3;',
    '+const z = 4;',
    'diff --git a/b/bar.ts b/b/bar.ts',
    '--- a/b/bar.ts',
    '+++ b/b/bar.ts',
    '@@ -1,1 +1,2 @@',
    ' export const ok = true;',
    '+export const extra = 1;',
  ].join('\n');
  const items: TimelineItem[] = [
    { type: 'user', body: 'edit a and b' },
    {
      type: 'tool',
      toolCallId: 't-ab',
      title: 'edit_file',
      kind: 'edit',
      status: 'completed',
      detail: diff,
    },
  ];
  const turn = computeTurnEditStats(items, '/repo', gitStatus);
  assertStrictEqual(turn.fileCount, 2);
  assertStrictEqual(turn.added, 3);
  assertStrictEqual(turn.removed, 1);
  assertDeepEqual(turn.paths, ['a/foo.ts', 'b/bar.ts']);

  const comment = upsertReviewComment(
    { path: 'a/foo.ts', side: 'new', lineStart: 3, codeSnippet: 'const z = 4;' },
    'Check naming.',
    null,
    '/repo',
  );
  assert(comment !== null);
  assertStrictEqual(comment!.path, 'a/foo.ts');
  const prompt = formatInlineReviewPrompt(getReviewComments('/repo'));
  assert(prompt.includes('### `a/foo.ts`'), 'prompt keeps top-level a/ path intact');

  const reviewHtml = renderAllChangesReviewHtml(
    {
      mode: 'working',
      diff:
        `${diff}\ndiff --git a/src/other.ts b/src/other.ts\n--- a/src/other.ts\n+++ b/src/other.ts\n@@ -1 +1 @@\n-old\n+new\n`,
      files: [
        { path: 'a/foo.ts', status: 'M', added: 2, removed: 1 },
        { path: 'b/bar.ts', status: 'M', added: 1, removed: 0 },
        { path: 'src/other.ts', status: 'M', added: 1, removed: 1 },
      ],
    },
    'review:/repo:working::',
    'unified',
    turn.paths,
  );
  assert(reviewHtml.includes('data-diff-file="a/foo.ts"'), 'filtered review keeps a/foo.ts');
  assert(reviewHtml.includes('data-diff-file="b/bar.ts"'), 'filtered review keeps b/bar.ts');
  assert(
    !reviewHtml.includes('data-diff-file="src/other.ts"'),
    'filtered review excludes other.ts',
  );
  resetInlineReviewForTest();
});

Deno.test('inline_review: turn diff parser handles in-hunk +++/--- lines and plain multi-file diffs', () => {
  const inHunkItems: TimelineItem[] = [
    { type: 'user', body: 'edit counter and markdown' },
    {
      type: 'tool',
      toolCallId: 't-inhunk',
      title: 'edit_file',
      kind: 'edit',
      status: 'completed',
      detail: [
        'diff --git a/src/counter.c b/src/counter.c',
        '--- a/src/counter.c',
        '+++ b/src/counter.c',
        '@@ -1,1 +1,1 @@',
        '--- note',
        '+++ count;',
        '@@ -10,1 +10,2 @@',
        ' return count;',
        '+++ total;',
      ].join('\n'),
    },
  ];
  const inHunkStats = computeTurnEditStats(inHunkItems, '/repo', null);
  assertStrictEqual(inHunkStats.fileCount, 1);
  assertDeepEqual(inHunkStats.paths, ['src/counter.c']);
  assertStrictEqual(inHunkStats.added, 2);
  assertStrictEqual(inHunkStats.removed, 1);

  const plainMultiItems: TimelineItem[] = [
    { type: 'user', body: 'plain multi-file diff without diff --git' },
    {
      type: 'tool',
      toolCallId: 't-plain-multi',
      title: 'apply_patch',
      kind: 'edit',
      status: 'completed',
      detail: [
        '--- a/one.rs',
        '+++ b/one.rs',
        '@@ -1,1 +1,1 @@',
        '-old_one',
        '+new_one',
        '--- a/deleted.rs',
        '+++ /dev/null',
        '@@ -1,2 +0,0 @@',
        '-gone_a',
        '-gone_b',
      ].join('\n'),
    },
  ];
  const plainMultiStats = computeTurnEditStats(plainMultiItems, '/repo', null);
  assertStrictEqual(plainMultiStats.fileCount, 2);
  assertDeepEqual(plainMultiStats.paths, ['one.rs', 'deleted.rs']);
  assertStrictEqual(plainMultiStats.added, 1);
  assertStrictEqual(plainMultiStats.removed, 3);

  const plainRenameItems: TimelineItem[] = [
    { type: 'user', body: 'plain rename without diff --git' },
    {
      type: 'tool',
      toolCallId: 't-plain-rename',
      title: 'apply_patch',
      kind: 'edit',
      status: 'completed',
      detail: [
        '--- a/old.rs',
        '+++ b/new.rs',
        '@@ -1,1 +1,1 @@',
        '-before',
        '+after',
      ].join('\n'),
    },
  ];
  const plainRenameStats = computeTurnEditStats(plainRenameItems, '/repo', null);
  assertStrictEqual(plainRenameStats.fileCount, 1);
  assertDeepEqual(plainRenameStats.paths, ['new.rs']);
  assertStrictEqual(plainRenameStats.added, 1);
  assertStrictEqual(plainRenameStats.removed, 1);
});
