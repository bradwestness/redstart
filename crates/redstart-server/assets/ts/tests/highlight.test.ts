/// <reference lib="deno.ns" />
import { parseUnifiedDiffFiles, renderStructuredDiffTable } from '@rs/diff_table';
import { $, escapeHtml } from '@rs/dom';
import {
  HL_ERROR_CACHE_MAX,
  renderSemanticBlockHtml,
  renderSemanticLineHtml,
  requestHostHighlight,
} from '@rs/highlight';
import { getHighlightCacheStatsForTest } from '@rs/highlight_cache';
import { renderCodeCard } from '@rs/markdown';
import {
  applySvgCardView,
  hydrateSvgCard,
  patchSvgCardInPlace,
  type SvgCardElement,
} from '@rs/svg_cards';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function makeMockSvgCard(
  id: string,
  kind: string,
  src: string,
  complete: boolean,
): { card: MockElement; codeEl: MockElement } {
  const codeEl = makeMockEl('code');
  codeEl.innerHTML = escapeHtml(src);
  const preEl = makeMockEl('pre');
  Object.defineProperty(preEl, 'innerHTML', {
    get(): string {
      return `<code>${codeEl.innerHTML}</code>`;
    },
    set(v: string) {
      codeEl.innerHTML = v.replace(/^<code>|<\/code>$/g, '');
    },
    configurable: true,
  });
  const stage = makeMockEl('div');
  stage.hidden = true;
  const srcWrap = makeMockEl('div');
  srcWrap.hidden = false;
  const toggleBtn = makeMockEl('button');
  toggleBtn.hidden = true;
  const dlBtn = makeMockEl('button');
  dlBtn.hidden = true;
  const copyBtn = makeMockEl('button');
  copyBtn.dataset.code = encodeURIComponent(src);
  const hdrSpan = makeMockEl('span');
  hdrSpan.textContent = kind;
  const img = makeMockEl('img');
  img.alt = '';
  img.src = '';

  const bySel: Record<string, MockElement> = {
    '.rs-svg-stage': stage,
    '.rs-svg-source': srcWrap,
    '.rs-svg-source pre': preEl,
    '.rs-svg-source pre code': codeEl,
    '.rs-svg-toggle': toggleBtn,
    '.rs-svg-dl': dlBtn,
    '.rs-copy-code': copyBtn,
    '.rs-svg-kind-lbl': hdrSpan,
    '.rs-rendered-svg': img,
  };

  const card = makeMockEl('div', id);
  card.classList.add('rs-svg-card', 'rs-code-card');
  card.dataset.svgKind = kind;
  card.dataset.svgSource = encodeURIComponent(src);
  card.dataset.svgComplete = complete ? '1' : '0';
  card.outerHTML = `<div data-k="${kind}" data-c="${complete ? 1 : 0}">${src}</div>`;
  card.querySelector = (sel: string) => bySel[sel] ?? null;
  return { card, codeEl };
}

Deno.test('highlight: renders semantic spans, escapes XSS, shifts diff offsets, and dedupes fetches', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok' });
  let fetchCalls = 0;

  try {
    await withBrowserEnv(
      {
        fetch: (): Promise<Response> => {
          fetchCalls += 1;
          return Promise.resolve(
            jsonResponse({
              language: 'Rust',
              lines: [[[0, 2, 1], [3, 4, 8], [10, 4, 3]]],
            }),
          );
        },
      },
      async () => {
        // 1. UTF-16 offset + XSS escaping + unknown token fallback
        const xssLine = 'fn <img onerror=1>() // 🦀 ok';
        const html = renderSemanticLineHtml(xssLine, [
          [0, 2, 1],
          [3, 15, 999],
          [21, 8, 4],
        ]);
        assert(html.includes('<span class="hl-kw">fn</span>'));
        assert(html.includes('&lt;img onerror=1&gt;'), 'must escape HTML inside spans');
        assert(!html.includes('<img'), 'must never allow raw HTML injection');
        assert(html.includes('<span class="hl-cmt">// 🦀 ok</span>'));

        // 2. Diff shiftUtf16 + inline highlight in diff_table
        const rawDiff = 'diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n+fn x() {}';
        const parsed = parseUnifiedDiffFiles(rawDiff);
        assertStrictEqual(parsed.length, 1);
        const first = parsed[0];
        assert(first !== undefined);
        assertDeepEqual(Array.from(first.lineIndices), [1, 2]);
        const diffTable = renderStructuredDiffTable(
          first.lines,
          { language: 'Rust', lines: [[], [[0, 11, 12]], [[0, 1, 10], [1, 2, 1]]] },
          first.lineIndices,
        );
        assert(
          diffTable.includes('<span class="hl-kw">fn</span>'),
          'diff cell should apply shifted semantic span',
        );

        // 3. Cached & deduplicated requestHostHighlight
        const [a, b] = await Promise.all([
          requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' }),
          requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' }),
        ]);
        assertStrictEqual(
          fetchCalls,
          1,
          'concurrent identical highlight requests must deduplicate',
        );
        assert(a !== null);
        assertStrictEqual(a.language, 'Rust');
        assertDeepEqual(a, b);
        const c = await requestHostHighlight({ code: 'fn main() "ok"', language: 'rust' });
        assertStrictEqual(fetchCalls, 1, 'cached highlight must not refetch');
        assert(c !== null);
        assertStrictEqual(c.language, 'Rust');
      },
    );
  } finally {
    resetAllClientState();
  }
});

Deno.test('highlight & diff round-1 regressions: in-hunk ---/+++, diff sniffing, streaming SVG, error cache TTL', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok' });
  let hlFetchCalls = 0;
  let hlShouldFail = false;
  let fakeNow = 1_000_000;
  const origDateNow = Date.now;
  Date.now = () => fakeNow;

  const elements: Record<string, MockElement> = {};
  const mockDoc = makeMockDocument(elements);

  function registerSvgCard(
    id: string,
    kind: string,
    src: string,
    complete: boolean,
  ): { card: SvgCardElement; codeEl: MockElement } {
    const built = makeMockSvgCard(id, kind, src, complete);
    elements[id] = built.card;
    const card = $<SvgCardElement>(id);
    assert(card !== null);
    return { card, codeEl: built.codeEl };
  }

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        fetch: (input: string | URL | Request): Promise<Response> => {
          const url = typeof input === 'string'
            ? input
            : input instanceof URL
            ? input.href
            : input.url;
          if (url.includes('/api/render/svg')) {
            return Promise.resolve(
              new Response('<svg xmlns="http://www.w3.org/2000/svg"></svg>', {
                status: 200,
                headers: { 'Content-Type': 'image/svg+xml' },
              }),
            );
          }
          hlFetchCalls += 1;
          if (hlShouldFail) return Promise.resolve(new Response('', { status: 503 }));
          return Promise.resolve(jsonResponse({ language: 'XML', lines: [[[0, 4, 6]]] }));
        },
      },
      async () => {
        // 1. parseUnifiedDiffFiles & renderStructuredDiffTable keep in-hunk `--- ` and `+++ ` lines
        const sqlDiff = [
          'diff --git a/query.sql b/query.sql',
          'index 111..222 100644',
          '--- a/query.sql',
          '+++ b/query.sql',
          '@@ -1,3 +1,3 @@',
          ' SELECT 1',
          '--- old comment',
          '+++ new line',
          ' FROM dual',
        ].join('\n');
        const parsed = parseUnifiedDiffFiles(sqlDiff);
        assertStrictEqual(parsed.length, 1);
        const file = parsed[0];
        assert(file !== undefined);
        assertStrictEqual(file.removed, 1, 'in-hunk `--- ` must be counted as removed');
        assertStrictEqual(file.added, 1, 'in-hunk `+++ ` must be counted as added');
        assert(file.lines.includes('--- old comment'), 'in-hunk `--- ` must NOT be dropped');
        assert(file.lines.includes('+++ new line'), 'in-hunk `+++ ` must NOT be dropped');
        const tableHtml = renderStructuredDiffTable(file.lines);
        assert(
          tableHtml.includes('-- old comment'),
          'rendered diff table must contain deleted comment',
        );
        assert(
          tableHtml.includes('<td class="rs-diff-ln">3</td><td class="rs-diff-ln">3</td>'),
          'old/new line numbers must stay aligned after `--- `',
        );

        const blockHtml = renderSemanticBlockHtml('@@ -1,2 +1,2 @@\n----\n+++i', null, true);
        assert(blockHtml.includes('<span class="rs-diff-line del">----</span>'));
        assert(blockHtml.includes('<span class="rs-diff-line add">+++i</span>'));

        // 2. renderCodeCard must not classify explicit markdown or isDiffOverride=false as diff
        const mdCard = renderCodeCard('markdown', '# Title\n@@ -1 +1 @@\n- bullet', true, null);
        assert(
          mdCard.includes('data-hl-diff="0"'),
          'explicit markdown fence must not sniff as diff',
        );
        const fileCard = renderCodeCard('', '@@ -1 +1 @@\n- bullet', true, null, false);
        assert(
          fileCard.includes('data-hl-diff="0"'),
          'explicit isDiffOverride=false must not sniff as diff',
        );
        const untaggedDiffCard = renderCodeCard('', '@@ -1 +1 @@\n-old\n+new', true, null);
        assert(
          untaggedDiffCard.includes('data-hl-diff="1"'),
          'untagged diff fence must still sniff as diff',
        );

        // 3. Streaming SVG cards do not call /api/highlight; patch preserves highlighted source
        const streaming = registerSvgCard('svg-cur', 'svg', '<svg><rect', false);
        hydrateSvgCard(streaming.card);
        const nextIncomplete = registerSvgCard('svg-next-1', 'svg', '<svg><rect/></svg>', false);
        patchSvgCardInPlace(streaming.card, nextIncomplete.card);
        assertStrictEqual(
          hlFetchCalls,
          0,
          'incomplete streaming SVG card must fire zero /api/highlight calls',
        );

        const nextComplete = registerSvgCard('svg-next-2', 'svg', '<svg><rect/></svg>', true);
        patchSvgCardInPlace(streaming.card, nextComplete.card);
        await flushAsync();
        streaming.card.dataset.svgMode = 'source';
        applySvgCardView(streaming.card);
        await flushAsync();
        assertStrictEqual(
          hlFetchCalls,
          1,
          'completed SVG card in source mode should highlight once',
        );
        const highlightedHtml = streaming.codeEl.innerHTML;
        assert(highlightedHtml.includes('hl-ann'), 'SVG source should be highlighted');

        const nextUnchanged = registerSvgCard('svg-next-3', 'svg', '<svg><rect/></svg>', true);
        patchSvgCardInPlace(streaming.card, nextUnchanged.card);
        assertStrictEqual(
          streaming.codeEl.innerHTML,
          highlightedHtml,
          'unchanged source patch must preserve highlighted DOM',
        );

        // 4. hlErrorCache is bounded and prunes expired entries
        hlShouldFail = true;
        for (let i = 0; i < 80; i++) {
          await requestHostHighlight({ code: `let x = ${i};`, language: 'rust' });
        }
        assert(
          getHighlightCacheStatsForTest().errorCacheSize <= HL_ERROR_CACHE_MAX,
          'hlErrorCache must enforce entry cap',
        );
        fakeNow += 31_000;
        hlShouldFail = false;
        const before = hlFetchCalls;
        const recovered = await requestHostHighlight({ code: 'let x = 79;', language: 'rust' });
        assert(recovered !== null, 'expired error entry must be pruned and retried');
        assertStrictEqual(hlFetchCalls, before + 1);
      },
    );
  } finally {
    Date.now = origDateNow;
    resetAllClientState();
  }
});
