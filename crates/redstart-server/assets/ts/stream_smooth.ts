/** Frame-paced word-boundary streaming reveal buffer for smooth assistant text rendering. */

const BASE_CHARS_PER_SEC = 95;
const BACKLOG_GAIN_PER_SEC = 7.5;
const MAX_CHARS_PER_SEC = 2400;
const MAX_SINGLE_WORD_SCAN = 24;
const MIN_FRAME_DT_SECS = 1 / 120;
const MAX_FRAME_DT_SECS = 0.08;

/**
 * Computes the next reveal offset for `targetText` advancing on clean word/newline boundaries
 * with adaptive catch-up speed proportional to remaining backlog.
 */
export function advanceStreamRevealLength(
  displayedLen: number,
  targetText: string,
  dtSecs: number,
): number {
  const total = targetText.length;
  if (total === 0) return 0;
  const clampedCur = Math.max(0, Math.min(displayedLen, total));
  if (clampedCur >= total) return total;

  const backlog = total - clampedCur;
  const safeDt = Math.max(MIN_FRAME_DT_SECS, Math.min(MAX_FRAME_DT_SECS, dtSecs));
  const rate = Math.min(MAX_CHARS_PER_SEC, BASE_CHARS_PER_SEC + backlog * BACKLOG_GAIN_PER_SEC);
  const step = Math.max(1, Math.round(rate * safeDt));
  const rawNext = Math.min(total, clampedCur + step);
  if (rawNext >= total) return total;

  // Snap forward to the end of the current word/newline so whole words arrive smoothly
  // without mid-word stutter (bounded so long URLs/hashes still stream incrementally).
  const scanLimit = Math.min(total, rawNext + MAX_SINGLE_WORD_SCAN);
  for (let i = rawNext; i < scanLimit; i += 1) {
    const ch = targetText[i];
    if (ch === ' ' || ch === '\n' || ch === '\t') {
      return i + 1;
    }
  }
  return rawNext;
}

interface ActiveRevealState {
  key: string;
  target: string;
  displayedLen: number;
  lastFrameTs: number;
  rafId: number | null;
  onTick: () => void;
}

let activeReveal: ActiveRevealState | null = null;

function prefersReducedMotion(): boolean {
  try {
    return Boolean(
      typeof globalThis.matchMedia === 'function' &&
        globalThis.matchMedia('(prefers-reduced-motion: reduce)').matches,
    );
  } catch {
    return false;
  }
}

function cancelActiveRaf(): void {
  if (activeReveal && activeReveal.rafId !== null) {
    if (typeof globalThis.cancelAnimationFrame === 'function') {
      globalThis.cancelAnimationFrame(activeReveal.rafId);
    }
    activeReveal.rafId = null;
  }
}

function scheduleNextFrame(): void {
  if (!activeReveal || activeReveal.rafId !== null) return;
  if (typeof globalThis.requestAnimationFrame !== 'function') return;
  const stateRef = activeReveal;
  stateRef.rafId = globalThis.requestAnimationFrame((ts) => {
    if (activeReveal !== stateRef) return;
    stateRef.rafId = null;
    const prevTs = stateRef.lastFrameTs || ts - 16;
    const dtSecs = Math.max(0.004, (ts - prevTs) / 1000);
    stateRef.lastFrameTs = ts;
    const nextLen = advanceStreamRevealLength(stateRef.displayedLen, stateRef.target, dtSecs);
    if (nextLen !== stateRef.displayedLen) {
      stateRef.displayedLen = nextLen;
      stateRef.onTick();
    }
    if (stateRef.displayedLen < stateRef.target.length) {
      scheduleNextFrame();
    }
  });
}

/**
 * Returns the smoothly revealed prefix of `targetText` while `isStreaming` is active,
 * or the complete `targetText` immediately once streaming finishes or under reduced motion.
 */
export function getSmoothedStreamBody(
  key: string,
  targetText: string,
  isStreaming: boolean,
  onTick: () => void,
): string {
  if (
    !isStreaming ||
    !targetText ||
    prefersReducedMotion() ||
    typeof globalThis.requestAnimationFrame !== 'function'
  ) {
    if (activeReveal && activeReveal.key === key) {
      resetStreamSmoother();
    }
    return targetText;
  }

  const now = typeof performance !== 'undefined' ? performance.now() : Date.now();
  if (!activeReveal || activeReveal.key !== key) {
    cancelActiveRaf();
    // Reveal the first word boundary immediately so the first chunk never waits an extra frame.
    const initialLen = advanceStreamRevealLength(0, targetText, 1 / 60);
    activeReveal = {
      key,
      target: targetText,
      displayedLen: initialLen,
      lastFrameTs: now,
      rafId: null,
      onTick,
    };
  } else {
    activeReveal.onTick = onTick;
    // If target shrank or diverged (e.g. replay/replace), snap cleanly without slicing stale text.
    if (
      targetText.length < activeReveal.displayedLen ||
      !targetText.startsWith(activeReveal.target.slice(0, activeReveal.displayedLen))
    ) {
      activeReveal.displayedLen = targetText.length;
    }
    activeReveal.target = targetText;
  }

  if (activeReveal.displayedLen < activeReveal.target.length) {
    scheduleNextFrame();
    return activeReveal.target.slice(0, activeReveal.displayedLen);
  }
  return activeReveal.target;
}

/** Cancels any pending rAF reveal frame and resets smoother state (call on session switch/reset). */
export function resetStreamSmoother(): void {
  cancelActiveRaf();
  activeReveal = null;
}
