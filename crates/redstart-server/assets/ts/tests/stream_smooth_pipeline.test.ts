import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, withBrowserEnv } from './test_env.ts';
import {
  createStreamPacerState,
  getSmoothedStreamBody,
  hasActiveStreamRevealFor,
  recordStreamArrival,
  resetStreamSmoother,
  stepStreamPacer,
} from '@rs/stream_smooth';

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
