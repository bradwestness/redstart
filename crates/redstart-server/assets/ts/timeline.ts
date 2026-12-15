/** Keyed in-place timeline reconciler, item signature builder, and live activity indicator. */
import { $, escapeHtml } from '@rs/dom';
import { renderChangesPill } from '@rs/changes_pill';
import * as ps from '@rs/panel_store';
import { getSessionStoreState } from '@rs/session_store';
import { appHooks, scheduleRenderTimeline, state } from '@rs/state';
import { resetStreamSmoother, resolveSmoothedAgentBody } from '@rs/stream_smooth';
import {
  type AgentMessageElement,
  buildSingleTimelineNode,
  patchAgentNode,
} from '@rs/timeline_nodes';
import { closeTurnTelemetryPopover, mapTurnTelemetryToAssistantIndices } from '@rs/turn_telemetry';
import {
  captureTimelineAnchor,
  collectFinalAssistantTurnIndices,
  getAskQuestionToolState,
  groupWebTimelineEntries,
  renderGroupStatusIconHtml,
  restoreTimelineAnchor,
  timelineItemKeyAndSig,
} from '@rs/tool_groups';
import { bindDetailsToggle, patchToolDetailsNode, type RedstartDetailsElement } from '@rs/tools';
import type { TimelineItem, WebState } from '@rs/types';
import { teardownMediaElements } from '@rs/workspace_media';

export { patchAgentNode, timelineItemKeyAndSig };
export type { AgentMessageElement, RedstartDetailsElement };

interface TimelineWebState extends WebState {
  seenTimelineKeys?: Set<string>;
}

interface NoticePillElement extends HTMLElement {
  _rsNoticeTimer?: ReturnType<typeof setTimeout>;
}
let pendingScrollRaf: number | null = null;
let timelineResizeObserver: ResizeObserver | null = null;

function clearPendingScrollRaf(): void {
  if (pendingScrollRaf !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(pendingScrollRaf);
  }
  pendingScrollRaf = null;
}

export function resetTimelineScrollTracking(el?: HTMLElement | null): void {
  const tl = el ?? $('rs-timeline');
  ps.dispatchPanelAction({
    type: 'timeline_scroll_reset',
    trackTop: tl ? tl.scrollTop : 0,
    trackHeight: tl ? tl.scrollHeight : 0,
  });
}

export function syncTimelinePinnedBottom(force = false): void {
  const tl = $('rs-timeline');
  const scroll = ps.getPanelStoreState().timelineScroll;
  if (!tl || (!force && (!state.isPinnedToBottom || scroll.userUp))) return;
  state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 250);
  tl.scrollTop = tl.scrollHeight;
  ps.dispatchPanelAction({
    type: 'timeline_scroll_synced',
    trackTop: tl.scrollTop,
    trackHeight: tl.scrollHeight,
  });
}

function getSeenTimelineKeys(): Set<string> {
  const s: TimelineWebState = state;
  if (!s.seenTimelineKeys) s.seenTimelineKeys = new Set<string>();
  return s.seenTimelineKeys;
}

function scheduleActiveTurnsPollAfterIdle(): void {
  const shouldPoll = Boolean(
    state.ws &&
      state.ws.readyState === WebSocket.OPEN &&
      (state.activeTurns.size > 0 || state.localPromptSessions.size > 0 || state.isGenerating),
  );
  if (!shouldPoll) {
    if (state.activeTurnsTimer !== null) {
      clearTimeout(state.activeTurnsTimer);
      state.activeTurnsTimer = null;
    }
    return;
  }
  if (state.activeTurnsTimer !== null) return;
  state.activeTurnsTimer = setTimeout(() => {
    state.activeTurnsTimer = null;
    void appHooks.syncActiveTurns();
  }, 4000);
}

function renderStreamSmoothTick(): void {
  if (state.renderRaf !== null && typeof globalThis.cancelAnimationFrame === 'function') {
    globalThis.cancelAnimationFrame(state.renderRaf);
    state.renderRaf = null;
  }
  renderTimeline();
}

export function renderTimeline(forceReset = false): void {
  const el = $('rs-timeline');
  if (!el) return;
  const prevScrollTop = el.scrollTop;
  const anchor = !forceReset && !state.isPinnedToBottom ? captureTimelineAnchor(el) : null;
  const seenTimelineKeys = getSeenTimelineKeys();
  if (forceReset) {
    appHooks.hideActiveNudge();
    clearPendingScrollRaf();
    resetStreamSmoother();
    closeTurnTelemetryPopover();
    teardownMediaElements(el);
    el.innerHTML = '';
    seenTimelineKeys.clear();
  }
  const loadingStub = el.querySelector(':scope > .rs-loading-stub');
  if (loadingStub) loadingStub.remove();

  let lastUserIdx = -1;
  state.items.forEach((it, idx) => {
    if (it.type === 'user') lastUserIdx = idx;
  });

  const animateNew = !forceReset && !state.isReplaying;

  const commitNode = (
    container: Element,
    idx: number,
    key: string,
    sig: string,
    node: HTMLElement,
    animateAppend = false,
  ): void => {
    node.dataset.rsKey = key;
    node.dataset.rsSig = sig;
    const isFreshKey = !seenTimelineKeys.has(key);
    seenTimelineKeys.add(key);
    if (animateAppend && isFreshKey) {
      node.classList.add('rs-enter');
      node.addEventListener('animationend', () => node.classList.remove('rs-enter'), {
        once: true,
      });
    }
    const existing = container.children[idx];
    if (existing) {
      teardownMediaElements(existing);
      existing.replaceWith(node);
    } else {
      container.appendChild(node);
    }
  };

  const displayEntries = groupWebTimelineEntries(state.items, state.isGenerating, lastUserIdx);
  const turnTelemetryByIdx = mapTurnTelemetryToAssistantIndices(
    state.sessionId,
    collectFinalAssistantTurnIndices(displayEntries),
    state.isGenerating,
    lastUserIdx,
  );
  let sawActiveStreaming = false;

  const reconcileSingleNode = (
    container: Element,
    slotIdx: number,
    item: TimelineItem,
    idx: number,
    isTopLevel: boolean,
    groupHasTools = false,
  ): void => {
    const isLastTopAgent = isTopLevel && item.type === 'agent' && idx === state.items.length - 1;
    const [key, rawSig] = timelineItemKeyAndSig(item, idx, lastUserIdx);
    const isStreaming = Boolean(state.isGenerating && isLastTopAgent);
    const { renderedBody, isRevealing } = isLastTopAgent
      ? resolveSmoothedAgentBody(
        `${state.sessionId || ''}:${key}`,
        item.body,
        isStreaming,
        renderStreamSmoothTick,
      )
      : { renderedBody: undefined, isRevealing: false };
    if (isRevealing) sawActiveStreaming = true;
    const telemetry = isTopLevel && item.type === 'agent' && !isRevealing
      ? (turnTelemetryByIdx.get(idx) ?? null)
      : null;
    const telemSig = telemetry
      ? `tm${telemetry.id}:${telemetry.output_tokens}:${telemetry.active_tps_x10 ?? 0}`
      : 'tm0';
    const smoothSig = renderedBody !== undefined ? `:dl${renderedBody.length}` : '';
    const sig = item.type === 'agent'
      ? `${rawSig}:${
        isTopLevel
          ? `st${isRevealing ? 1 : 0}:${telemSig}${smoothSig}`
          : `gt${groupHasTools ? 1 : 0}`
      }`
      : rawSig;
    const existing = container.children[slotIdx] as HTMLElement | undefined;
    if (existing && existing.dataset.rsKey === key) {
      if (existing.dataset.rsSig === sig) return;
      if (item.type === 'agent' && existing.classList.contains('rs-agent-msg')) {
        patchAgentNode(
          existing as AgentMessageElement,
          item,
          idx,
          isTopLevel,
          groupHasTools,
          isRevealing,
          animateNew,
          renderedBody,
          telemetry,
        );
        existing.dataset.rsSig = sig;
        return;
      }
      if (item.type === 'tool' && existing.classList.contains('rs-tool-card')) {
        const qState = getAskQuestionToolState(item, idx, lastUserIdx);
        if (!qState.interactive) {
          patchToolDetailsNode(
            existing as RedstartDetailsElement,
            item,
            idx,
            qState.qList,
            qState.answered,
            isTopLevel,
            qState.suppressedByElicitation,
          );
          existing.dataset.rsSig = sig;
          return;
        }
      }
    }
    commitNode(
      container,
      slotIdx,
      key,
      sig,
      buildSingleTimelineNode(
        item,
        idx,
        lastUserIdx,
        isTopLevel,
        groupHasTools,
        isRevealing,
        renderedBody,
        telemetry,
      ),
      animateNew,
    );
  };

  displayEntries.forEach((entry, renderIdx) => {
    if (entry.kind === 'group') {
      const groupHasTools = entry.toolCount > 0;
      const existing = el.children[renderIdx] as HTMLElement | undefined;
      if (
        existing &&
        existing.dataset.rsKey === entry.key &&
        existing.classList.contains('rs-tool-group')
      ) {
        seenTimelineKeys.add(entry.key);
        if (existing.dataset.rsSig === entry.sig) return;
        const iconWrap = existing.querySelector<HTMLElement>(
          ':scope > summary .rs-tool-group-icon',
        );
        const lbl = existing.querySelector<HTMLElement>(':scope > summary .rs-tool-group-label');
        const cnt = existing.querySelector<HTMLElement>(':scope > summary .rs-tool-group-count');
        const body = existing.querySelector<HTMLElement>(':scope > .rs-tool-group-body');
        if (iconWrap && iconWrap.dataset.status !== entry.status) {
          iconWrap.dataset.status = entry.status;
          iconWrap.innerHTML = renderGroupStatusIconHtml(entry.status);
        }
        if (lbl && lbl.textContent !== entry.summary) lbl.textContent = entry.summary;
        if (cnt) {
          cnt.hidden = !groupHasTools;
          if (groupHasTools && cnt.textContent !== String(entry.toolCount)) {
            cnt.textContent = String(entry.toolCount);
          }
        }
        if (body) {
          entry.entries.forEach((child, cIdx) =>
            reconcileSingleNode(body, cIdx, child.item, child.idx, false, groupHasTools)
          );
          while (body.children.length > entry.entries.length) {
            const last = body.lastElementChild;
            if (!last) break;
            teardownMediaElements(last);
            last.remove();
          }
        }
        existing.dataset.rsSig = entry.sig;
        return;
      }
      const grp: RedstartDetailsElement = document.createElement('details');
      grp.className = 'rs-tool-group';
      const sum = document.createElement('summary');
      sum.className = 'rs-tool-group-sum';
      sum.innerHTML = `<span class="rs-tool-group-icon" data-status="${escapeHtml(entry.status)}">${
        renderGroupStatusIconHtml(entry.status)
      }</span><span class="rs-tool-group-label rs-mono">${
        escapeHtml(entry.summary)
      }</span><span class="rs-tool-group-count rs-mono"${
        groupHasTools ? '' : ' hidden'
      }>${entry.toolCount}</span>`;
      const body = document.createElement('div');
      body.className = 'rs-tool-group-body';
      entry.entries.forEach((child, cIdx) =>
        reconcileSingleNode(body, cIdx, child.item, child.idx, false, groupHasTools)
      );
      grp.append(sum, body);
      bindDetailsToggle(grp, entry.key, false);
      commitNode(el, renderIdx, entry.key, entry.sig, grp, animateNew);
      return;
    }
    reconcileSingleNode(el, renderIdx, entry.item, entry.idx, true);
  });
  if (!sawActiveStreaming) resetStreamSmoother();

  while (el.children.length > displayEntries.length) {
    const last = el.lastElementChild;
    if (!last) break;
    teardownMediaElements(last);
    last.remove();
  }
  if (state.isPinnedToBottom) {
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
    if (
      forceReset &&
      !state.isGenerating &&
      state.items.length > 0 &&
      typeof globalThis.requestAnimationFrame === 'function'
    ) {
      clearPendingScrollRaf();
      const snapSid = state.sessionId;
      const snapLoadGen = getSessionStoreState().loadGen;
      pendingScrollRaf = globalThis.requestAnimationFrame(() => {
        pendingScrollRaf = null;
        if (
          !state.isPinnedToBottom ||
          state.isGenerating ||
          ps.getPanelStoreState().timelineScroll.userUp ||
          state.sessionId !== snapSid ||
          getSessionStoreState().loadGen !== snapLoadGen
        ) {
          return;
        }
        syncTimelinePinnedBottom(true);
      });
    }
  } else {
    restoreTimelineAnchor(el, anchor, prevScrollTop);
    ps.dispatchPanelAction({
      type: 'timeline_scroll_synced',
      trackTop: el.scrollTop,
      trackHeight: el.scrollHeight,
    });
  }
  appHooks.updateJumpLatestBtn();
  renderChangesPill();
  appHooks.syncActiveNudge();
  if (forceReset && !state.isReplaying && !state.isGenerating) {
    appHooks.evaluateNudgesSoon(800);
  }
}

export function setLiveActivity(label: string | null): void {
  const nextLabel = label ? String(label) : null;
  const nextGen = Boolean(nextLabel);
  const changed = state.isGenerating !== nextGen || state.activityLabel !== nextLabel;
  state.isGenerating = nextGen;
  state.activityLabel = nextLabel;
  const stopBtn = $<HTMLButtonElement>('rs-stop-btn');
  const pill = $<NoticePillElement>('rs-activity-pill');
  const bar = $('rs-live-progress');
  if (stopBtn) {
    stopBtn.classList.toggle('is-visible', nextGen);
    stopBtn.disabled = !nextGen;
    stopBtn.tabIndex = nextGen ? 0 : -1;
    stopBtn.setAttribute('aria-hidden', nextGen ? 'false' : 'true');
  }
  if (bar) bar.hidden = !nextGen;
  if (nextGen) appHooks.hideActiveNudge();
  else {
    if (state.isReplaying) resetStreamSmoother();
    if (changed) appHooks.evaluateNudgesSoon(1200);
  }
  appHooks.syncComposerActionButton();
  if (pill) {
    if (nextLabel) {
      if (pill._rsNoticeTimer !== undefined) clearTimeout(pill._rsNoticeTimer);
      if (pill.dataset) delete pill.dataset.rsNotice;
      pill.hidden = false;
      let textEl = pill.querySelector<HTMLElement>('.rs-activity-text');
      if (!textEl) {
        pill.innerHTML =
          '<span class="rs-live-dot" aria-hidden="true"></span><span class="rs-activity-text"></span>';
        textEl = pill.querySelector<HTMLElement>('.rs-activity-text');
      }
      if (textEl && textEl.textContent !== nextLabel) {
        textEl.textContent = nextLabel;
        textEl.classList.remove('is-swapping');
        void textEl.offsetWidth;
        textEl.classList.add('is-swapping');
      }
    } else if (!(pill.dataset && pill.dataset.rsNotice === '1')) {
      if (pill._rsNoticeTimer !== undefined) clearTimeout(pill._rsNoticeTimer);
      if (pill.dataset) delete pill.dataset.rsNotice;
      pill.hidden = true;
      pill.textContent = '';
    }
  }
  if (changed && !state.isReplaying) {
    scheduleRenderTimeline();
    appHooks.renderPlanBar();
    if (!nextGen) scheduleActiveTurnsPollAfterIdle();
  }
  appHooks.syncTabStatus();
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
  };
  tl.addEventListener('wheel', (ev: Event) => {
    const dy = (ev as WheelEvent).deltaY;
    if (dy < 0) markUserScrollUp();
    else if (dy > 0) ps.dispatchPanelAction({ type: 'timeline_user_wheel_down' });
  }, { passive: true });
  tl.addEventListener('touchstart', markUserScrollUp, { passive: true });
  tl.addEventListener('load', () => {
    if (state.isPinnedToBottom && !ps.getPanelStoreState().timelineScroll.userUp) {
      syncTimelinePinnedBottom();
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
    if (decision.clearPendingRaf) clearPendingScrollRaf();
    if (decision.repinBottom) {
      syncTimelinePinnedBottom(true);
      return;
    }
    state.isPinnedToBottom = decision.nextPinned;
    if (decision.clearUnseen) state.unseenUpdates = 0;
    if (decision.notifyJumpLatest) onUpdateJumpLatest();
  }, { passive: true });
}

export function renderTimelineLoadingShimmer(): string {
  return '<div class="rs-loading-stub rs-shimmer-stack" role="status" aria-label="Loading conversation">' +
    '<div class="rs-shimmer-block is-user"><div class="rs-shimmer-line" style="width:72%"></div><div class="rs-shimmer-line" style="width:46%"></div></div>' +
    '<div class="rs-shimmer-block"><div class="rs-shimmer-tool-row"><span class="rs-shimmer-dot"></span><span class="rs-shimmer-line" style="width:38%;height:0.68rem;"></span></div><div class="rs-shimmer-line" style="width:94%"></div><div class="rs-shimmer-line" style="width:88%"></div><div class="rs-shimmer-line" style="width:62%"></div></div>' +
    '<div class="rs-shimmer-block is-user"><div class="rs-shimmer-line" style="width:58%"></div></div>' +
    '<div class="rs-shimmer-block"><div class="rs-shimmer-line" style="width:91%"></div><div class="rs-shimmer-line" style="width:78%"></div><div class="rs-shimmer-line" style="width:52%"></div></div></div>';
}

appHooks.renderTimeline = renderTimeline;
appHooks.syncTimelinePinnedBottom = syncTimelinePinnedBottom;
appHooks.setLiveActivity = setLiveActivity;
appHooks.renderTimelineLoadingShimmer = renderTimelineLoadingShimmer;
