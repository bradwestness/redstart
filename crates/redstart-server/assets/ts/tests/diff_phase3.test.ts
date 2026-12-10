/// <reference lib="deno.ns" />
import { renderSemanticLineHtml } from '@rs/highlight';
import {
  getPreferredDiffLayout,
  parseDiffTableModel,
  renderDiffLayoutToggleHtml,
  renderSplitDiffTableFromModel,
  renderUnifiedDiffTableFromModel,
  setPreferredDiffLayout,
} from '@rs/diff_split';
import { renderCommitDetailHtml, renderWorkingTreeDiffHtml } from '@rs/diff_table';
import { renderAllChangesReviewHtml, wireStackedDiffInteractions } from '@rs/diff_review';
import { wireDiffExpandControls } from '@rs/diff_expand';
import { previewDiff } from '@rs/viewer';
import { state } from '@rs/state';
import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('highlight: overlays intraline marks cleanly atop semantic syntax spans without XSS', () => {
  const html = renderSemanticLineHtml(
    'let count = old_val + "<script>";',
    [[0, 3, 1], [12, 7, 7], [22, 10, 3]],
    0,
    [[12, 7], [23, 8]],
  );
  assert(html.includes('<span class="hl-kw">let</span>'));
  assert(html.includes('<mark class="rs-diff-intra"><span class="hl-prop">old_val</span></mark>'));
  assert(html.includes('&lt;script&gt;'));
  assert(!html.includes('<script>'));
});

Deno.test('diff_split: renders side-by-side split table pairing del/add blocks with intraline and fillers', () => {
  const lines = [
    '@@ -10,3 +10,4 @@ fn demo()',
    ' let keep = 1;',
    '-let x = old_val;',
    '+let x = new_val;',
    '+let extra = 2;',
    ' return x;',
  ];
  const highlight = {
    language: 'Rust',
    lines: [[], [[1, 3, 1]], [[1, 3, 1]], [[1, 3, 1]], [[1, 3, 1]], []],
    intraline: [[], [], [[9, 7]], [[9, 7]], [], []],
  };
  const model = parseDiffTableModel(lines, highlight, [0, 1, 2, 3, 4, 5]);
  const splitHtml = renderSplitDiffTableFromModel(model, { path: 'src/lib.rs' });
  assert(splitHtml.includes('rs-diff-table rs-diff-split'));
  assert(
    splitHtml.includes(
      '<colgroup><col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code"><col class="rs-split-col-ln"><col class="rs-split-col-sign"><col class="rs-split-col-code"></colgroup><tbody>',
    ),
  );
  assert(splitHtml.includes('data-expand-path="src/lib.rs"'));
  assert(splitHtml.includes('data-gap-start="1" data-gap-end="9"'));
  assert(splitHtml.includes('data-after-line="13"'));
  assert(splitHtml.includes('<mark class="rs-diff-intra">old_val</mark>'));
  assert(splitHtml.includes('<mark class="rs-diff-intra">new_val</mark>'));
  assert(splitHtml.includes('rs-diff-empty'));

  const unifiedHtml = renderUnifiedDiffTableFromModel(model, { path: 'src/lib.rs' });
  assert(unifiedHtml.includes('data-expand-dir="all"'));
  assert(unifiedHtml.includes('Expand 9'));
});

Deno.test('diff_split & diff_table: layout preference persists and toggles emit in commit & diff HTML', () => {
  const store = new Map<string, string>();
  withBrowserEnv(
    {
      document: makeMockDocument(),
      localStorage: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => {
          store.set(k, v);
        },
        removeItem: (k: string) => {
          store.delete(k);
        },
      } as unknown as Storage,
    },
    () => {
      setPreferredDiffLayout('split');
      assertStrictEqual(getPreferredDiffLayout(), 'split');
      const toggle = renderDiffLayoutToggleHtml('split');
      assert(toggle.includes('data-diff-layout="split"'));
      assert(toggle.includes('aria-pressed="true"'));

      const diff = 'diff --git a/src/a.rs b/src/a.rs\n@@ -12,1 +12,1 @@\n-old\n+new\n';
      const wtHtml = renderWorkingTreeDiffHtml(diff, null, false, 'split', 'src/a.rs');
      assert(wtHtml.includes('rs-diff-split'));
      assert(wtHtml.includes('data-expand-path="src/a.rs"'));
      assert(!wtHtml.includes('rs-diff-file-hdr'));
      const commitHtml = renderCommitDetailHtml(
        {
          hash: 'abcdef123456',
          short_hash: 'abcdef1',
          subject: 'update a.rs',
          parents: ['1111111'],
          diff,
          files: [{ path: 'src/a.rs', added: 1, removed: 1, status: 'M' }],
        },
        'abcdef123456',
        'split',
      );
      assert(commitHtml.includes('rs-diff-layout-toggle'));
      assert(commitHtml.includes('data-expand-ref="abcdef123456"'));
      assert(commitHtml.includes('data-expand-root="1"'));
      setPreferredDiffLayout('unified');
    },
  );
});

Deno.test('diff_expand: clicking expand button fetches /workspace/diff-context and splices rows', async () => {
  resetAllClientState();
  const doc = makeMockDocument();
  const fetchedUrls: string[] = [];
  const insertedHtml: Array<{ pos: string; html: string }> = [];

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient(
      {
        get: <T>(url: string) => {
          fetchedUrls.push(url);
          return Promise.resolve({
            path: 'src/a.rs',
            start_line: 1,
            end_line: 3,
            total_lines: 20,
            lines: ['// line 1', 'fn a() {}', 'let x = 1;'],
            highlight: { language: 'Rust', lines: [[[0, 9, 4]], [[0, 2, 1]], [[0, 3, 1]]] },
          } as T);
        },
      },
      async () => {
        state.cwd = '/repo';
        const container = makeMockEl('div');
        const tbody = makeMockEl('tbody');
        const hunkRow = makeMockEl('tr');
        hunkRow.className = 'rs-diff-tr hunk';
        hunkRow.dataset.expandPath = 'src/a.rs';
        hunkRow.dataset.expandMode = 'unified';
        hunkRow.dataset.expandSide = 'new';
        hunkRow.dataset.expandDelta = '0';
        hunkRow.dataset.gapStart = '1';
        hunkRow.dataset.gapEnd = '3';
        (hunkRow as unknown as {
          insertAdjacentHTML: (pos: string, html: string) => void;
        }).insertAdjacentHTML = (pos, html) => {
          insertedHtml.push({ pos, html });
        };
        const btn = makeMockEl('button');
        btn.className = 'rs-diff-expand-btn';
        btn.dataset.expandDir = 'all';
        hunkRow.appendChild(btn);
        tbody.appendChild(hunkRow);
        container.appendChild(tbody);
        doc.body.appendChild(container);

        // Wiring twice must not register duplicate click handlers.
        wireDiffExpandControls(container as unknown as HTMLElement, '/repo');
        wireDiffExpandControls(container as unknown as HTMLElement, '/repo');

        container.dispatchEvent({
          type: 'click',
          target: btn,
          preventDefault() {},
          stopPropagation() {},
        });
        await Promise.resolve();
        await Promise.resolve();

        assertStrictEqual(fetchedUrls.length, 1);
        assert((fetchedUrls[0] ?? '').includes('/workspace/diff-context?'));
        assert((fetchedUrls[0] ?? '').includes('start=1&end=3'));
        assertStrictEqual(insertedHtml.length, 1);
        assertStrictEqual(insertedHtml[0]?.pos, 'beforebegin');
        assert((insertedHtml[0]?.html ?? '').includes('rs-diff-ctx-expanded'));
        assert((insertedHtml[0]?.html ?? '').includes('<span class="hl-cmt">// line 1</span>'));
        assert(!tbody.children.includes(hunkRow));
      },
    );
  });
});

Deno.test('viewer: single-file diff Unified/Split toggle wires on #rs-viewer-extra-actions', async () => {
  resetAllClientState({ defaultCwd: '/repo' });
  const store = new Map<string, string>();
  const viewerDialog = makeMockEl('dialog', 'rs-viewer-dialog');
  const viewerTitle = makeMockEl('div', 'rs-viewer-title');
  const viewerSubtitle = makeMockEl('div', 'rs-viewer-subtitle');
  const viewerExtra = makeMockEl('div', 'rs-viewer-extra-actions');
  const viewerBody = makeMockEl('div', 'rs-viewer-body');
  const splitBtn = makeMockEl('button');
  splitBtn.dataset.diffLayout = 'split';
  splitBtn.setAttribute('data-diff-layout', 'split');
  viewerExtra.appendChild(splitBtn);

  const doc = makeMockDocument({
    'rs-viewer-dialog': viewerDialog,
    'rs-viewer-title': viewerTitle,
    'rs-viewer-subtitle': viewerSubtitle,
    'rs-viewer-extra-actions': viewerExtra,
    'rs-viewer-body': viewerBody,
  });

  await withBrowserEnv(
    {
      document: doc,
      localStorage: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => {
          store.set(k, v);
        },
        removeItem: (k: string) => {
          store.delete(k);
        },
      } as unknown as Storage,
    },
    async () => {
      await withApiClient(
        {
          get: <T>() =>
            Promise.resolve({
              path: 'src/a.rs',
              diff: 'diff --git a/src/a.rs b/src/a.rs\n@@ -2,1 +2,1 @@\n-old\n+new\n',
            } as T),
        },
        async () => {
          await previewDiff('src/a.rs');
          assert(viewerExtra.innerHTML.includes('data-diff-layout="split"'));
          assert(!viewerBody.innerHTML.includes('rs-diff-split'));
          assert(typeof splitBtn.onclick === 'function');
          splitBtn.onclick?.({ preventDefault() {} });
          assertStrictEqual(store.get('rs-diff-layout'), 'split');
          assert(viewerBody.innerHTML.includes('rs-diff-split'));
        },
      );
    },
  );
});

Deno.test('diff_split & diff_review: zero-count hunks, deleted files, fallbackPath, and truncation bounds', () => {
  // Pure-add (-U0): @@ -9,0 +10,3 @@ -> gap 1..9 with delta 0, bottom after 12 with delta -3.
  const pureAdd = parseDiffTableModel(
    ['@@ -9,0 +10,3 @@', '+a', '+b', '+c'],
    null,
    null,
  );
  const pureAddHtml = renderUnifiedDiffTableFromModel(pureAdd, { path: 'a.rs' });
  assert(pureAddHtml.includes('data-expand-delta="0" data-gap-start="1" data-gap-end="9"'));
  assert(pureAddHtml.includes('data-expand-delta="-3" data-after-line="12"'));

  // Pure-del (-U0): @@ -10,3 +9,0 @@ then @@ -50,1 +47,1 @@.
  const pureDelMulti = parseDiffTableModel(
    ['@@ -10,3 +9,0 @@', '-d1', '-d2', '-d3', '@@ -50,1 +47,1 @@', '-old', '+new'],
    null,
    null,
  );
  const pureDelMultiHtml = renderUnifiedDiffTableFromModel(pureDelMulti, { path: 'a.rs' });
  assert(pureDelMultiHtml.includes('data-expand-delta="0" data-gap-start="1" data-gap-end="9"'));
  assert(pureDelMultiHtml.includes('data-expand-delta="3" data-gap-start="10" data-gap-end="46"'));

  // Pure-del sole hunk keeps bottom expand at afterLine=9 with delta=+3.
  const pureDelSole = parseDiffTableModel(
    ['@@ -10,3 +9,0 @@', '-d1', '-d2', '-d3'],
    null,
    null,
  );
  const pureDelSoleHtml = renderUnifiedDiffTableFromModel(pureDelSole, { path: 'a.rs' });
  assert(pureDelSoleHtml.includes('data-expand-delta="3" data-after-line="9"'));

  // Mid-hunk truncated diff suppresses bottom expand.
  const cutMidHunk = parseDiffTableModel(['@@ -10,5 +10,5 @@', ' keep', '-old'], null, null);
  assert(cutMidHunk.finalHunkIncomplete);
  const cutHtml = renderUnifiedDiffTableFromModel(cutMidHunk, { path: 'a.rs' });
  assert(!cutHtml.includes('rs-diff-footer-expand'));

  // Server-truncated working-tree diff suppresses bottom expand and prefers fallbackPath.
  const wtDiff = 'diff --git a/pkg/mod.rs b/pkg/mod.rs\n@@ -10,1 +10,1 @@\n-old\n+new\n';
  const wtTruncHtml = renderWorkingTreeDiffHtml(wtDiff, null, true, 'unified', 'mod.rs');
  assert(wtTruncHtml.includes('data-expand-path="mod.rs"'));
  assert(!wtTruncHtml.includes('rs-diff-footer-expand'));

  // Deleted files disable expansion; Branch Compare uses HEAD for non-deleted files.
  const branchDiff = [
    'diff --git a/gone.rs b/gone.rs',
    'deleted file mode 100644',
    '@@ -1,2 +0,0 @@',
    '-bye1',
    '-bye2',
    'diff --git a/kept.rs b/kept.rs',
    '@@ -5,1 +5,1 @@',
    '-old',
    '+new',
  ].join('\n');
  const branchHtml = renderAllChangesReviewHtml(
    {
      mode: 'branch',
      base_ref: 'HEAD~1',
      head_ref: 'feat/a+b',
      diff: branchDiff,
      truncated: false,
      files: [
        { path: 'gone.rs', added: 0, removed: 2, status: 'D' },
        { path: 'kept.rs', added: 1, removed: 1, status: 'M' },
      ],
    },
    'test-scope',
    'unified',
  );
  assert(!branchHtml.includes('data-expand-path="gone.rs"'));
  assert(branchHtml.includes('data-expand-path="kept.rs" data-expand-ref="HEAD"'));
  assert(!branchHtml.includes('data-expand-root="1"'));
});

Deno.test('diff_expand: forwards root_relative=1 for Commit Detail repo-root paths only', async () => {
  resetAllClientState();
  const doc = makeMockDocument();
  const fetchedUrls: string[] = [];

  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient(
      {
        get: <T>(url: string) => {
          fetchedUrls.push(url);
          return Promise.resolve({
            path: 'Cargo.toml',
            start_line: 1,
            end_line: 2,
            total_lines: 10,
            lines: ['[workspace]', 'members = ["crates/redstart-server"]'],
          } as T);
        },
      },
      async () => {
        state.cwd = '/repo/crates/redstart-server';
        const container = makeMockEl('div');
        const tbody = makeMockEl('tbody');
        const hunkRow = makeMockEl('tr');
        hunkRow.className = 'rs-diff-tr hunk';
        hunkRow.dataset.expandPath = 'Cargo.toml';
        hunkRow.dataset.expandRef = 'deadbeef';
        hunkRow.dataset.expandRoot = '1';
        hunkRow.dataset.expandMode = 'unified';
        hunkRow.dataset.expandSide = 'new';
        hunkRow.dataset.expandDelta = '0';
        hunkRow.dataset.gapStart = '1';
        hunkRow.dataset.gapEnd = '2';
        (hunkRow as unknown as { insertAdjacentHTML: (pos: string, html: string) => void })
          .insertAdjacentHTML = () => {};
        const btn = makeMockEl('button');
        btn.className = 'rs-diff-expand-btn';
        btn.dataset.expandDir = 'all';
        hunkRow.appendChild(btn);
        tbody.appendChild(hunkRow);
        container.appendChild(tbody);
        doc.body.appendChild(container);

        wireDiffExpandControls(container as unknown as HTMLElement, '/repo/crates/redstart-server');
        container.dispatchEvent({
          type: 'click',
          target: btn,
          preventDefault() {},
          stopPropagation() {},
        });
        await Promise.resolve();
        await Promise.resolve();

        assertStrictEqual(fetchedUrls.length, 1);
        assert((fetchedUrls[0] ?? '').includes('ref=deadbeef'));
        assert((fetchedUrls[0] ?? '').includes('&root_relative=1'));
      },
    );
  });
});

Deno.test('diff_review: Commit Detail restores Viewed checkboxes, collapse state, and progress on layout toggle', () => {
  resetAllClientState();
  const buildCommitDom = () => {
    const body = makeMockEl('div');
    const progress = makeMockEl('span', 'rs-viewed-progress');
    body.appendChild(progress);

    const card1 = makeMockEl('details', 'rs-diff-file-0');
    card1.className = 'rs-diff-file';
    (card1 as unknown as { open: boolean }).open = true;
    const cb1 = makeMockEl('input');
    cb1.className = 'rs-viewed-cb';
    cb1.dataset.viewedKey = 'commit:abc999:src/a.rs';
    card1.appendChild(cb1);

    const card2 = makeMockEl('details', 'rs-diff-file-1');
    card2.className = 'rs-diff-file';
    (card2 as unknown as { open: boolean }).open = true;
    const cb2 = makeMockEl('input');
    cb2.className = 'rs-viewed-cb';
    cb2.dataset.viewedKey = 'commit:abc999:src/b.rs';
    card2.appendChild(cb2);

    body.appendChild(card1);
    body.appendChild(card2);
    return { body, progress, card1, cb1, card2, cb2 };
  };

  // Initial Unified render: user marks first file as Viewed.
  const first = buildCommitDom();
  wireStackedDiffInteractions(first.body as unknown as HTMLElement, () => {});
  assertStrictEqual(first.progress.textContent, '0/2 viewed');
  first.cb1.checked = true;
  first.cb1.onchange?.({});
  assertStrictEqual(first.progress.textContent, '1/2 viewed');
  assertStrictEqual((first.card1 as unknown as { open: boolean }).open, false);

  // Re-render Commit Detail in Split layout (fresh unchecked DOM): Viewed state must persist.
  const second = buildCommitDom();
  assertStrictEqual(second.cb1.checked, false);
  wireStackedDiffInteractions(second.body as unknown as HTMLElement, () => {});
  assertStrictEqual(second.cb1.checked, true);
  assertStrictEqual(second.cb2.checked, false);
  assertStrictEqual((second.card1 as unknown as { open: boolean }).open, false);
  assert(second.card1.classList.contains('is-viewed'));
  assertStrictEqual((second.card2 as unknown as { open: boolean }).open, true);
  assertStrictEqual(second.progress.textContent, '1/2 viewed');
});
