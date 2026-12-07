/// <reference lib="deno.ns" />
import {
  classifyGitStatus,
  diffstatFiveBlocks,
  gitStatusIconName,
  inferDiffSummary,
  renderDiffCountsHtml,
  renderDiffstatBlocksHtml,
  renderGitFileIconHtml,
  renderLeadingPathHtml,
  splitLeadingPath,
} from '@rs/git_visuals';
import {
  parseUnifiedDiffFiles,
  renderCommitDetailHtml,
  renderWorkingTreeDiffHtml,
} from '@rs/diff_table';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';

Deno.test('git_visuals: classifies statuses, icons, leading paths, and 5-block diffstats', () => {
  assertStrictEqual(classifyGitStatus('??'), 'add');
  assertStrictEqual(classifyGitStatus('A'), 'add');
  assertStrictEqual(classifyGitStatus('D'), 'del');
  assertStrictEqual(classifyGitStatus('R'), 'ren');
  assertStrictEqual(classifyGitStatus('RM'), 'ren');
  assertStrictEqual(classifyGitStatus('M'), 'mod');
  assertStrictEqual(classifyGitStatus('MM'), 'mod');
  assertStrictEqual(classifyGitStatus(''), 'clean');

  assertStrictEqual(gitStatusIconName('add'), 'filePlus');
  assertStrictEqual(gitStatusIconName('del'), 'fileMinus');
  assertStrictEqual(gitStatusIconName('ren'), 'fileInput');
  assertStrictEqual(gitStatusIconName('mod'), 'fileDiff');
  assertStrictEqual(gitStatusIconName('clean'), 'file');

  assertDeepEqual(splitLeadingPath('android/app/src/MainActivity.kt'), {
    dir: 'android/app/src',
    name: 'MainActivity.kt',
  });
  assertDeepEqual(splitLeadingPath('README.md'), { dir: null, name: 'README.md' });

  const leadingHtml = renderLeadingPathHtml('crates/redstart-server/src/db.rs');
  assert(
    leadingHtml.includes('<span class="rs-file-dir"><bdi>crates/redstart-server/src</bdi></span>'),
  );
  assert(leadingHtml.includes('<span class="rs-file-sep">/</span>'));
  assert(leadingHtml.includes('<span class="rs-file-name">db.rs</span>'));

  const iconHtml = renderGitFileIconHtml('??', 14);
  assert(iconHtml.includes('class="rs-git-icon add"'));
  assert(iconHtml.includes('title="Untracked"'));
  assert(iconHtml.includes('<svg'));

  assertDeepEqual(diffstatFiveBlocks(0, 0), [0, 0, 5]);
  assertDeepEqual(diffstatFiveBlocks(10, 0), [5, 0, 0]);
  assertDeepEqual(diffstatFiveBlocks(0, 10), [0, 5, 0]);
  assertDeepEqual(diffstatFiveBlocks(1, 99), [1, 4, 0]);
  assertDeepEqual(diffstatFiveBlocks(99, 1), [4, 1, 0]);
  assert(renderDiffstatBlocksHtml(4, 1).includes('rs-diffstat-blk add'));

  assertStrictEqual(renderDiffCountsHtml(12, 0), '<span class="rs-diff-add">+12</span>');
  assertStrictEqual(renderDiffCountsHtml(0, 5), '<span class="rs-diff-del">-5</span>');
  assertStrictEqual(renderDiffCountsHtml(0, 0, true), '<span class="rs-diff-bin">BIN</span>');
});

Deno.test('git_visuals: infers diff summaries for chat tool cards and renders commit status pills', () => {
  const modDiff = '--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n ctx\n';
  assertDeepEqual(inferDiffSummary(modDiff), { added: 1, removed: 1, status: 'M' });

  const addDiff = '--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +1,2 @@\n+line1\n+line2\n';
  assertDeepEqual(inferDiffSummary(addDiff), { added: 2, removed: 0, status: 'A' });

  const delDiff = '--- a/src/old.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-line1\n-line2\n';
  assertDeepEqual(inferDiffSummary(delDiff), { added: 0, removed: 2, status: 'D' });

  assertStrictEqual(inferDiffSummary('plain command stdout'), null);

  const commitHtml = renderCommitDetailHtml(
    {
      hash: 'abcdef1234567890',
      short_hash: 'abcdef1',
      subject: 'Rename and add file',
      author: 'Brad',
      files: [
        { path: 'src/new.rs', old_path: 'src/old.rs', status: 'R', added: 4, removed: 0 },
        { path: 'img/pic.png', status: 'A', added: 0, removed: 0, binary: true },
      ],
      diff:
        'diff --git a/src/old.rs b/src/new.rs\nrename from src/old.rs\nrename to src/new.rs\n@@ -1,1 +1,2 @@\n ctx\n+hi\n',
    },
    'abcdef1',
  );
  assert(commitHtml.includes('rs-git-icon ren'));
  assert(commitHtml.includes('rs-git-icon add'));
  assert(commitHtml.includes('rs-diff-bin">BIN'));
  assert(commitHtml.includes('rs-diffstat-blocks'));
  assert(commitHtml.includes('rs-file-name">new.rs'));
  assert(commitHtml.includes('class="rs-diff-rename-note"'));
  assert(!commitHtml.includes('font-size:0.7rem;flex-shrink:0'));
  assert(!commitHtml.includes('>-0<'));
  assert(!commitHtml.includes('>+0<'));

  const wtRenameHtml = renderWorkingTreeDiffHtml(
    'diff --git a/android/app/src/main/java/OldInspectorName.kt b/android/app/src/main/java/NewInspectorName.kt\nrename from android/app/src/main/java/OldInspectorName.kt\nrename to android/app/src/main/java/NewInspectorName.kt\n@@ -1,1 +1,2 @@\n ctx\n+hi\n',
  );
  assert(wtRenameHtml.includes('class="rs-diff-rename-note"'));
  assert(wtRenameHtml.includes('OldInspectorName.kt'));
  assert(wtRenameHtml.includes('rs-file-name">NewInspectorName.kt'));
  assert(!wtRenameHtml.includes('font-size:0.7rem;flex-shrink:0'));
});

Deno.test('git_visuals: parses paths containing " b/" plus rename/copy/dissimilarity headers cleanly', () => {
  const raw = [
    'diff --git a/docs/part b/spec.md b/docs/part b/spec.md',
    'dissimilarity index 85%',
    'index 111..222 100644',
    '--- a/docs/part b/spec.md',
    '+++ b/docs/part b/spec.md',
    '@@ -1 +1,2 @@',
    ' hello',
    '+world',
    'diff --git a/docs/part b/old.md b/docs/part b/new.md',
    'similarity index 100%',
    'rename from docs/part b/old.md',
    'rename to docs/part b/new.md',
    'diff --git a/docs/part b/src.md b/docs/part b/copy.md',
    'similarity index 92%',
    'copy from docs/part b/src.md',
    'copy to docs/part b/copy.md',
    'index 333..444 100644',
    '--- a/docs/part b/src.md',
    '+++ b/docs/part b/copy.md',
    '@@ -1 +1,2 @@',
    ' base',
    '+copied',
  ].join('\n');

  const files = parseUnifiedDiffFiles(raw);
  assertStrictEqual(files.length, 3);

  assertStrictEqual(files[0]?.path, 'docs/part b/spec.md');
  assertStrictEqual(files[0]?.oldPath, 'docs/part b/spec.md');
  assert(!files[0]?.lines.some((l) => l.startsWith('dissimilarity index ')));

  assertStrictEqual(files[1]?.path, 'docs/part b/new.md');
  assertStrictEqual(files[1]?.oldPath, 'docs/part b/old.md');
  assertStrictEqual(files[1]?.badge, 'renamed');
  assertStrictEqual(files[1]?.lines.length, 0);

  assertStrictEqual(files[2]?.path, 'docs/part b/copy.md');
  assertStrictEqual(files[2]?.oldPath, 'docs/part b/src.md');
  assertStrictEqual(files[2]?.badge, 'copied');
  assert(!files[2]?.lines.some((l) => l.startsWith('copy from ') || l.startsWith('copy to ')));

  const html = renderCommitDetailHtml(
    {
      hash: '1234567890abcdef',
      short_hash: '1234567',
      subject: 'Part b changes',
      author: 'Brad',
      files: [
        { path: 'docs/part b/spec.md', status: 'M', added: 1, removed: 0 },
        {
          path: 'docs/part b/new.md',
          old_path: 'docs/part b/old.md',
          status: 'R',
          added: 0,
          removed: 0,
        },
        {
          path: 'docs/part b/copy.md',
          old_path: 'docs/part b/src.md',
          status: 'C',
          added: 1,
          removed: 0,
        },
      ],
      diff: raw,
    },
    '1234567',
  );
  assert(html.includes('data-path="docs/part b/spec.md"'));
  assert(html.includes('data-path="docs/part b/new.md"'));
  assert(html.includes('data-path="docs/part b/copy.md"'));
  assert(html.includes('title="Copied from docs/part b/src.md"'));
  assert(!html.includes('dissimilarity index'));
  assert(!html.includes('copy from '));
});
