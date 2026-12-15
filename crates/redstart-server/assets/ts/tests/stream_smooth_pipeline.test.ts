import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';
import {
  createStreamPacerState,
  getSmoothedStreamBody,
  hasActiveStreamRevealFor,
  recordStreamArrival,
  resetStreamSmoother,
  stepStreamPacer,
} from '@rs/stream_smooth';
import {
  clearSmoothScrollFollow,
  computeSmoothScrollStepPx,
  followTimelinePinnedBottom,
} from '@rs/timeline_scroll';
import { healStreamingMarkdown, splitFrozenMarkdownPrefix } from '@rs/markdown_stream_heal';
import { renderMarkdown } from '@rs/markdown';
import {
  patchCodeCardInPlace,
  type PatchedHtmlElement,
  patchStreamingInlineElement,
} from '@rs/markdown_patch';
import { state } from '@rs/state';

Deno.test('stream_smooth fractional accumulator keeps 60Hz and 120Hz reveal pace consistent and drains gently at turn end', async () => {
  const sample = 'alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu '.repeat(4);

  // Run 300ms at 60Hz (18 frames) vs 120Hz (36 frames) with the same target.
  const p60 = createStreamPacerState(sample.length, 1000);
  const p120 = createStreamPacerState(sample.length, 1000);
  recordStreamArrival(p60, sample.length, 1050);
  recordStreamArrival(p120, sample.length, 1050);
  for (let i = 1; i <= 18; i += 1) {
    stepStreamPacer(p60, sample, 1 / 60, 1050 + i * (1000 / 60), true);
  }
  for (let i = 1; i <= 36; i += 1) {
    stepStreamPacer(p120, sample, 1 / 120, 1050 + i * (1000 / 120), true);
  }
  const diff = Math.abs(p60.displayedLen - p120.displayedLen);
  assert(
    diff <= 28,
    `60Hz (${p60.displayedLen}) and 120Hz (${p120.displayedLen}) pacing diverged too much (${diff})`,
  );

  // Gentle post-turn drain via rAF: should not hard-snap immediately when isStreaming flips false,
  // and should complete cleanly over subsequent frames with direct single-rAF ticks.
  const rafQueue: Array<(ts: number) => void> = [];
  const doc = makeMockDocument();
  await withBrowserEnv(
    {
      document: doc,
      requestAnimationFrame: (cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      },
      cancelAnimationFrame: () => {},
    },
    () => {
      resetStreamSmoother();
      let ticks = 0;
      const onTick = () => {
        ticks += 1;
      };
      const first = getSmoothedStreamBody('turn-1', sample, true, onTick);
      assert(first.length < sample.length, 'should start buffered while streaming');
      assert(hasActiveStreamRevealFor('turn-1'), 'should report active reveal');

      // Flip isStreaming to false -> enters gentle drain instead of instant snap.
      const onEnd = getSmoothedStreamBody('turn-1', sample, false, onTick);
      assert(
        onEnd.length < sample.length,
        'turn end should gently drain instead of hard-snapping immediately',
      );
      assert(rafQueue.length > 0, 'drain should schedule rAF frames');

      let now = performance.now() + 16;
      let guard = 0;
      while (rafQueue.length > 0 && guard < 40) {
        const cb = rafQueue.shift()!;
        cb(now);
        now += 16;
        guard += 1;
      }
      assert(ticks >= 2, `expected multi-frame gentle drain, got ${ticks} ticks`);
      assert(!hasActiveStreamRevealFor('turn-1'), 'drain should finish cleanly');
      assertStrictEqual(getSmoothedStreamBody('turn-1', sample, false, onTick), sample);
      resetStreamSmoother();
    },
  );
});

Deno.test('timeline_scroll smoothly glides line-wrap growth during streaming and snaps on forceReset or huge jumps', async () => {
  // Exponential decay step math: small step for 28px line wrap, exact snap for <=1px or >=900px.
  const wrapStep = computeSmoothScrollStepPx(28, 1 / 60);
  assert(wrapStep > 1 && wrapStep < 28, `expected damped wrap step, got ${wrapStep}`);
  assertStrictEqual(computeSmoothScrollStepPx(0.8, 1 / 60), 0.8);
  assertStrictEqual(computeSmoothScrollStepPx(1200, 1 / 60), 1200);

  const tl = makeMockEl('div', 'rs-timeline');
  tl.clientHeight = 400;
  tl.scrollHeight = 1000;
  tl.scrollTop = 600; // currently pinned at bottom (maxTop = 600)
  const doc = makeMockDocument({ 'rs-timeline': tl });
  const rafQueue: Array<(ts: number) => void> = [];

  await withBrowserEnv(
    {
      document: doc,
      requestAnimationFrame: (cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      },
      cancelAnimationFrame: () => {},
    },
    () => {
      resetAllClientState();
      state.isPinnedToBottom = true;

      // Simulate a 36px line wrap during active streaming -> should glide across multiple frames.
      tl.scrollHeight = 1036;
      followTimelinePinnedBottom(tl as unknown as HTMLElement, false, true);
      assertStrictEqual(tl.scrollTop, 600, 'should not instantaneously teleport on line wrap');
      assert(rafQueue.length === 1, 'should schedule smooth scroll rAF');

      let ts = performance.now() + 16;
      let frames = 0;
      const observedTops: number[] = [];
      while (rafQueue.length > 0 && frames < 40) {
        const cb = rafQueue.shift()!;
        cb(ts);
        observedTops.push(tl.scrollTop);
        ts += 16;
        frames += 1;
      }
      assert(frames >= 3, `expected multi-frame smooth glide, got ${frames} frames`);
      assertStrictEqual(tl.scrollTop, 636, 'must settle cleanly at exact bottom target');
      assert(
        observedTops[0]! > 600 && observedTops[0]! < 636,
        `first frame should advance partially, got ${observedTops[0]}`,
      );

      // Clamped scrollTop (e.g. fractional DPR rounding at bottom) must stop rAF loop cleanly.
      const clampedEl = makeMockEl('div', 'rs-timeline');
      clampedEl.clientHeight = 400;
      clampedEl.scrollHeight = 1010;
      Object.defineProperty(clampedEl, 'scrollTop', {
        get: () => 605,
        set: () => {
          // Simulate browser clamping scrollTop below scrollHeight - clientHeight.
        },
        configurable: true,
      });
      const origGetById = doc.getElementById;
      doc.getElementById = (id: string) =>
        id === 'rs-timeline' ? clampedEl : origGetById.call(doc, id);
      followTimelinePinnedBottom(clampedEl as unknown as HTMLElement, false, true);
      assertStrictEqual(rafQueue.length, 1, 'should schedule one check frame');
      rafQueue.shift()!(performance.now() + 16);
      assertStrictEqual(
        rafQueue.length,
        0,
        'smooth scroll loop must stop cleanly when browser clamps scrollTop',
      );
      doc.getElementById = origGetById;

      // forceReset must snap immediately without scheduling smooth glide.
      tl.scrollHeight = 1080;
      followTimelinePinnedBottom(tl as unknown as HTMLElement, true, true);
      assertStrictEqual(tl.scrollTop, 1080);
      assertStrictEqual(rafQueue.length, 0);
      clearSmoothScrollFollow();
    },
  );
});

Deno.test('healStreamingMarkdown auto-closes inline syntax, hides partial links/prefixes, and leaves code fences & arithmetic untouched', () => {
  // Optimistic closing for bold, italic, strikethrough, and inline code.
  assertStrictEqual(
    healStreamingMarkdown('This is **very important'),
    'This is **very important**',
  );
  assertStrictEqual(healStreamingMarkdown('Run `cargo test'), 'Run `cargo test`');
  assertStrictEqual(healStreamingMarkdown('Old ~~deprecated'), 'Old ~~deprecated~~');
  assertStrictEqual(healStreamingMarkdown('Mix **bold and *italic'), 'Mix **bold and *italic***');

  // Bare trailing delimiters and heading/fence prefixes are held back without flashing raw markers.
  assertStrictEqual(healStreamingMarkdown('This is **'), 'This is ');
  assertStrictEqual(healStreamingMarkdown('Use `'), 'Use ');
  assertStrictEqual(healStreamingMarkdown('Intro line\n##'), 'Intro line');
  assertStrictEqual(healStreamingMarkdown('Intro line\n``'), 'Intro line');

  // Incomplete markdown links keep clean readable label without raw URL gibberish; incomplete images held back.
  assertStrictEqual(
    healStreamingMarkdown('See [Redstart Docs](https://example.com/lo'),
    'See Redstart Docs',
  );
  assertStrictEqual(
    healStreamingMarkdown('Preview: ![arch diagram](https://example.com/img'),
    'Preview: ',
  );
  assertStrictEqual(healStreamingMarkdown('Preview: ![arch'), 'Preview: ');

  // Completed links, arithmetic, snake_case, list bullets, and open code fences stay untouched.
  assertStrictEqual(healStreamingMarkdown('Compute 2 * 3 + 4'), 'Compute 2 * 3 + 4');
  assertStrictEqual(healStreamingMarkdown('Check foo__bar__baz'), 'Check foo__bar__baz');
  assertStrictEqual(healStreamingMarkdown('* First bullet'), '* First bullet');
  assertStrictEqual(
    healStreamingMarkdown('```rust\nlet x = **ptr;\n'),
    '```rust\nlet x = **ptr;\n',
  );
  assertStrictEqual(
    healStreamingMarkdown('See [Docs](https://example.com) now'),
    'See [Docs](https://example.com) now',
  );

  // renderMarkdown(md, true) renders healed HTML while non-streaming preserves raw text.
  const streamingHtml = renderMarkdown('Hello **streaming world', true);
  assert(
    streamingHtml.includes('<strong>streaming world</strong>'),
    `expected healed bold HTML while streaming, got: ${streamingHtml}`,
  );
  assert(!streamingHtml.includes('**'), 'raw ** must not flash during streaming');

  // Trailing breakable spaces on the active streaming line are trimmed so the ::after caret never widows.
  assertStrictEqual(renderMarkdown('Running tests now.   ', true), '<p>Running tests now.</p>');
});

Deno.test('patchStreamingInlineElement patches growing bold/code wrapper in place without re-fading earlier words', async () => {
  const doc = makeMockDocument();
  const mkNode = (tag: string, inner: string, outer: string) => {
    const el = makeMockEl(tag);
    el.nodeType = 1;
    el.innerHTML = inner;
    el.outerHTML = outer;
    el.textContent = inner.replace(/<[^>]+>/g, '');
    const nodes: unknown[] = [];
    el.childNodes = nodes;
    const origAppend = el.appendChild.bind(el);
    el.appendChild = <E extends ReturnType<typeof makeMockEl>>(child: E): E => {
      nodes.push(child);
      if ((child as unknown as { nodeType?: number }).nodeType !== 3) {
        return origAppend(child);
      }
      return child;
    };
    return el;
  };
  const mkText = (val: string) => ({
    nodeType: 3,
    nodeValue: val,
    textContent: val,
    cloneNode() {
      return mkText(this.nodeValue);
    },
    remove() {},
  });
  await withBrowserEnv({ document: doc }, () => {
    const p = mkNode('p', 'This is <strong>very</strong>', '<p>This is <strong>very</strong></p>');
    const strong1 = mkNode('strong', 'very', '<strong>very</strong>');
    // Simulate freshly mounted inline wrapper that still carries rs-token-fade from prior frame.
    strong1.className = 'rs-token-fade';
    strong1.appendChild(mkText('very') as unknown as ReturnType<typeof makeMockEl>);
    p.appendChild(mkText('This is ') as unknown as ReturnType<typeof makeMockEl>);
    p.appendChild(strong1);
    (p as unknown as PatchedHtmlElement)._rsPlainHtml = p.innerHTML;
    (p as unknown as PatchedHtmlElement)._rsHtml = '<p>This is <strong>very</strong></p>';

    const next = mkNode(
      'p',
      'This is <strong>very important</strong>',
      '<p>This is <strong>very important</strong></p>',
    );
    const strong2 = mkNode('strong', 'very important', '<strong>very important</strong>');
    strong2.appendChild(mkText('very important') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(mkText('This is ') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(strong2);

    patchStreamingInlineElement(
      p as unknown as PatchedHtmlElement,
      next as unknown as PatchedHtmlElement,
      true,
    );
    // Original <strong> element must remain mounted (not replaced), with only " important" faded in.
    assertStrictEqual(p.children[0], strong1, 'existing <strong> wrapper should be preserved');
    const fades = strong1.children.filter((el) => el.classList.contains('rs-token-fade'));
    assertStrictEqual(fades.length, 1);
    assertStrictEqual(fades[0]?.innerHTML, ' important');
  });
});

Deno.test('splitFrozenMarkdownPrefix freezes completed blocks safely without breaking open fences or loose lists', () => {
  // Multi-paragraph text freezes paragraph 1 and leaves paragraph 2 as active tail.
  const multi = 'First paragraph.\n\nSecond paragraph streaming';
  const s1 = splitFrozenMarkdownPrefix(multi);
  assertStrictEqual(s1.prefix, 'First paragraph.\n');
  assertStrictEqual(s1.tail, 'Second paragraph streaming');
  assertStrictEqual(
    renderMarkdown(s1.prefix, false) + renderMarkdown(s1.tail, true),
    renderMarkdown(multi, true),
  );

  // Never splits inside an open code fence.
  const openFence = 'Intro\n\n```rust\nfn main() {\n\n    println!("hi");';
  const s2 = splitFrozenMarkdownPrefix(openFence);
  assertStrictEqual(s2.prefix, 'Intro\n');
  assertStrictEqual(s2.tail, '```rust\nfn main() {\n\n    println!("hi");');

  // Never splits a loose list across blank lines.
  const looseList = '- item one\n\n- item two';
  const s3 = splitFrozenMarkdownPrefix(looseList);
  assertStrictEqual(s3.prefix, '');
  assertStrictEqual(s3.tail, looseList);
});

Deno.test('patchCodeCardInPlace appends streaming code deltas incrementally without replacing pre/code DOM', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, () => {
    const buildCard = (code: string, complete: '0' | '1') => {
      const card = makeMockEl('div');
      card.className = 'rs-code-card';
      card.dataset.hlLang = 'rust';
      card.dataset.hlDiff = '0';
      card.dataset.hlComplete = complete;
      card.dataset.hlPending = '1';
      const hdr = makeMockEl('div');
      hdr.className = 'rs-code-hdr';
      const hdrSpan = makeMockEl('span');
      hdrSpan.textContent = 'rust';
      const copyBtn = makeMockEl('button');
      copyBtn.className = 'rs-copy-code';
      copyBtn.dataset.code = encodeURIComponent(code);
      hdr.appendChild(hdrSpan);
      hdr.appendChild(copyBtn);
      const pre = makeMockEl('pre');
      const codeEl = makeMockEl('code');
      codeEl.textContent = code;
      codeEl.innerHTML = code;
      pre.appendChild(codeEl);
      pre.innerHTML = `<code>${code}</code>`;
      card.appendChild(hdr);
      card.appendChild(pre);
      return { card, pre, codeEl };
    };

    const cur = buildCard('fn demo<T>() {', '0');
    const step2 = buildCard('fn demo<T>() {\n  ok();', '0');

    const ok = patchCodeCardInPlace(
      cur.card as unknown as PatchedHtmlElement,
      step2.card as unknown as PatchedHtmlElement,
    );
    assert(ok, 'patchCodeCardInPlace should succeed');
    // Streaming plain code must append only the delta inside the existing <code> node.
    assertStrictEqual(cur.pre.children[0], cur.codeEl, 'existing <code> node must stay mounted');
    const fades = cur.codeEl.children.filter((el) => el.classList.contains('rs-token-fade'));
    assertStrictEqual(fades.length, 1);
    assertStrictEqual(fades[0]?.textContent, '\n  ok();');

    // Once fence closes (hlComplete='1'), pre.innerHTML resets cleanly without fade spans.
    const step3 = buildCard('fn demo<T>() {\n  ok();\n}', '1');
    patchCodeCardInPlace(
      cur.card as unknown as PatchedHtmlElement,
      step3.card as unknown as PatchedHtmlElement,
    );
    assertStrictEqual(cur.pre.innerHTML, step3.pre.innerHTML);
  });
});
