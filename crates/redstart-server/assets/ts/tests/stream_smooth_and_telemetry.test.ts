import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';
import { type PatchedHtmlElement, patchStreamingInlineElement } from '@rs/markdown_patch';
import {
  advanceStreamRevealLength,
  getSmoothedStreamBody,
  resetStreamSmoother,
} from '@rs/stream_smooth';
import {
  buildSparklineSvg,
  clearTurnTelemetryCache,
  closeTurnTelemetryPopover,
  computeCacheHitPct,
  fetchSessionTelemetry,
  formatDurationMs,
  formatTurnPillLabel,
  getTurnTelemetryForAssistantTurn,
  mapTurnTelemetryToAssistantIndices,
  mergeTurnTelemetryLists,
  openTurnTelemetryPopover,
  parseTurnTelemetryRecord,
  recordLiveTurnTelemetry,
} from '@rs/turn_telemetry';
import { collectFinalAssistantTurnIndices, groupWebTimelineEntries } from '@rs/tool_groups';
import { state } from '@rs/state';

Deno.test('stream_smooth advances on word boundaries with adaptive catch-up and resets cleanly', () => {
  const sample = 'Hello world from smooth streaming reveal buffer.';
  const step1 = advanceStreamRevealLength(0, sample, 1 / 60);
  assert(step1 > 0 && step1 <= sample.length, 'should advance positive length');
  assert(
    step1 === sample.length || sample[step1 - 1] === ' ',
    `expected word boundary snap, got slice: ${JSON.stringify(sample.slice(0, step1))}`,
  );

  // Larger backlog scales up catch-up speed compared to tiny backlog.
  const huge = 'word '.repeat(400);
  const smallStep = advanceStreamRevealLength(0, 'word '.repeat(5), 1 / 60);
  const bigStep = advanceStreamRevealLength(0, huge, 1 / 60);
  assert(bigStep > smallStep, 'adaptive catch-up must accelerate on larger backlog');

  // Non-streaming immediately flushes full text.
  assertStrictEqual(getSmoothedStreamBody('k1', sample, false, () => {}), sample);
  resetStreamSmoother();
});

Deno.test('turn_telemetry parses records, formats pills/sparkline, and renders/dismisses popover', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    state.sessionId = 'sess-1';
    state.activeAgentId = 'claude';

    const rec = parseTurnTelemetryRecord({
      id: 7,
      session_id: 'sess-1',
      turn_index: 1,
      agent_id: 'claude',
      model_id: 'claude-sonnet-4',
      stop_reason: 'end_turn',
      started_at_ms: 1000,
      completed_at_ms: 7200,
      ttft_ms: 420,
      duration_ms: 6200,
      thinking_ms: 1400,
      streaming_ms: 3600,
      tool_ms: 780,
      tool_count: 2,
      input_tokens: 4000,
      output_tokens: 412,
      thought_tokens: 90,
      cached_read_tokens: 3000,
      cost_amount: 0.0185,
      cost_currency: 'USD',
      is_estimated: false,
      active_tps_x10: 684,
      e2e_tps_x10: 510,
      sparkline_tps_x10: [420, 610, 740, 684, 590],
    });
    assert(rec !== null, 'should parse valid telemetry record');
    assertStrictEqual(computeCacheHitPct(rec), 75);
    assertStrictEqual(formatDurationMs(420), '420ms');
    assertStrictEqual(formatDurationMs(6200), '6.2s');
    assertStrictEqual(formatTurnPillLabel(1600, rec), '412 out · 68.4 tok/s');
    assertStrictEqual(formatTurnPillLabel(400, null), '~100 out');

    const svg = buildSparklineSvg(rec.sparkline_tps_x10);
    assert(
      svg.includes('<polyline') && svg.includes('<polygon'),
      'sparkline svg should have line + fill',
    );

    recordLiveTurnTelemetry('sess-1', rec);
    assertStrictEqual(getTurnTelemetryForAssistantTurn('sess-1', 0)?.model_id, 'claude-sonnet-4');

    const anchor = doc.createElement('button');
    doc.body.appendChild(anchor);
    openTurnTelemetryPopover(anchor as unknown as HTMLElement, 1600, 300, rec);
    const pop = doc.body.querySelector('.rs-telemetry-popover');
    assert(pop !== null, 'popover should mount in document.body');
    assert(pop.innerHTML.includes('68.4 tok/s'), 'popover should show decode tok/s');
    assert(pop.innerHTML.includes('75%'), 'popover should show cache hit %');
    assert(pop.innerHTML.includes('claude-sonnet-4'), 'popover should show model id');
    assert(pop.innerHTML.includes('Exact ACP'), 'popover should show exact badge');

    closeTurnTelemetryPopover();
    assertStrictEqual(doc.body.querySelector('.rs-telemetry-popover'), null);
    clearTurnTelemetryCache();
  });
});

Deno.test('turn_telemetry aligns multi-bubble, legacy, and streaming turns from the tail', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    state.sessionId = 'sess-align';

    const items = [
      // Legacy Turn 0 (no telemetry row in DB)
      { type: 'user' as const, body: 'Legacy question' },
      { type: 'agent' as const, thought: '', body: 'Legacy answer' },
      // Turn 1 (multi-bubble: pre-tool text + tool call + final reply)
      { type: 'user' as const, body: 'Fix bug' },
      { type: 'agent' as const, thought: '', body: 'Checking file...' },
      {
        type: 'tool' as const,
        toolCallId: 'tc-1',
        title: 'Read foo.rs',
        kind: 'read',
        status: 'completed',
        detail: '',
        rawObj: null,
        uiCard: null,
      },
      { type: 'agent' as const, thought: '', body: 'Fixed foo.rs.' },
      // Turn 2 (normal reply)
      { type: 'user' as const, body: 'Run tests' },
      { type: 'agent' as const, thought: '', body: 'All green.' },
    ];
    const entries = groupWebTimelineEntries(items, false, 6);
    const finalIndices = collectFinalAssistantTurnIndices(entries);
    // Only 3 turns (idx 1, idx 5, idx 7) — pre-tool bubble idx 3 must NOT inflate turn count.
    assertStrictEqual(finalIndices.join(','), '1,5,7');

    recordLiveTurnTelemetry('sess-align', {
      id: 101,
      session_id: 'sess-align',
      turn_index: 1,
      duration_ms: 1500,
      output_tokens: 111,
      is_estimated: false,
      model_id: 'model-turn-1',
    });
    recordLiveTurnTelemetry('sess-align', {
      id: 102,
      session_id: 'sess-align',
      turn_index: 2,
      duration_ms: 900,
      output_tokens: 222,
      is_estimated: false,
      model_id: 'model-turn-2',
    });

    const mapped = mapTurnTelemetryToAssistantIndices('sess-align', finalIndices, false, 6);
    assertStrictEqual(mapped.get(1), undefined);
    assertStrictEqual(mapped.get(3), undefined);
    assertStrictEqual(mapped.get(5)?.model_id, 'model-turn-1');
    assertStrictEqual(mapped.get(7)?.model_id, 'model-turn-2');

    // While a new Turn 3 is streaming, prior completed turns keep their exact bindings.
    const streamingItems = [
      ...items,
      { type: 'user' as const, body: 'Next step' },
      { type: 'agent' as const, thought: '', body: 'Streaming partial...' },
    ];
    const streamingEntries = groupWebTimelineEntries(streamingItems, true, 8);
    const streamingIndices = collectFinalAssistantTurnIndices(streamingEntries);
    const whileStreaming = mapTurnTelemetryToAssistantIndices(
      'sess-align',
      streamingIndices,
      true,
      8,
    );
    assertStrictEqual(whileStreaming.get(5)?.model_id, 'model-turn-1');
    assertStrictEqual(whileStreaming.get(7)?.model_id, 'model-turn-2');
    assertStrictEqual(whileStreaming.get(9), undefined);
    clearTurnTelemetryCache();
  });
});

Deno.test('stale fetchSessionTelemetry HTTP response preserves newer live WS turn_telemetry', async () => {
  const doc = makeMockDocument();
  let resolveFetch!: (value: Response) => void;
  const pendingFetch = new Promise<Response>((resolve) => {
    resolveFetch = resolve;
  });

  await withBrowserEnv(
    {
      document: doc,
      fetch: () => pendingFetch,
    },
    async () => {
      resetAllClientState();
      state.sessionId = 'sess-race';

      // Start HTTP fetch that will return only Turn 1.
      const fetchPromise = fetchSessionTelemetry('sess-race');

      // Meanwhile, Turn 2 completes over WebSocket.
      recordLiveTurnTelemetry('sess-race', {
        id: 20,
        session_id: 'sess-race',
        turn_index: 2,
        duration_ms: 800,
        output_tokens: 200,
        is_estimated: false,
        model_id: 'live-turn-2',
      });

      // Now the stale HTTP response arrives with only Turn 1.
      resolveFetch(
        new Response(
          JSON.stringify({
            session_id: 'sess-race',
            turns: [
              {
                id: 10,
                session_id: 'sess-race',
                turn_index: 1,
                duration_ms: 1200,
                output_tokens: 100,
                is_estimated: false,
                model_id: 'http-turn-1',
              },
            ],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } },
        ),
      );
      await fetchPromise;

      const mapped = mapTurnTelemetryToAssistantIndices('sess-race', [1, 3], false, 2);
      assertStrictEqual(mapped.get(1)?.model_id, 'http-turn-1');
      assertStrictEqual(mapped.get(3)?.model_id, 'live-turn-2');

      // Pure merge helper also sorts and deduplicates cleanly.
      const r1 = parseTurnTelemetryRecord({
        id: 10,
        session_id: 'sess-race',
        turn_index: 1,
        duration_ms: 1000,
        output_tokens: 50,
      })!;
      const r2 = parseTurnTelemetryRecord({
        id: 20,
        session_id: 'sess-race',
        turn_index: 2,
        duration_ms: 1000,
        output_tokens: 75,
      })!;
      const merged = mergeTurnTelemetryLists([r1], [r1, r2]);
      assertStrictEqual(merged.length, 2);
      assertStrictEqual(merged[0]?.id, 10);
      assertStrictEqual(merged[1]?.id, 20);
      clearTurnTelemetryCache();
    },
  );
});

interface MockTextNode {
  nodeType: 3;
  nodeValue: string;
  textContent: string;
  parentNode: MockDomNode | null;
  cloneNode: () => MockTextNode;
  remove: () => void;
}

interface MockDomNode extends MockElement {
  nodeType: 1;
  outerHTML: string;
  childNodes: Array<MockDomNode | MockTextNode>;
  readonly lastChild: MockDomNode | MockTextNode | null;
  readonly previousSibling: MockDomNode | MockTextNode | null;
  cloneNode: (deep?: boolean) => MockDomNode;
}

function makeTextNode(text: string): MockTextNode {
  const node: MockTextNode = {
    nodeType: 3,
    nodeValue: text,
    get textContent() {
      return node.nodeValue;
    },
    set textContent(v: string) {
      node.nodeValue = v;
    },
    parentNode: null,
    cloneNode: () => makeTextNode(node.nodeValue),
    remove: () => {
      const parent = node.parentNode;
      if (!parent) return;
      const idx = parent.childNodes.indexOf(node);
      if (idx >= 0) parent.childNodes.splice(idx, 1);
      node.parentNode = null;
    },
  };
  return node;
}

function makeInlineDomNode(tag: string, outerHtml = ''): MockDomNode {
  const base = makeMockEl(tag) as MockDomNode;
  base.nodeType = 1;
  base.outerHTML = outerHtml || `<${tag}></${tag}>`;
  base.childNodes = [];
  Object.defineProperty(base, 'lastChild', {
    get: () => base.childNodes[base.childNodes.length - 1] ?? null,
  });
  Object.defineProperty(base, 'previousSibling', {
    get: () => {
      const parent = base.parentNode as MockDomNode | null;
      if (!parent || !Array.isArray(parent.childNodes)) return null;
      const idx = parent.childNodes.indexOf(base);
      return idx > 0 ? (parent.childNodes[idx - 1] ?? null) : null;
    },
  });
  base.appendChild = <E extends MockElement>(child: E): E => {
    const anyChild = child as unknown as MockDomNode | MockTextNode;
    if (anyChild.parentNode) {
      const prevParent = anyChild.parentNode as MockDomNode;
      if (Array.isArray(prevParent.childNodes)) {
        const prevIdx = prevParent.childNodes.indexOf(anyChild);
        if (prevIdx >= 0) prevParent.childNodes.splice(prevIdx, 1);
      }
      if (anyChild.nodeType === 1) {
        const cIdx = prevParent.children.indexOf(anyChild);
        if (cIdx >= 0) prevParent.children.splice(cIdx, 1);
      }
    }
    anyChild.parentNode = base;
    base.childNodes.push(anyChild);
    if (anyChild.nodeType === 1) base.children.push(anyChild);
    return child;
  };
  base.remove = () => {
    base.removed = true;
    const parent = base.parentNode as MockDomNode | null;
    if (!parent) return;
    const nIdx = parent.childNodes.indexOf(base);
    if (nIdx >= 0) parent.childNodes.splice(nIdx, 1);
    const cIdx = parent.children.indexOf(base);
    if (cIdx >= 0) parent.children.splice(cIdx, 1);
    base.parentNode = null;
  };
  base.replaceWith = (replacement: MockElement) => {
    const parent = base.parentNode as MockDomNode | null;
    if (!parent) return;
    const rep = replacement as unknown as MockDomNode | MockTextNode;
    const nIdx = parent.childNodes.indexOf(base);
    if (nIdx >= 0) {
      rep.parentNode = parent;
      parent.childNodes[nIdx] = rep;
    }
    const cIdx = parent.children.indexOf(base);
    if (cIdx >= 0) {
      if (rep.nodeType === 1) parent.children[cIdx] = rep;
      else parent.children.splice(cIdx, 1);
    }
    base.parentNode = null;
  };
  base.cloneNode = (): MockDomNode => {
    const copy = makeInlineDomNode(base.tagName.toLowerCase(), base.outerHTML);
    copy.className = base.className;
    copy.textContent = base.textContent;
    copy.innerHTML = base.innerHTML;
    copy.dataset = { ...base.dataset };
    return copy;
  };
  return base;
}

Deno.test('markdown_patch collapseOldTokenFadeSpans preserves inline media/math spans and prefix identity', async () => {
  const doc = makeMockDocument();
  doc.createElement = (tag: string): MockElement => makeInlineDomNode(tag);
  doc.createTextNode = (text: string) => makeTextNode(text);

  await withBrowserEnv({ document: doc }, () => {
    resetAllClientState();
    const cur = makeInlineDomNode('p', '<p>See </p>');
    cur.innerHTML = 'See ';
    cur.appendChild(makeTextNode('See ') as unknown as MockElement);

    const mediaOuter =
      '<span class="rs-ws-media-card" data-media-key="img:chart.png">Loading chart.png…</span>';
    const nextWithMedia = makeInlineDomNode('p', `<p>See ${mediaOuter}</p>`);
    nextWithMedia.innerHTML = `See ${mediaOuter}`;
    nextWithMedia.appendChild(makeTextNode('See ') as unknown as MockElement);
    const mediaSpan = makeInlineDomNode('span', mediaOuter);
    mediaSpan.className = 'rs-ws-media-card';
    mediaSpan.dataset.mediaKey = 'img:chart.png';
    mediaSpan.textContent = 'Loading chart.png…';
    nextWithMedia.appendChild(mediaSpan);

    // Step 1: morphInlineChildrenPreservingPrefix clones & fades the inline media <span>.
    patchStreamingInlineElement(
      cur as unknown as PatchedHtmlElement,
      nextWithMedia as unknown as PatchedHtmlElement,
      true,
    );
    const mountedMedia = cur.children.find((el) => el.classList.contains('rs-ws-media-card'));
    assert(mountedMedia !== undefined, 'inline media span must be mounted');
    assert(mountedMedia.classList.contains('rs-token-fade'), 'newly mounted media fades in');
    assertStrictEqual(mountedMedia.dataset.rsFadeWrap, undefined);

    // Step 2: stream 22 plain-text chunks so collapseOldTokenFadeSpans exceeds MAX (18).
    let runningInner = `See ${mediaOuter}`;
    for (let i = 1; i <= 22; i += 1) {
      runningInner += ` w${i}`;
      const stepNext = makeInlineDomNode('p', `<p>${runningInner}</p>`);
      stepNext.innerHTML = runningInner;
      patchStreamingInlineElement(
        cur as unknown as PatchedHtmlElement,
        stepNext as unknown as PatchedHtmlElement,
        true,
      );
    }

    // Inline media <span> MUST still exist as an Element (not replaced by a Text node!),
    // with only its `rs-token-fade` class cleared.
    const survivingMedia = cur.children.find((el) => el.classList.contains('rs-ws-media-card'));
    assert(
      survivingMedia !== undefined,
      'collapseOldTokenFadeSpans must never destroy non-wrapper inline media/math spans',
    );
    assertStrictEqual(
      survivingMedia,
      mountedMedia,
      'collapseOldTokenFadeSpans must preserve existing inline media/math span identity',
    );
    assert(
      !survivingMedia.classList.contains('rs-token-fade'),
      'aged inline element should have rs-token-fade removed cleanly',
    );
    const remainingFades = cur.querySelectorAll(':scope > .rs-token-fade');
    assert(
      remainingFades.length <= 18,
      `expected <= 18 active fades, got ${remainingFades.length}`,
    );

    // Step 3: closing another inline construct must preserve `mountedMedia` in the prefix.
    const boldOuter = '<strong>done</strong>';
    const nextWithBold = makeInlineDomNode('p', `<p>${runningInner} ${boldOuter}</p>`);
    nextWithBold.innerHTML = `${runningInner} ${boldOuter}`;
    nextWithBold.appendChild(makeTextNode('See ') as unknown as MockElement);
    const mediaCloneForNext = makeInlineDomNode('span', mediaOuter);
    mediaCloneForNext.className = 'rs-ws-media-card';
    nextWithBold.appendChild(mediaCloneForNext);
    nextWithBold.appendChild(
      makeTextNode(runningInner.slice(`See ${mediaOuter}`.length) + ' ') as unknown as MockElement,
    );
    const boldEl = makeInlineDomNode('strong', boldOuter);
    boldEl.textContent = 'done';
    nextWithBold.appendChild(boldEl);

    patchStreamingInlineElement(
      cur as unknown as PatchedHtmlElement,
      nextWithBold as unknown as PatchedHtmlElement,
      true,
    );
    const mediaAfterBold = cur.children.find((el) => el.classList.contains('rs-ws-media-card'));
    assertStrictEqual(
      mediaAfterBold,
      mountedMedia,
      'subsequent inline morph must preserve existing inline media/math span identity in prefix',
    );
    assert(
      cur.children.some((el) => el.tagName === 'STRONG' && el.textContent === 'done'),
      'newly closed inline <strong> should be appended',
    );
  });
});
