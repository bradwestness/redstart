/** Timeline scroll-pin tracking and exponential-decay smooth scroll follower for streaming text. */
import { $ } from '@rs/dom';
import * as ps from '@rs/panel_store';
import { getSessionStoreState } from '@rs/session_store';
import { state } from '@rs/state';
import { hasAnyActiveStreamReveal, resetStreamSmoother } from '@rs/stream_smooth';
import { restoreTimelineAnchor, type TimelineAnchor } from '@rs/tool_groups';
import { teardownMediaElements } from '@rs/workspace_media';

export interface ScrollRestoreTarget {
  scrollTop: number;
  anchor?: TimelineAnchor | null;
}

const SCROLL_SNAP_EPSILON_PX = 1.0;
const SCROLL_TELEPORT_THRESHOLD_PX = 900.0;
const SCROLL_DAMPING_K = 18.0;
const SCROLL_MIN_DT_SECS = 1 / 240;
const SCROLL_MAX_DT_SECS = 0.08;

let pendingScrollRaf: number | null = null;
let smoothFollowRaf: number | null = null;
let smoothFollowLastTs = 0;
let timelineResizeObserver: ResizeObserver | null = null;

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

/**
 * Computes one exponential-decay scroll step toward the bottom target.
 * Snaps immediately for sub-pixel remainders or large teleports (> 900 px).
 */
export function computeSmoothScrollStepPx(remainingPx: number, dtSecs: number): number {
  if (remainingPx <= 0) return 0;
  if (
    remainingPx <= SCROLL_SNAP_EPSILON_PX ||
    remainingPx >= SCROLL_TELEPORT_THRESHOLD_PX
  ) {
    return remainingPx;
  }
  const safeDt = Math.max(SCROLL_MIN_DT_SECS, Math.min(SCROLL_MAX_DT_SECS, dtSecs));
  const factor = 1 - Math.exp(-SCROLL_DAMPING_K * safeDt);
  return Math.min(remainingPx, Math.max(1, remainingPx * factor));
}

export function clearPendingScrollRaf(): void {
  if (pendingScrollRaf !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(pendingScrollRaf);
  }
  pendingScrollRaf = null;
}

export function cancelPendingRenderTimeline(): void {
  if (state.renderRaf !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(state.renderRaf);
  }
  state.renderRaf = null;
}

export function clearSmoothScrollFollow(): void {
  if (smoothFollowRaf !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(smoothFollowRaf);
  }
  smoothFollowRaf = null;
  smoothFollowLastTs = 0;
}

export function setPendingScrollRaf(id: number | null): void {
  pendingScrollRaf = id;
}

/**
 * Re-applies either pinned-bottom or a saved scroll anchor on the next animation frame after
 * initial DOM layout settles on a session switch, cancelling cleanly if the user scrolls first.
 */
export function schedulePostLayoutScrollRestore(
  el: HTMLElement,
  restoreScroll: ScrollRestoreTarget | null,
): void {
  if (typeof globalThis.requestAnimationFrame !== 'function') return;
  clearPendingScrollRaf();
  const snapSid = state.sessionId;
  const snapLoadGen = getSessionStoreState().loadGen;
  setPendingScrollRaf(
    globalThis.requestAnimationFrame(() => {
      setPendingScrollRaf(null);
      if (
        ps.getPanelStoreState().timelineScroll.userUp ||
        state.sessionId !== snapSid ||
        getSessionStoreState().loadGen !== snapLoadGen
      ) {
        return;
      }
      if (restoreScroll) {
        if (state.isPinnedToBottom) return;
        state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 250);
        restoreTimelineAnchor(el, restoreScroll.anchor, restoreScroll.scrollTop);
        ps.dispatchPanelAction({
          type: 'timeline_scroll_synced',
          trackTop: el.scrollTop,
          trackHeight: el.scrollHeight,
        });
        return;
      }
      if (!state.isPinnedToBottom || hasAnyActiveStreamReveal()) return;
      syncTimelinePinnedBottom(true);
    }),
  );
}

export function resetTimelineScrollTracking(el?: HTMLElement | null): void {
  clearPendingScrollRaf();
  clearSmoothScrollFollow();
  const tl = el ?? $('rs-timeline');
  ps.dispatchPanelAction({
    type: 'timeline_scroll_reset',
    trackTop: tl ? tl.scrollTop : 0,
    trackHeight: tl ? tl.scrollHeight : 0,
  });
}

/** Cancels stale render/stream/scroll rAFs and mounts the loading shimmer cleanly. */
export function mountTimelineLoadingShimmer(tl: HTMLElement | null, shimmerHtml: string): void {
  cancelPendingRenderTimeline();
  resetStreamSmoother();
  if (!tl) return;
  teardownMediaElements(tl);
  tl.innerHTML = shimmerHtml;
  state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
  tl.scrollTop = tl.scrollHeight;
  resetTimelineScrollTracking(tl);
}

export function syncTimelinePinnedBottom(force = false): void {
  const tl = $('rs-timeline');
  const scroll = ps.getPanelStoreState().timelineScroll;
  if (!tl || (!force && (!state.isPinnedToBottom || scroll.userUp))) return;
  clearSmoothScrollFollow();
  state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 250);
  tl.scrollTop = tl.scrollHeight;
  ps.dispatchPanelAction({
    type: 'timeline_scroll_synced',
    trackTop: tl.scrollTop,
    trackHeight: tl.scrollHeight,
  });
}

function stepSmoothFollowFrame(ts: number): void {
  smoothFollowRaf = null;
  const tl = $('rs-timeline');
  const scroll = ps.getPanelStoreState().timelineScroll;
  if (!tl || !state.isPinnedToBottom || scroll.userUp) {
    smoothFollowLastTs = 0;
    return;
  }
  const maxTop = Math.max(0, tl.scrollHeight - tl.clientHeight);
  const remaining = maxTop - tl.scrollTop;
  if (remaining <= 0) {
    smoothFollowLastTs = 0;
    return;
  }
  const prevTs = smoothFollowLastTs;
  const frameTs = prevTs > 0 && ts < prevTs ? prevTs + 16 : ts;
  const dtSecs = prevTs > 0 ? Math.max(SCROLL_MIN_DT_SECS, (frameTs - prevTs) / 1000) : 1 / 60;
  smoothFollowLastTs = frameTs;

  const step = computeSmoothScrollStepPx(remaining, dtSecs);
  const beforeTop = tl.scrollTop;
  state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 250);
  tl.scrollTop = Math.min(maxTop, beforeTop + step);
  ps.dispatchPanelAction({
    type: 'timeline_scroll_synced',
    trackTop: tl.scrollTop,
    trackHeight: tl.scrollHeight,
  });
  // Stop cleanly if the browser clamped scrollTop (e.g. fractional DPR rounding at bottom).
  if (tl.scrollTop <= beforeTop) {
    smoothFollowLastTs = 0;
    return;
  }
  if (maxTop - tl.scrollTop > SCROLL_SNAP_EPSILON_PX) {
    smoothFollowRaf = globalThis.requestAnimationFrame(stepSmoothFollowFrame);
  } else {
    tl.scrollTop = maxTop;
    smoothFollowLastTs = 0;
  }
}

/**
 * Pins `el` to the bottom after a render pass: snaps immediately on `forceReset` or non-streaming
 * renders, and smoothly glides over line-wrap growth while actively streaming.
 */
export function followTimelinePinnedBottom(
  el: HTMLElement,
  forceReset: boolean,
  isStreamingActive: boolean,
): void {
  const scroll = ps.getPanelStoreState().timelineScroll;
  const canSmooth = !forceReset &&
    isStreamingActive &&
    !scroll.userUp &&
    el.clientHeight > 0 &&
    !prefersReducedMotion() &&
    typeof globalThis.requestAnimationFrame === 'function';

  if (canSmooth) {
    const maxTop = Math.max(0, el.scrollHeight - el.clientHeight);
    const remaining = maxTop - el.scrollTop;
    if (remaining > SCROLL_SNAP_EPSILON_PX && remaining < SCROLL_TELEPORT_THRESHOLD_PX) {
      state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 250);
      if (smoothFollowRaf === null) {
        smoothFollowLastTs = typeof performance !== 'undefined' ? performance.now() : Date.now();
        smoothFollowRaf = globalThis.requestAnimationFrame(stepSmoothFollowFrame);
      }
      ps.dispatchPanelAction({
        type: 'timeline_scroll_synced',
        trackTop: el.scrollTop,
        trackHeight: el.scrollHeight,
      });
      return;
    }
  }

  clearSmoothScrollFollow();
  if (forceReset) {
    state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
  }
  el.scrollTop = el.scrollHeight;
  ps.dispatchPanelAction({
    type: 'timeline_scroll_synced',
    trackTop: el.scrollTop,
    trackHeight: el.scrollHeight,
    clearUserUp: forceReset,
  });
}

export function bindTimelineScrollTracking(onUpdateJumpLatest: () => void): void {
  const tl = $('rs-timeline');
  if (!tl) return;
  const syncTimelineGutter = (): void => {
    const gutter = Math.max(0, (tl.offsetWidth || 0) - (tl.clientWidth || 0));
    const main = tl.closest?.('.rs-main') as HTMLElement | null;
    main?.style?.setProperty?.('--rs-timeline-gutter', `${gutter}px`);
  };
  syncTimelineGutter();
  if (typeof globalThis.addEventListener === 'function') {
    globalThis.addEventListener('resize', syncTimelineGutter, { passive: true });
  }
  resetTimelineScrollTracking(tl);
  const markUserScrollUp = (): void => {
    ps.dispatchPanelAction({ type: 'timeline_user_scroll_up' });
    state.autoScrollingUntil = 0;
    clearPendingScrollRaf();
    clearSmoothScrollFollow();
  };
  tl.addEventListener('wheel', (ev: Event) => {
    const dy = (ev as WheelEvent).deltaY;
    if (dy < 0) markUserScrollUp();
    else if (dy > 0) ps.dispatchPanelAction({ type: 'timeline_user_wheel_down' });
  }, { passive: true });
  tl.addEventListener('touchstart', markUserScrollUp, { passive: true });
  tl.addEventListener('load', () => {
    if (state.isPinnedToBottom && !ps.getPanelStoreState().timelineScroll.userUp) {
      if (state.isGenerating || hasAnyActiveStreamReveal()) {
        followTimelinePinnedBottom(tl, false, true);
      } else {
        syncTimelinePinnedBottom();
      }
    }
  }, true);
  if (typeof ResizeObserver === 'function') {
    timelineResizeObserver?.disconnect();
    timelineResizeObserver = new ResizeObserver(() => {
      if (state.isPinnedToBottom && !ps.getPanelStoreState().timelineScroll.userUp) {
        syncTimelinePinnedBottom();
      }
    });
    timelineResizeObserver.observe(tl);
  }
  tl.addEventListener('scroll', () => {
    const decision = ps.evaluateTimelineScrollStep(ps.getPanelStoreState().timelineScroll, {
      curTop: tl.scrollTop,
      curHeight: tl.scrollHeight,
      clientHeight: tl.clientHeight,
      isPinnedToBottom: state.isPinnedToBottom,
      autoScrollingUntil: state.autoScrollingUntil,
      nowMs: Date.now(),
    });
    ps.dispatchPanelAction({ type: 'timeline_scroll_applied', next: decision.nextScroll });
    if (decision.clearAutoWindow) state.autoScrollingUntil = 0;
    if (decision.clearPendingRaf) {
      clearPendingScrollRaf();
      clearSmoothScrollFollow();
    }
    if (decision.repinBottom) {
      syncTimelinePinnedBottom(true);
      return;
    }
    state.isPinnedToBottom = decision.nextPinned;
    if (decision.clearUnseen) state.unseenUpdates = 0;
    if (decision.notifyJumpLatest) onUpdateJumpLatest();
  }, { passive: true });
}
