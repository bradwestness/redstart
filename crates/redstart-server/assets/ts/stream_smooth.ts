/** Velocity-smoothed, frame-paced word-boundary streaming reveal buffer for smooth assistant text rendering. */

const BASE_CHARS_PER_SEC = 95;
const MIN_CHARS_PER_SEC = 42;
const FLOOR_CHARS_PER_SEC = 28;
const BACKLOG_GAIN_PER_SEC = 7.5;
const MAX_CHARS_PER_SEC = 2400;
const MAX_SINGLE_WORD_SCAN = 24;
const MIN_FRAME_DT_SECS = 1 / 240;
const MAX_FRAME_DT_SECS = 0.08;
const ARRIVAL_GAP_MIN_SECS = 0.015;
const ARRIVAL_GAP_MAX_SECS = 0.75;
const ARRIVAL_EMA_ALPHA = 0.28;
const ACTIVE_ARRIVAL_WINDOW_MS = 350;
const CUSHION_SECS = 0.14;
const MIN_CUSHION_CHARS = 6;
const MAX_CUSHION_CHARS = 48;
const RATE_ACCEL_K = 12.0;
const RATE_DECEL_K = 6.5;
const MAX_CARRY_DEBT = 16;
const DRAIN_TARGET_SECS = 0.2;
const DRAIN_MAX_MS = 260;
const DRAIN_MIN_CHARS_PER_SEC = 220;

export interface StreamPacerState {
  displayedLen: number;
  carry: number;
  currentRate: number;
  emaArrivalRate: number;
  lastTargetLen: number;
  lastArrivalTsMs: number;
  draining: boolean;
  drainStartedMs: number;
}

export function createStreamPacerState(
  initialTargetLen = 0,
  nowMs = 0,
): StreamPacerState {
  return {
    displayedLen: 0,
    carry: 0,
    currentRate: BASE_CHARS_PER_SEC,
    emaArrivalRate: 0,
    lastTargetLen: Math.max(0, initialTargetLen),
    lastArrivalTsMs: nowMs,
    draining: false,
    drainStartedMs: 0,
  };
}

function snapForwardToWordBoundary(targetText: string, rawNext: number): number {
  const total = targetText.length;
  if (rawNext >= total) return total;
  const scanLimit = Math.min(total, rawNext + MAX_SINGLE_WORD_SCAN);
  for (let i = rawNext; i < scanLimit; i += 1) {
    const ch = targetText[i];
    if (ch === ' ' || ch === '\n' || ch === '\t') {
      return i + 1;
    }
  }
  return rawNext;
}

/**
 * Updates arrival-rate EMA whenever new characters arrive in `targetText`.
 */
export function recordStreamArrival(
  pacer: StreamPacerState,
  targetLen: number,
  nowMs: number,
): void {
  if (targetLen <= pacer.lastTargetLen) return;
  const added = targetLen - pacer.lastTargetLen;
  if (pacer.lastArrivalTsMs > 0 && nowMs > pacer.lastArrivalTsMs) {
    const gapSecs = Math.max(
      ARRIVAL_GAP_MIN_SECS,
      Math.min(ARRIVAL_GAP_MAX_SECS, (nowMs - pacer.lastArrivalTsMs) / 1000),
    );
    const instantRate = Math.max(
      MIN_CHARS_PER_SEC,
      Math.min(MAX_CHARS_PER_SEC, added / gapSecs),
    );
    pacer.emaArrivalRate = pacer.emaArrivalRate === 0
      ? instantRate
      : pacer.emaArrivalRate * (1 - ARRIVAL_EMA_ALPHA) + instantRate * ARRIVAL_EMA_ALPHA;
  }
  pacer.lastTargetLen = targetLen;
  pacer.lastArrivalTsMs = nowMs;
}

function computeTargetRate(
  pacer: StreamPacerState,
  backlog: number,
  nowMs: number,
  isStreaming: boolean,
): number {
  if (!isStreaming) {
    if (!pacer.draining) {
      pacer.draining = true;
      pacer.drainStartedMs = nowMs;
    }
    const elapsedSecs = Math.max(0, (nowMs - pacer.drainStartedMs) / 1000);
    const remainingSecs = Math.max(0.03, DRAIN_TARGET_SECS - elapsedSecs);
    return Math.min(
      MAX_CHARS_PER_SEC,
      Math.max(DRAIN_MIN_CHARS_PER_SEC, backlog / remainingSecs),
    );
  }
  pacer.draining = false;
  const recentlyArrived = pacer.lastArrivalTsMs > 0 &&
    nowMs - pacer.lastArrivalTsMs < ACTIVE_ARRIVAL_WINDOW_MS;
  const base = pacer.emaArrivalRate > 0
    ? Math.max(MIN_CHARS_PER_SEC, pacer.emaArrivalRate)
    : BASE_CHARS_PER_SEC;
  if (!recentlyArrived) {
    return Math.min(
      MAX_CHARS_PER_SEC,
      Math.max(BASE_CHARS_PER_SEC, backlog * BACKLOG_GAIN_PER_SEC),
    );
  }
  const cushion = Math.max(
    MIN_CUSHION_CHARS,
    Math.min(MAX_CUSHION_CHARS, base * CUSHION_SECS),
  );
  const excess = backlog - cushion;
  if (excess >= 0) {
    return Math.min(
      MAX_CHARS_PER_SEC,
      Math.max(MIN_CHARS_PER_SEC, base + excess * BACKLOG_GAIN_PER_SEC),
    );
  }
  const fillRatio = Math.max(0, Math.min(1, backlog / cushion));
  return Math.max(FLOOR_CHARS_PER_SEC, base * (0.45 + 0.55 * fillRatio));
}

/**
 * Advances `pacer` by `dtSecs` using fractional character credit, EMA arrival-rate cushion,
 * slew-limited velocity smoothing, and word-boundary snapping with overshoot debt accounting.
 */
export function stepStreamPacer(
  pacer: StreamPacerState,
  targetText: string,
  dtSecs: number,
  nowMs: number,
  isStreaming: boolean,
): number {
  const total = targetText.length;
  if (total === 0) {
    pacer.displayedLen = 0;
    pacer.carry = 0;
    pacer.draining = false;
    return 0;
  }
  if (pacer.displayedLen > total) {
    pacer.displayedLen = total;
    pacer.carry = 0;
  }
  if (pacer.displayedLen >= total) {
    pacer.carry = 0;
    pacer.draining = false;
    return total;
  }
  if (!isStreaming && pacer.draining && nowMs - pacer.drainStartedMs >= DRAIN_MAX_MS) {
    pacer.displayedLen = total;
    pacer.carry = 0;
    pacer.draining = false;
    return total;
  }

  const backlog = total - pacer.displayedLen;
  const safeDt = Math.max(MIN_FRAME_DT_SECS, Math.min(MAX_FRAME_DT_SECS, dtSecs));
  const targetRate = computeTargetRate(pacer, backlog, nowMs, isStreaming);
  const accelK = targetRate > pacer.currentRate ? RATE_ACCEL_K : RATE_DECEL_K;
  const blend = 1 - Math.exp(-accelK * safeDt);
  pacer.currentRate += (targetRate - pacer.currentRate) * blend;

  pacer.carry += pacer.currentRate * safeDt;
  const wholeChars = Math.floor(pacer.carry);
  if (wholeChars < 1) {
    return pacer.displayedLen;
  }
  pacer.carry -= wholeChars;

  const rawNext = Math.min(total, pacer.displayedLen + wholeChars);
  const snapped = snapForwardToWordBoundary(targetText, rawNext);
  const overshoot = snapped - rawNext;
  if (overshoot > 0) {
    pacer.carry = Math.max(-MAX_CARRY_DEBT, pacer.carry - overshoot);
  }
  pacer.displayedLen = snapped;
  if (pacer.displayedLen >= total) {
    pacer.carry = 0;
    pacer.draining = false;
  }
  return pacer.displayedLen;
}

/**
 * Computes a single stateless reveal step for `targetText` advancing on clean word/newline
 * boundaries with adaptive catch-up speed proportional to remaining backlog.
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
  return snapForwardToWordBoundary(targetText, rawNext);
}

interface ActiveRevealState {
  key: string;
  target: string;
  pacer: StreamPacerState;
  isStreaming: boolean;
  lastFrameTs: number;
  rafId: number | null;
  onTick: () => void;
}

let activeReveal: ActiveRevealState | null = null;

function nowTimestampMs(): number {
  return typeof performance !== 'undefined' ? performance.now() : Date.now();
}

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
  const now = nowTimestampMs();
  if (activeReveal.lastFrameTs > 0 && now - activeReveal.lastFrameTs > 100) {
    activeReveal.lastFrameTs = now;
  }
  const stateRef = activeReveal;
  stateRef.rafId = globalThis.requestAnimationFrame((ts) => {
    if (activeReveal !== stateRef) return;
    stateRef.rafId = null;
    const prevTs = stateRef.lastFrameTs;
    const frameTs = prevTs > 0 && ts < prevTs ? prevTs + 16 : ts;
    const dtSecs = prevTs > 0 ? Math.max(MIN_FRAME_DT_SECS, (frameTs - prevTs) / 1000) : 1 / 60;
    stateRef.lastFrameTs = frameTs;
    const prevLen = stateRef.pacer.displayedLen;
    const nextLen = stepStreamPacer(
      stateRef.pacer,
      stateRef.target,
      dtSecs,
      frameTs,
      stateRef.isStreaming,
    );
    const finishedDrain = !stateRef.isStreaming && nextLen >= stateRef.target.length;
    if (nextLen !== prevLen || finishedDrain) {
      if (finishedDrain && activeReveal === stateRef) {
        activeReveal = null;
      }
      // Invoke onTick synchronously inside this rAF so we hit true 60/120 Hz without double-rAF lag.
      stateRef.onTick();
    }
    if (activeReveal === stateRef && stateRef.pacer.displayedLen < stateRef.target.length) {
      scheduleNextFrame();
    }
  });
}

/** Returns true when `key` still has unrevealed buffered text (actively streaming or draining). */
export function hasActiveStreamRevealFor(key: string): boolean {
  return Boolean(
    activeReveal &&
      activeReveal.key === key &&
      activeReveal.pacer.displayedLen < activeReveal.target.length,
  );
}

/** Returns true when any streaming reveal/drain animation is currently active. */
export function hasAnyActiveStreamReveal(): boolean {
  return Boolean(activeReveal && activeReveal.pacer.displayedLen < activeReveal.target.length);
}

/**
 * Feeds newly arrived streaming text directly into the active smoother target when `key` matches
 * the currently revealing tail, avoiding a redundant full timeline reconciliation on every WS chunk.
 */
export function tryFeedActiveStreamTarget(key: string, targetText: string): boolean {
  if (!activeReveal || activeReveal.key !== key || !activeReveal.isStreaming) return false;
  if (
    targetText.length < activeReveal.pacer.displayedLen ||
    !targetText.startsWith(activeReveal.target.slice(0, activeReveal.pacer.displayedLen))
  ) {
    return false;
  }
  recordStreamArrival(activeReveal.pacer, targetText.length, nowTimestampMs());
  activeReveal.target = targetText;
  if (activeReveal.pacer.displayedLen < activeReveal.target.length) {
    scheduleNextFrame();
  }
  return true;
}

/**
 * Resolves the smoothed body and effective revealing state for the last top-level assistant item,
 * handling both active streaming and gentle post-turn drain-out.
 */
export function resolveSmoothedAgentBody(
  key: string,
  body: string,
  isStreaming: boolean,
  onTick: () => void,
  seedDisplayedLen?: number,
): { renderedBody: string | undefined; isRevealing: boolean } {
  if (!body || (!isStreaming && !hasActiveStreamRevealFor(key))) {
    return { renderedBody: undefined, isRevealing: isStreaming };
  }
  const renderedBody = getSmoothedStreamBody(key, body, isStreaming, onTick, seedDisplayedLen);
  return {
    renderedBody,
    isRevealing: isStreaming || renderedBody.length < body.length,
  };
}

/**
 * Returns the smoothly revealed prefix of `targetText` while `isStreaming` is active
 * (or while gently draining the final backlog right after `isStreaming` becomes `false`),
 * or the complete `targetText` immediately for cold/completed turns or under reduced motion.
 */
function clampSeedLen(targetText: string, seed: number): number {
  if (!Number.isFinite(seed) || seed <= 0) return 0;
  let pos = Math.min(targetText.length, Math.floor(seed));
  if (pos > 0 && pos < targetText.length) {
    const prev = targetText.charCodeAt(pos - 1);
    const cur = targetText.charCodeAt(pos);
    if (prev >= 0xd800 && prev <= 0xdbff && cur >= 0xdc00 && cur <= 0xdfff) {
      pos -= 1;
    }
  }
  return pos;
}

export function getSmoothedStreamBody(
  key: string,
  targetText: string,
  isStreaming: boolean,
  onTick: () => void,
  seedDisplayedLen?: number,
): string {
  if (
    !targetText ||
    prefersReducedMotion() ||
    typeof globalThis.requestAnimationFrame !== 'function'
  ) {
    if (activeReveal && activeReveal.key === key) {
      resetStreamSmoother();
    }
    return targetText;
  }

  const now = nowTimestampMs();
  if (!isStreaming) {
    if (
      !activeReveal ||
      activeReveal.key !== key ||
      activeReveal.pacer.displayedLen >= targetText.length ||
      !targetText.startsWith(activeReveal.target.slice(0, activeReveal.pacer.displayedLen))
    ) {
      if (activeReveal && activeReveal.key === key) {
        resetStreamSmoother();
      }
      return targetText;
    }
    // Gentle post-turn drain: finish revealing the remaining buffered tail over ~200ms.
    activeReveal.isStreaming = false;
    activeReveal.onTick = onTick;
    recordStreamArrival(activeReveal.pacer, targetText.length, now);
    activeReveal.target = targetText;
    if (!activeReveal.pacer.draining) {
      activeReveal.pacer.draining = true;
      activeReveal.pacer.drainStartedMs = now;
    }
    scheduleNextFrame();
    return activeReveal.target.slice(0, activeReveal.pacer.displayedLen);
  }

  if (!activeReveal || activeReveal.key !== key) {
    cancelActiveRaf();
    const pacer = createStreamPacerState(targetText.length, now);
    // When mounting cached/snapshot or already-rendered text (seedDisplayedLen provided), preserve
    // all already-seen characters instead of re-streaming from character 0.
    pacer.displayedLen = seedDisplayedLen !== undefined
      ? clampSeedLen(targetText, seedDisplayedLen)
      : advanceStreamRevealLength(0, targetText, 1 / 60);
    activeReveal = {
      key,
      target: targetText,
      pacer,
      isStreaming: true,
      lastFrameTs: now,
      rafId: null,
      onTick,
    };
  } else {
    activeReveal.isStreaming = true;
    activeReveal.pacer.draining = false;
    activeReveal.onTick = onTick;
    // If target shrank or diverged (e.g. replay/replace), snap cleanly without slicing stale text.
    if (
      targetText.length < activeReveal.pacer.displayedLen ||
      !targetText.startsWith(activeReveal.target.slice(0, activeReveal.pacer.displayedLen))
    ) {
      activeReveal.pacer.displayedLen = targetText.length;
      activeReveal.pacer.carry = 0;
      activeReveal.pacer.lastTargetLen = targetText.length;
    } else if (
      seedDisplayedLen !== undefined && seedDisplayedLen > activeReveal.pacer.displayedLen
    ) {
      const clampedSeed = clampSeedLen(targetText, seedDisplayedLen);
      if (clampedSeed > activeReveal.pacer.displayedLen) {
        activeReveal.pacer.displayedLen = clampedSeed;
        activeReveal.pacer.carry = 0;
        activeReveal.pacer.lastTargetLen = targetText.length;
      }
    } else {
      recordStreamArrival(activeReveal.pacer, targetText.length, now);
    }
    activeReveal.target = targetText;
  }

  if (activeReveal.pacer.displayedLen < activeReveal.target.length) {
    scheduleNextFrame();
    return activeReveal.target.slice(0, activeReveal.pacer.displayedLen);
  }
  return activeReveal.target;
}

/** Computes the initial visible prefix length to avoid re-streaming already-seen text. */
export function resolveStreamingSeedLen(
  body: string,
  suppressReveal: boolean,
  isStreaming: boolean,
  prevDisplayedBody: string | undefined,
): number | undefined {
  if (!body) return undefined;
  if (suppressReveal) return body.length;
  if (isStreaming && prevDisplayedBody && body.startsWith(prevDisplayedBody)) {
    return prevDisplayedBody.length;
  }
  return undefined;
}

/** Cancels any pending rAF reveal frame and resets smoother state (call on session switch/reset). */
export function resetStreamSmoother(): void {
  cancelActiveRaf();
  activeReveal = null;
}
