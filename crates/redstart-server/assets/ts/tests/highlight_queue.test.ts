/// <reference lib="deno.ns" />
import { parseUnifiedDiffFiles, renderStructuredDiffTable } from '@rs/diff_table';
import { $ } from '@rs/dom';
import {
  type HighlightableCodeCardElement,
  type HighlightableSvgCardElement,
  hydrateCodeCard,
  hydrateSvgSourceCode,
  requestHostHighlight,
} from '@rs/highlight';
import type { SemanticHighlight } from '@rs/types';
import { assert, assertStrictEqual as eq } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

function rustOkResponse(): Response {
  return new Response(JSON.stringify({ language: 'Rust', lines: [[[0, 2, 1]]] }), {
    status: 200,
    headers: { 'Content-Type': 'application/json' },
  });
}

class StalledJsonResponse extends Response {
  override json(): Promise<never> {
    return new Promise<never>(() => {});
  }
}

interface BuiltCodeCard {
  card: HighlightableCodeCardElement;
  mock: MockElement;
  codeEl: MockElement;
}

function createCardRegistry(elements: Record<string, MockElement>) {
  let seq = 0;
  return {
    makeCodeCard(code: string, connected = true): BuiltCodeCard {
      const id = `hl-code-card-${++seq}`;
      const codeEl = makeMockEl('code');
      codeEl.innerHTML = code;
      const preEl = makeMockEl('pre');
      preEl.querySelector = (s: string) => (s === 'code' ? codeEl : null);
      const copyBtn = makeMockEl('button');
      copyBtn.dataset.code = encodeURIComponent(code);
      const hdrSpan = makeMockEl('span');
      hdrSpan.textContent = 'code';

      const mock = makeMockEl('div', id);
      mock.isConnected = connected;
      mock.classList.add('rs-code-card');
      Object.assign(mock.dataset, { hlPending: '1', hlComplete: '1', hlLang: 'rust', hlDiff: '0' });
      const bySel: Record<string, MockElement> = {
        '.rs-copy-code': copyBtn,
        pre: preEl,
        '.rs-code-hdr > span': hdrSpan,
      };
      mock.querySelector = (s: string) => bySel[s] ?? null;
      elements[id] = mock;

      const card = $<HighlightableCodeCardElement>(id);
      assert(card !== null);
      return { card, mock, codeEl };
    },
    makeSvgCard(src: string): { card: HighlightableSvgCardElement; codeEl: MockElement } {
      const id = `hl-svg-card-${++seq}`;
      const codeEl = makeMockEl('code');
      codeEl.innerHTML = '&lt;svg/&gt;';
      const mock = makeMockEl('div', id);
      mock.classList.add('rs-svg-card');
      Object.assign(mock.dataset, {
        svgComplete: '1',
        svgKind: 'svg',
        svgSource: encodeURIComponent(src),
      });
      mock.querySelector = (s: string) => (s === '.rs-svg-source pre code' ? codeEl : null);
      elements[id] = mock;

      const card = $<HighlightableSvgCardElement>(id);
      assert(card !== null);
      return { card, codeEl };
    },
  };
}

Deno.test('highlight & diff round-2 regressions: concurrency cap, 503 backoff, untracked & combined diffs', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok' });
  let activeFetches = 0;
  let peakFetches = 0;
  let fetchCalls = 0;
  let mode = 'defer';
  const deferredResolvers: Array<() => void> = [];
  let fakeNow = 1_000_000;
  const origDateNow = Date.now;
  Date.now = () => fakeNow;

  const elements: Record<string, MockElement> = {};
  const mockDoc = makeMockDocument(elements);
  const { makeCodeCard, makeSvgCard } = createCardRegistry(elements);

  const mockFetch = (): Promise<Response> => {
    fetchCalls += 1;
    if (mode === 'defer') {
      activeFetches += 1;
      if (activeFetches > peakFetches) peakFetches = activeFetches;
      return new Promise<Response>((resolve) => {
        deferredResolvers.push(() => {
          activeFetches -= 1;
          resolve(rustOkResponse());
        });
      });
    }
    if (mode === '503') return Promise.resolve(new Response('', { status: 503 }));
    if (mode === '422') return Promise.resolve(new Response('', { status: 422 }));
    return Promise.resolve(rustOkResponse());
  };

  async function run(): Promise<void> {
    // 1. Concurrency queue caps simultaneous /api/highlight fetches at 4
    mode = 'defer';
    const burst: Array<Promise<SemanticHighlight | null>> = [];
    for (let i = 0; i < 12; i++) {
      burst.push(requestHostHighlight({ code: `fn burst_${i}() {}`, language: 'rust' }));
    }
    await flushAsync();
    eq(activeFetches, 4, 'must cap simultaneous fetches at 4');
    eq(peakFetches, 4, 'peak simultaneous fetches must not exceed 4');
    while (deferredResolvers.length > 0) {
      deferredResolvers.splice(0, deferredResolvers.length).forEach((fn) => fn());
      await flushAsync();
    }
    const burstResults = await Promise.all(burst);
    eq(burstResults.filter(Boolean).length, 12);
    eq(peakFetches, 4);

    // 2. 503 uses 2s transient backoff and clears _rsHlReqKey / _rsSvgSrcHlKey on failure
    mode = '503';
    const codeCard = makeCodeCard('fn recover() {}');
    hydrateCodeCard(codeCard.card);
    await flushAsync();
    eq(codeCard.card._rsHlReqKey, undefined, 'failed hydration must clear _rsHlReqKey');
    eq(codeCard.card.dataset.hlPending, '1');

    const svgCard = makeSvgCard('<svg/>');
    hydrateSvgSourceCode(svgCard.card);
    await flushAsync();
    eq(svgCard.card._rsSvgSrcHlKey, undefined, 'failed SVG source hydration must clear key');

    fakeNow += 2_500;
    mode = 'ok';
    hydrateCodeCard(codeCard.card);
    hydrateSvgSourceCode(svgCard.card);
    await flushAsync();
    eq(codeCard.card.dataset.hlPending, '0', 'card must recover after transient 503 backoff');
    assert(codeCard.codeEl.innerHTML.includes('hl-kw'));
    assert(svgCard.codeEl.innerHTML.includes('hl-kw'));

    // Terminal 422 still respects 30s error TTL
    mode = '422';
    const before422 = fetchCalls;
    await requestHostHighlight({ code: 'fn bad422() {}', language: 'rust' });
    fakeNow += 2_500;
    mode = 'ok';
    const stillCached = await requestHostHighlight({ code: 'fn bad422() {}', language: 'rust' });
    eq(stillCached, null, '422 must stay suppressed during 30s TTL');
    eq(fetchCalls, before422 + 1);

    // 3. diff_table parses untracked diff & multi-file combined diff cleanly
    const synthDiff = [
      'diff --git a/src/calc.cpp b/src/calc.cpp',
      'new file mode 100644',
      '--- /dev/null',
      '+++ b/src/calc.cpp',
      '@@ -0,0 +1,3 @@',
      '+int main() {',
      '+++ count;',
      '+}',
    ].join('\n');
    const synthParsed = parseUnifiedDiffFiles(synthDiff);
    eq(synthParsed.length, 1);
    const synthFile = synthParsed[0];
    assert(synthFile !== undefined);
    eq(synthFile.path, 'src/calc.cpp');
    eq(synthFile.badge, 'added');
    eq(synthFile.added, 3);
    assert(synthFile.lines.includes('+++ count;'));
    assert(renderStructuredDiffTable(synthFile.lines).includes('rs-diff-table'));

    const combinedDiff = [
      'diff --cc src/a.rs',
      'index 111,222..333',
      '--- a/src/a.rs',
      '+++ b/src/a.rs',
      '@@@ -1,2 -1,2 +1,3 @@@',
      '  fn a() {}',
      '++let x = 1;',
      'diff --cc src/b.py',
      'index 444,555..666',
      '--- a/src/b.py',
      '+++ b/src/b.py',
      '@@@ -1,2 -1,2 +1,3 @@@',
      '  def b():',
      '++    return 1',
    ].join('\n');
    const combinedParsed = parseUnifiedDiffFiles(combinedDiff);
    eq(combinedParsed.length, 2, 'combined diff must split into 2 files');
    const firstCombined = combinedParsed[0];
    const secondCombined = combinedParsed[1];
    assert(firstCombined !== undefined && secondCombined !== undefined);
    eq(firstCombined.path, 'src/a.rs');
    eq(secondCombined.path, 'src/b.py');
    assert(
      !secondCombined.lines.includes('--- a/src/b.py'),
      'second file header must not be treated as body',
    );
    assert(
      !secondCombined.lines.includes('+++ b/src/b.py'),
      'second file header must not be treated as body',
    );
    assert(renderStructuredDiffTable(secondCombined.lines).includes('rs-diff-table'));
  }

  try {
    await withBrowserEnv({ document: mockDoc, fetch: mockFetch }, run);
  } finally {
    Date.now = origDateNow;
    resetAllClientState();
  }
});

Deno.test('highlight round-3 regressions: AbortController timeouts, detached eviction, coalesced waiters, queue cap', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok' });
  const realSetTimeout = globalThis.setTimeout;
  const flush = (): Promise<void> => new Promise((resolve) => realSetTimeout(resolve, 0));

  let fakeNow = 2_000_000;
  const origDateNow = Date.now;
  Date.now = () => fakeNow;

  let nextTimerId = 1;
  const timers = new Map<number, { fn: () => void; at: number }>();
  const fakeSetTimeout = (fn: () => void, ms?: number): number => {
    const id = nextTimerId++;
    timers.set(id, { fn, at: fakeNow + Number(ms || 0) });
    return id;
  };
  const fakeClearTimeout = (id: number): void => {
    timers.delete(id);
  };
  const advanceTime = (ms: number): void => {
    fakeNow += ms;
    const due: Array<[number, { fn: () => void; at: number }]> = [];
    for (const [id, t] of timers.entries()) {
      if (t.at <= fakeNow) due.push([id, t]);
    }
    due.sort((a, b) => a[1].at - b[1].at);
    for (const [id, t] of due) {
      if (timers.delete(id)) t.fn();
    }
  };

  let fetchMode = 'ok';
  let fetchCalls: Array<{ code: string; signal: AbortSignal | null | undefined }> = [];
  let deferredFetches: Array<() => void> = [];

  const elements: Record<string, MockElement> = {};
  const mockDoc = makeMockDocument(elements);
  const { makeCodeCard } = createCardRegistry(elements);

  async function drainDeferred(): Promise<void> {
    while (deferredFetches.length > 0) {
      deferredFetches.splice(0, deferredFetches.length).forEach((fn) => fn());
      await flush();
    }
  }

  const mockFetch = (_input: string | URL | Request, init?: RequestInit): Promise<Response> => {
    const bodyStr = typeof init?.body === 'string' ? init.body : '{}';
    const parsed = JSON.parse(bodyStr) as { code: string };
    const signal = init?.signal;
    fetchCalls.push({ code: parsed.code, signal });
    if (fetchMode === 'stall-then-ok') {
      if (fetchCalls.length <= 4) {
        return new Promise<Response>((_resolve, reject) => {
          signal?.addEventListener('abort', () => reject(new Error('aborted')));
        });
      }
      return Promise.resolve(rustOkResponse());
    }
    if (fetchMode === 'stall-json') {
      return Promise.resolve(new StalledJsonResponse('', { status: 200 }));
    }
    if (fetchMode === 'defer') {
      return new Promise<Response>((resolve) => {
        deferredFetches.push(() => resolve(rustOkResponse()));
      });
    }
    return Promise.resolve(rustOkResponse());
  };

  async function run(): Promise<void> {
    // 1. Per-request AbortController timeout unblocks stalled sockets and uses 2s transient backoff
    fetchMode = 'stall-then-ok';
    fetchCalls = [];
    const stalledCards: BuiltCodeCard[] = [];
    for (let i = 0; i < 4; i++) {
      const c = makeCodeCard(`fn stalled_${i}() {}`, true);
      stalledCards.push(c);
      hydrateCodeCard(c.card);
    }
    const queuedCard = makeCodeCard('fn after_stall() {}', true);
    hydrateCodeCard(queuedCard.card);
    await flush();
    eq(fetchCalls.length, 4, 'only 4 stalled fetches should be active');
    assert(fetchCalls.every((r) => Boolean(r.signal) && !r.signal?.aborted));
    eq(queuedCard.card.dataset.hlPending, '1');

    advanceTime(10_000);
    await flush();
    await flush();
    assert(
      fetchCalls.slice(0, 4).every((r) => r.signal?.aborted === true),
      'stalled fetches must be aborted on timeout',
    );
    eq(fetchCalls.length, 5, '5th queued card must run once stalled slots abort');
    eq(queuedCard.card.dataset.hlPending, '0', '5th card must highlight cleanly');
    const firstStalled = stalledCards[0];
    assert(firstStalled !== undefined);
    eq(firstStalled.card._rsHlReqKey, undefined, 'timed-out card must clear _rsHlReqKey');
    eq(timers.size, 0, 'completed fetches must clear timeout timers');

    fetchMode = 'ok';
    advanceTime(2_500);
    hydrateCodeCard(firstStalled.card);
    await flush();
    eq(
      firstStalled.card.dataset.hlPending,
      '0',
      'timed-out card must recover after 2s transient backoff',
    );

    // 2. Stalled res.json() body also times out cleanly without leaking slots or timers
    fetchMode = 'stall-json';
    const jsonStallP = requestHostHighlight({ code: 'fn stall_json() {}', language: 'rust' });
    await flush();
    advanceTime(10_000);
    eq(await jsonStallP, null, 'stalled res.json() must time out to null');
    eq(timers.size, 0, 'timeout timer must be cleared after json stall');

    // 3. Detached-card eviction during session switch prevents queue starvation
    fetchMode = 'defer';
    fetchCalls = [];
    deferredFetches = [];
    for (let i = 0; i < 4; i++) {
      hydrateCodeCard(makeCodeCard(`fn sessA_active_${i}() {}`, true).card);
    }
    const sessAQueued: BuiltCodeCard[] = [];
    for (let i = 0; i < 60; i++) {
      const c = makeCodeCard(`fn sessA_queued_${i}() {}`, true);
      sessAQueued.push(c);
      hydrateCodeCard(c.card);
    }
    await flush();
    eq(fetchCalls.length, 4);

    for (const c of sessAQueued) c.mock.isConnected = false;
    const sessBCards: BuiltCodeCard[] = [];
    for (let i = 0; i < 6; i++) {
      const c = makeCodeCard(`fn sessB_${i}() {}`, true);
      sessBCards.push(c);
      hydrateCodeCard(c.card);
    }
    await flush();
    await drainDeferred();
    eq(
      fetchCalls.length,
      10,
      'must fire 4 active Session A + 6 Session B fetches, 0 detached Session A fetches',
    );
    assert(
      sessBCards.every((c) => c.card.dataset.hlPending === '0'),
      'all Session B cards must highlight',
    );
    assert(
      sessAQueued.every((c) => c.card._rsHlReqKey === undefined),
      'detached Session A cards must clear _rsHlReqKey',
    );

    fetchMode = 'ok';
    const resurfaced = makeCodeCard('fn sessA_queued_0() {}', true);
    hydrateCodeCard(resurfaced.card);
    await flush();
    eq(resurfaced.card.dataset.hlPending, '0', 'detached eviction must not write to hlErrorCache');

    // 4. Coalesced hlInFlight entry stays alive if at least one waiter remains connected
    fetchMode = 'defer';
    fetchCalls = [];
    deferredFetches = [];
    for (let i = 0; i < 4; i++) hydrateCodeCard(makeCodeCard(`fn pad_${i}() {}`, true).card);
    const sharedA = makeCodeCard('fn shared_coalesced() {}', true);
    const sharedB = makeCodeCard('fn shared_coalesced() {}', true);
    hydrateCodeCard(sharedA.card);
    hydrateCodeCard(sharedB.card);
    await flush();
    sharedA.mock.isConnected = false;
    await drainDeferred();
    eq(sharedA.card.dataset.hlPending, '1', 'detached waiter must not mutate DOM');
    eq(sharedB.card.dataset.hlPending, '0', 'live coalesced waiter must still highlight');
    eq(fetchCalls.filter((r) => r.code === 'fn shared_coalesced() {}').length, 1);

    // 5. Pre-mount buildSingleNode -> commitNode works, while never-mounted detached card is skipped
    fetchMode = 'ok';
    fetchCalls = [];
    const preMount = makeCodeCard('fn premounted() {}', false);
    hydrateCodeCard(preMount.card);
    preMount.mock.isConnected = true;
    const neverMounted = makeCodeCard('fn never_mounted() {}', false);
    hydrateCodeCard(neverMounted.card);
    await flush();
    eq(preMount.card.dataset.hlPending, '0', 'synchronously mounted card must still highlight');
    eq(neverMounted.card.dataset.hlPending, '1', 'never-mounted card must be skipped');
    eq(fetchCalls.filter((r) => r.code === 'fn never_mounted() {}').length, 0);

    // 6. Queue cap (HL_MAX_QUEUE = 64) drops overflow cleanly without error-cache poisoning
    fetchMode = 'defer';
    fetchCalls = [];
    deferredFetches = [];
    for (let i = 0; i < 68; i++) hydrateCodeCard(makeCodeCard(`fn cap_${i}() {}`, true).card);
    const overflowCard = makeCodeCard('fn cap_overflow() {}', true);
    hydrateCodeCard(overflowCard.card);
    await flush();
    eq(overflowCard.card._rsHlReqKey, undefined, 'overflowed card must clear _rsHlReqKey');
    eq(overflowCard.card.dataset.hlPending, '1', 'overflowed card stays retryable');
    await drainDeferred();
    eq(fetchCalls.length, 68, 'queue cap must limit active+queued fetches to 4 + 64 = 68');
    fetchMode = 'ok';
    hydrateCodeCard(overflowCard.card);
    await flush();
    eq(overflowCard.card.dataset.hlPending, '0', 'overflowed card must retry with zero backoff');
  }

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        setTimeout: fakeSetTimeout,
        clearTimeout: fakeClearTimeout,
        fetch: mockFetch,
      },
      run,
    );
  } finally {
    Date.now = origDateNow;
    resetAllClientState();
  }
});
