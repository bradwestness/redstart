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

      // forceReset must snap immediately without scheduling smooth glide.
      tl.scrollHeight = 1080;
      followTimelinePinnedBottom(tl as unknown as HTMLElement, true, true);
      assertStrictEqual(tl.scrollTop, 1080);
      assertStrictEqual(rafQueue.length, 0);
      clearSmoothScrollFollow();
    },
  );
});
