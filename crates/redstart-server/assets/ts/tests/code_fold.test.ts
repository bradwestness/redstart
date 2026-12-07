/// <reference lib="deno.ns" />
import {
  applyFoldActionToTable,
  computeHiddenRows,
  FOLD_KIND,
  mapDiffFoldsToSplitRows,
  mapDiffFoldsToUnifiedRows,
  normalizeClientFolds,
  wireFoldableTables,
} from '@rs/code_fold';
import { renderFoldableFileHtml } from '@rs/code_viewer';
import { wireDiffExpandControls } from '@rs/diff_expand';
import {
  parseDiffTableModel,
  renderSplitDiffTableFromModel,
  renderUnifiedDiffTableFromModel,
} from '@rs/diff_split';
import { state } from '@rs/state';
import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('code_fold: normalizes, drops crossing folds, and computes nested visibility', () => {
  const folds = normalizeClientFolds(
    [
      [0, 10, FOLD_KIND.REGION],
      [2, 5, FOLD_KIND.REGION],
      [4, 8, FOLD_KIND.REGION], // crosses [2, 5] -> dropped
      [12, 15, FOLD_KIND.COMMENT], // out of bounds for 12 lines -> dropped
      [0, 8, FOLD_KIND.COMMENT], // duplicate start 0 -> REGION wins
    ],
    12,
  );
  assertStrictEqual(folds.length, 2);
  assertStrictEqual(folds[0]?.start, 0);
  assertStrictEqual(folds[0]?.end, 10);
  assertStrictEqual(folds[1]?.start, 2);
  assertStrictEqual(folds[1]?.end, 5);

  const innerCollapsed = computeHiddenRows(12, folds, new Set([2]));
  assertStrictEqual(innerCollapsed[2], false);
  assertStrictEqual(innerCollapsed[3], true);
  assertStrictEqual(innerCollapsed[5], true);
  assertStrictEqual(innerCollapsed[6], false);

  const outerCollapsed = computeHiddenRows(12, folds, new Set([0, 2]));
  assertStrictEqual(outerCollapsed[0], false);
  assertStrictEqual(outerCollapsed[1], true);
  assertStrictEqual(outerCollapsed[10], true);
  assertStrictEqual(outerCollapsed[11], false);
});

Deno.test('code_viewer: renders line numbers, fold buttons, toolbar, and full-source copy', () => {
  const code = 'fn demo() {\n  let x = 1;\n  let y = 2;\n  x + y\n}';
  const html = renderFoldableFileHtml('rs', code, {
    language: 'Rust',
    lines: [[[0, 2, 1]], [[2, 3, 1]], [[2, 3, 1]], [], []],
    folds: [[0, 4, FOLD_KIND.REGION]],
  });
  assert(html.includes('rs-file-viewer'));
  assert(html.includes('data-fold-action="fold-all"'));
  assert(html.includes('data-fold-action="unfold-all"'));
  assert(html.includes('data-fold-idx="0" data-fold-end="4" data-fold-kind="0"'));
  assert(html.includes('rs-fold-btn'));
  assert(html.includes('rs-fold-pill'));
  assert(html.includes(`data-code="${encodeURIComponent(code)}"`));
});

Deno.test('code_fold: maps diff folds to unified and split tables cleanly', () => {
  const lines = [
    '@@ -1,4 +1,4 @@',
    ' fn demo() {',
    '-  old();',
    '+  next();',
    ' }',
  ];
  const highlight = {
    language: 'Rust',
    lines: [[], [], [], [], []],
    folds: [
      [0, 4, FOLD_KIND.HUNK],
      [1, 4, FOLD_KIND.REGION],
    ],
  };
  const model = parseDiffTableModel(lines, highlight, [0, 1, 2, 3, 4]);
  const unifiedFolds = mapDiffFoldsToUnifiedRows(model.rows, highlight.folds);
  assertStrictEqual(unifiedFolds.length, 2);
  assertStrictEqual(unifiedFolds[0]?.kind, FOLD_KIND.HUNK);
  assertStrictEqual(unifiedFolds[1]?.start, 1);
  assertStrictEqual(unifiedFolds[1]?.end, 4);

  const unifiedHtml = renderUnifiedDiffTableFromModel(model, null);
  assert(unifiedHtml.includes('rs-fold-table rs-has-folds'));
  assert(unifiedHtml.includes('data-fold-idx="0" data-fold-end="4" data-fold-kind="3"'));
  assert(unifiedHtml.includes('data-fold-idx="1" data-fold-end="4" data-fold-kind="0"'));

  const splitHtml = renderSplitDiffTableFromModel(model, null);
  assert(splitHtml.includes('rs-diff-table rs-diff-split rs-fold-table rs-has-folds'));
  // In split view, del+add collapse into one row, so total split rows = 4 (0..3).
  assert(splitHtml.includes('data-fold-idx="0" data-fold-end="3" data-fold-kind="3"'));
  assert(splitHtml.includes('data-fold-idx="1" data-fold-end="3" data-fold-kind="0"'));

  // Split projection drops a non-hunk fold that would bisect a paired del/add row.
  const bisected = mapDiffFoldsToSplitRows(
    [
      { origIndices: [0], isHunk: true },
      { origIndices: [1, 2], isHunk: false },
      { origIndices: [3], isHunk: false },
    ],
    [[2, 3, FOLD_KIND.REGION]],
  );
  assertStrictEqual(bisected.length, 0);
});

Deno.test('code_fold: wireFoldableTables toggles nested folds and fold-all/unfold-all actions', () => {
  const container = makeMockEl('div');
  const table = makeMockEl('table');
  table.classList.add('rs-fold-table');
  const tbody = makeMockEl('tbody');

  const rows: ReturnType<typeof makeMockEl>[] = [];
  for (let i = 0; i < 6; i++) {
    const tr = makeMockEl('tr');
    tr.dataset.foldIdx = String(i);
    if (i === 0) {
      tr.dataset.foldEnd = '5';
      tr.dataset.foldKind = String(FOLD_KIND.REGION);
      const btn = makeMockEl('button');
      btn.classList.add('rs-fold-btn');
      btn.dataset.foldToggle = '0';
      const pill = makeMockEl('button');
      pill.classList.add('rs-fold-pill');
      pill.dataset.foldToggle = '0';
      pill.hidden = true;
      tr.appendChild(btn);
      tr.appendChild(pill);
    } else if (i === 1) {
      tr.dataset.foldEnd = '3';
      tr.dataset.foldKind = String(FOLD_KIND.COMMENT);
      const btn = makeMockEl('button');
      btn.classList.add('rs-fold-btn');
      btn.dataset.foldToggle = '1';
      const pill = makeMockEl('button');
      pill.classList.add('rs-fold-pill');
      pill.dataset.foldToggle = '1';
      pill.hidden = true;
      tr.appendChild(btn);
      tr.appendChild(pill);
    }
    rows.push(tr);
    tbody.appendChild(tr);
  }
  table.appendChild(tbody);
  container.appendChild(table);

  wireFoldableTables(container as unknown as HTMLElement);
  const innerBtn = rows[1]!.children[0]!;
  container.dispatchEvent({
    type: 'click',
    target: innerBtn,
    preventDefault() {},
    stopPropagation() {},
  });
  assert(!rows[1]!.classList.contains('rs-fold-hidden'));
  assert(rows[2]!.classList.contains('rs-fold-hidden'));
  assert(rows[3]!.classList.contains('rs-fold-hidden'));
  assert(!rows[4]!.classList.contains('rs-fold-hidden'));
  assertStrictEqual(rows[1]!.children[1]!.hidden, false);

  // Collapse outer, then expand outer: inner fold stays collapsed!
  const outerBtn = rows[0]!.children[0]!;
  container.dispatchEvent({
    type: 'click',
    target: outerBtn,
    preventDefault() {},
    stopPropagation() {},
  });
  assert(rows[1]!.classList.contains('rs-fold-hidden'));
  assert(rows[5]!.classList.contains('rs-fold-hidden'));

  container.dispatchEvent({
    type: 'click',
    target: outerBtn,
    preventDefault() {},
    stopPropagation() {},
  });
  assert(!rows[1]!.classList.contains('rs-fold-hidden'));
  assert(rows[2]!.classList.contains('rs-fold-hidden'));
  assert(!rows[4]!.classList.contains('rs-fold-hidden'));

  applyFoldActionToTable(table as unknown as HTMLTableElement, 'unfold-all');
  assert(!rows[2]!.classList.contains('rs-fold-hidden'));
});

Deno.test('code_fold: rejects non-numeric malformed fold tuples and caps oversized payloads', () => {
  const malformed = [
    [null, 5, 0],
    ['', 5, 0],
    [false, true, 0],
    [[], 5, 0],
    [0, 5, null],
    [0, 5, '0'],
    [Number.NaN, 5, 0],
    [0, Number.POSITIVE_INFINITY, 0],
  ] as unknown as readonly (readonly number[])[];

  assertStrictEqual(normalizeClientFolds(malformed, 10).length, 0);

  const unifiedRows = Array.from({ length: 10 }, (_, i) => ({ origLineIdx: i }));
  assertStrictEqual(mapDiffFoldsToUnifiedRows(unifiedRows, malformed).length, 0);

  const splitRows = Array.from({ length: 10 }, (_, i) => ({
    origIndices: [i],
    isHunk: i === 0,
  }));
  assertStrictEqual(mapDiffFoldsToSplitRows(splitRows, malformed).length, 0);

  // Oversized valid fold list is capped at MAX_CLIENT_FOLDS (2048).
  const manyValid: number[][] = [];
  for (let i = 0; i < 3000; i++) {
    manyValid.push([i * 2, i * 2 + 1, FOLD_KIND.REGION]);
  }
  const capped = normalizeClientFolds(manyValid, 7000);
  assertStrictEqual(capped.length, 2048);

  // Adversarial oversized payload against a large split diff stays bounded and fast.
  const largeSplit = Array.from({ length: 6000 }, (_, i) => ({
    origIndices: [i],
    isHunk: i === 0,
  }));
  const adversarial = Array.from({ length: 50000 }, () => [0, 999999, FOLD_KIND.REGION]);
  const mapped = mapDiffFoldsToSplitRows(largeSplit, adversarial);
  assertStrictEqual(mapped.length, 1);
  assertStrictEqual(mapped[0]?.start, 0);
  assertStrictEqual(mapped[0]?.end, 5999);
});

Deno.test('code_fold: split-diff projection includes trailing deleted rows and checks intermediate pairs', () => {
  const lines = [
    '@@ -1,4 +1,2 @@',
    '-del 1',
    '-del 2',
    '-del 3',
    '-del 4',
    '+add 1',
    '+add 2',
  ];
  const highlight = {
    language: 'Rust',
    lines: [[], [], [], [], [], [], []],
    folds: [[0, 6, FOLD_KIND.HUNK]],
  };
  const model = parseDiffTableModel(lines, highlight, [0, 1, 2, 3, 4, 5, 6]);
  const splitHtml = renderSplitDiffTableFromModel(model, null);
  // Split rows: 0=[0], 1=[1,5], 2=[2,6], 3=[3], 4=[4]. Hunk fold must span 0..4 (4 hidden lines).
  assert(splitHtml.includes('data-fold-idx="0" data-fold-end="4" data-fold-kind="3"'));
  assert(splitHtml.includes('… 4 lines hidden'));

  // Non-hunk REGION fold covering a block where dels > adds includes all trailing unpaired dels.
  const regionWithTrailingDels = mapDiffFoldsToSplitRows(
    [
      { origIndices: [0], isHunk: true },
      { origIndices: [1, 5], isHunk: false },
      { origIndices: [2, 6], isHunk: false },
      { origIndices: [3], isHunk: false },
      { origIndices: [4], isHunk: false },
      { origIndices: [7], isHunk: false },
    ],
    [[1, 6, FOLD_KIND.REGION]],
  );
  assertStrictEqual(regionWithTrailingDels.length, 1);
  assertStrictEqual(regionWithTrailingDels[0]?.start, 1);
  assertStrictEqual(regionWithTrailingDels[0]?.end, 4);

  // Non-hunk REGION fold must be dropped if an intermediate row pairs an index outside [start, end].
  const intermediateBisect = mapDiffFoldsToSplitRows(
    [
      { origIndices: [0], isHunk: true },
      { origIndices: [1], isHunk: false },
      { origIndices: [2, 8], isHunk: false }, // 8 is outside [1, 5]
      { origIndices: [3], isHunk: false },
      { origIndices: [5], isHunk: false },
    ],
    [[1, 5, FOLD_KIND.REGION]],
  );
  assertStrictEqual(intermediateBisect.length, 0);
});

Deno.test('code_fold + diff_expand: fully expanding a collapsed hunk unfolds its body and keeps inner folds', async () => {
  resetAllClientState();
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    await withApiClient(
      {
        get: <T>() =>
          Promise.resolve({
            path: 'src/a.rs',
            start_line: 1,
            end_line: 3,
            total_lines: 20,
            lines: ['// line 1', '// line 2', '// line 3'],
            highlight: { language: 'Rust', lines: [[], [], []] },
          } as T),
      },
      async () => {
        state.cwd = '/repo';
        const container = makeMockEl('div');
        const table = makeMockEl('table');
        table.classList.add('rs-diff-table', 'rs-fold-table', 'rs-has-folds');
        const tbody = makeMockEl('tbody');

        const hunkRow = makeMockEl('tr');
        hunkRow.className = 'rs-diff-tr hunk';
        hunkRow.dataset.foldIdx = '0';
        hunkRow.dataset.foldEnd = '4';
        hunkRow.dataset.foldKind = String(FOLD_KIND.HUNK);
        hunkRow.dataset.expandPath = 'src/a.rs';
        hunkRow.dataset.expandMode = 'unified';
        hunkRow.dataset.expandSide = 'new';
        hunkRow.dataset.expandDelta = '0';
        hunkRow.dataset.gapStart = '1';
        hunkRow.dataset.gapEnd = '3';
        (hunkRow as unknown as {
          insertAdjacentHTML: (pos: string, html: string) => void;
        }).insertAdjacentHTML = () => {};
        const hunkFoldBtn = makeMockEl('button');
        hunkFoldBtn.classList.add('rs-fold-btn');
        hunkFoldBtn.dataset.foldToggle = '0';
        const expandBtn = makeMockEl('button');
        expandBtn.className = 'rs-diff-expand-btn';
        expandBtn.dataset.expandDir = 'all';
        hunkRow.appendChild(hunkFoldBtn);
        hunkRow.appendChild(expandBtn);
        tbody.appendChild(hunkRow);

        const bodyRows: ReturnType<typeof makeMockEl>[] = [];
        for (let i = 1; i <= 4; i++) {
          const tr = makeMockEl('tr');
          tr.className = 'rs-diff-tr';
          tr.dataset.foldIdx = String(i);
          if (i === 2) {
            tr.dataset.foldEnd = '3';
            tr.dataset.foldKind = String(FOLD_KIND.REGION);
            const innerBtn = makeMockEl('button');
            innerBtn.classList.add('rs-fold-btn');
            innerBtn.dataset.foldToggle = '2';
            tr.appendChild(innerBtn);
          }
          bodyRows.push(tr);
          tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        container.appendChild(table);

        wireFoldableTables(container as unknown as HTMLElement);
        wireDiffExpandControls(container as unknown as HTMLElement, '/repo');

        // Collapse inner fold (row 2..3), then collapse outer hunk (row 0..4).
        const innerBtn = bodyRows[1]!.children[0]!;
        container.dispatchEvent({
          type: 'click',
          target: innerBtn,
          preventDefault() {},
          stopPropagation() {},
        });
        container.dispatchEvent({
          type: 'click',
          target: hunkFoldBtn,
          preventDefault() {},
          stopPropagation() {},
        });
        assert(bodyRows[0]!.classList.contains('rs-fold-hidden'));
        assert(bodyRows[1]!.classList.contains('rs-fold-hidden'));
        assert(bodyRows[2]!.classList.contains('rs-fold-hidden'));
        assert(bodyRows[3]!.classList.contains('rs-fold-hidden'));

        // Exhaust the gap on the collapsed hunk row; hunkRow is removed and hunk body must unfold.
        container.dispatchEvent({
          type: 'click',
          target: expandBtn,
          preventDefault() {},
          stopPropagation() {},
        });
        await Promise.resolve();
        await Promise.resolve();

        assertStrictEqual(hunkRow.removed, true);
        assert(!bodyRows[0]!.classList.contains('rs-fold-hidden'));
        assert(!bodyRows[1]!.classList.contains('rs-fold-hidden'));
        assert(bodyRows[2]!.classList.contains('rs-fold-hidden')); // inner fold preserved
        assert(!bodyRows[3]!.classList.contains('rs-fold-hidden'));
      },
    );
  });
});
