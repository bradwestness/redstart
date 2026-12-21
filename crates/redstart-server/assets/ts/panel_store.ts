/** Single-writer panel poller, attention inbox, server-update, and timeline scroll-pin store. */
import { EffectSlotManager } from '@rs/effect_slots';
import { createStore } from '@rs/store';

export const PANEL_EFFECT_SLOTS = {
  WS_FILES: 'ws-files',
  CHANGES_POLL: 'changes-poll',
  DYNAMIC_PANELS_BADGE: 'dynamic-panels-badge',
  LSP_DIAGNOSTICS: 'lsp-diagnostics',
  SERVER_UPDATE_BG: 'server-update-bg',
  SERVER_UPDATE_RESTART: 'server-update-restart',
} as const;

export interface AvailableServerUpdate {
  latestVersion: string;
  currentVersion: string;
}

export interface TimelineScrollState {
  readonly trackTop: number;
  readonly trackHeight: number;
  readonly userUp: boolean;
}

export interface TimelineScrollInput {
  readonly curTop: number;
  readonly curHeight: number;
  readonly clientHeight: number;
  readonly isPinnedToBottom: boolean;
  readonly autoScrollingUntil: number;
  readonly nowMs: number;
}

export interface TimelineScrollDecision {
  readonly nextScroll: TimelineScrollState;
  readonly nextPinned: boolean;
  readonly clearAutoWindow: boolean;
  readonly clearPendingRaf: boolean;
  readonly repinBottom: boolean;
  readonly clearUnseen: boolean;
  readonly notifyJumpLatest: boolean;
}

export interface AttentionPanelState {
  readonly popoverOpen: boolean;
  readonly inFlightGetCount: number;
  readonly inFlightMarkReadCount: number;
  readonly inFlightHtmxMutationCount: number;
  readonly activePostCount: number;
  readonly activePostFailed: boolean;
  readonly deferredRefreshPending: boolean;
  readonly lastSwapHadFeedback: boolean;
}

export interface HostPanelState {
  readonly inFlight: boolean;
  readonly requestSeq: number;
}

export interface InspectorPanelSeqState {
  readonly changes: number;
  readonly history: number;
  readonly panels: number;
}

export interface ServerUpdatePanelState {
  readonly availableUpdateInfo: AvailableServerUpdate | null;
  readonly lastBgCheckedVersion: string;
  readonly restartPollGen: number;
}

export interface PanelStoreState {
  readonly timelineScroll: TimelineScrollState;
  readonly attention: AttentionPanelState;
  readonly host: HostPanelState;
  readonly inspectorSeq: InspectorPanelSeqState;
  readonly serverUpdate: ServerUpdatePanelState;
}

export type PanelStoreAction =
  | {
    readonly type: 'timeline_scroll_reset';
    readonly trackTop: number;
    readonly trackHeight: number;
  }
  | { readonly type: 'timeline_user_scroll_up' }
  | { readonly type: 'timeline_user_wheel_down' }
  | {
    readonly type: 'timeline_scroll_synced';
    readonly trackTop: number;
    readonly trackHeight: number;
    readonly clearUserUp?: boolean;
  }
  | { readonly type: 'timeline_scroll_applied'; readonly next: TimelineScrollState }
  | { readonly type: 'attention_popover_set'; readonly open: boolean }
  | { readonly type: 'attention_get_started' }
  | { readonly type: 'attention_get_finished' }
  | { readonly type: 'attention_mark_read_started' }
  | { readonly type: 'attention_mark_read_finished' }
  | { readonly type: 'attention_htmx_mutation_started' }
  | { readonly type: 'attention_htmx_mutation_finished'; readonly failed: boolean }
  | { readonly type: 'attention_post_started' }
  | { readonly type: 'attention_post_failed' }
  | { readonly type: 'attention_post_finished' }
  | { readonly type: 'attention_deferred_refresh_set'; readonly pending: boolean }
  | { readonly type: 'attention_feedback_set'; readonly hasFeedback: boolean }
  | { readonly type: 'attention_reset' }
  | { readonly type: 'host_request_started' }
  | { readonly type: 'host_request_finished'; readonly seq: number }
  | { readonly type: 'host_request_aborted' }
  | { readonly type: 'host_reset' }
  | { readonly type: 'inspector_panel_bumped'; readonly tab: 'changes' | 'history' | 'panels' }
  | { readonly type: 'inspector_reset' }
  | { readonly type: 'server_update_available_set'; readonly info: AvailableServerUpdate | null }
  | { readonly type: 'server_update_bg_checked_set'; readonly version: string }
  | { readonly type: 'server_update_restart_bumped' }
  | { readonly type: 'server_update_reset' };

function createInitialAttentionState(): AttentionPanelState {
  return {
    popoverOpen: false,
    inFlightGetCount: 0,
    inFlightMarkReadCount: 0,
    inFlightHtmxMutationCount: 0,
    activePostCount: 0,
    activePostFailed: false,
    deferredRefreshPending: false,
    lastSwapHadFeedback: false,
  };
}

let monotonicRestartPollGen = 0;

function nextRestartPollGen(): number {
  monotonicRestartPollGen += 1;
  return monotonicRestartPollGen;
}

function createInitialPanelStoreState(): PanelStoreState {
  return {
    timelineScroll: { trackTop: 0, trackHeight: 0, userUp: false },
    attention: createInitialAttentionState(),
    host: { inFlight: false, requestSeq: 0 },
    inspectorSeq: { changes: 0, history: 0, panels: 0 },
    serverUpdate: {
      availableUpdateInfo: null,
      lastBgCheckedVersion: '',
      restartPollGen: nextRestartPollGen(),
    },
  };
}

/** Pure scroll-pin decision function for `#rs-timeline` scroll events. */
export function evaluateTimelineScrollStep(
  prev: TimelineScrollState,
  input: TimelineScrollInput,
): TimelineScrollDecision {
  const { curTop, curHeight, clientHeight, isPinnedToBottom, autoScrollingUntil, nowMs } = input;
  const scrolledUp = curTop < prev.trackTop;
  const contentGrew = curHeight > prev.trackHeight;
  const near = curHeight - curTop - clientHeight <= 48;
  const inAutoWindow = nowMs < autoScrollingUntil;

  if (scrolledUp && !near && isPinnedToBottom && (prev.userUp || !inAutoWindow)) {
    return {
      nextScroll: { trackTop: curTop, trackHeight: curHeight, userUp: false },
      nextPinned: false,
      clearAutoWindow: true,
      clearPendingRaf: true,
      repinBottom: false,
      clearUnseen: false,
      notifyJumpLatest: true,
    };
  }
  if (inAutoWindow) {
    return {
      nextScroll: {
        trackTop: curTop,
        trackHeight: curHeight,
        userUp: isPinnedToBottom && near ? false : prev.userUp,
      },
      nextPinned: isPinnedToBottom,
      clearAutoWindow: false,
      clearPendingRaf: false,
      repinBottom: false,
      clearUnseen: false,
      notifyJumpLatest: false,
    };
  }
  const grewWhilePinned = contentGrew && curTop >= prev.trackTop && !prev.userUp;
  if (isPinnedToBottom && !near && grewWhilePinned) {
    return {
      nextScroll: { trackTop: curTop, trackHeight: curHeight, userUp: prev.userUp },
      nextPinned: true,
      clearAutoWindow: false,
      clearPendingRaf: false,
      repinBottom: true,
      clearUnseen: false,
      notifyJumpLatest: false,
    };
  }
  const nextUserUp = near ? false : prev.userUp;
  const pinnedChanged = near !== isPinnedToBottom;
  return {
    nextScroll: { trackTop: curTop, trackHeight: curHeight, userUp: nextUserUp },
    nextPinned: near,
    clearAutoWindow: false,
    clearPendingRaf: false,
    repinBottom: false,
    clearUnseen: pinnedChanged && near,
    notifyJumpLatest: pinnedChanged,
  };
}

function reduceAttention(
  prev: AttentionPanelState,
  action: PanelStoreAction,
): AttentionPanelState | null {
  switch (action.type) {
    case 'attention_popover_set':
      return prev.popoverOpen === action.open ? prev : { ...prev, popoverOpen: action.open };
    case 'attention_get_started':
      return { ...prev, inFlightGetCount: prev.inFlightGetCount + 1 };
    case 'attention_get_finished':
      return { ...prev, inFlightGetCount: Math.max(0, prev.inFlightGetCount - 1) };
    case 'attention_mark_read_started':
      return { ...prev, inFlightMarkReadCount: prev.inFlightMarkReadCount + 1 };
    case 'attention_mark_read_finished':
      return { ...prev, inFlightMarkReadCount: Math.max(0, prev.inFlightMarkReadCount - 1) };
    case 'attention_htmx_mutation_started':
      return {
        ...prev,
        inFlightHtmxMutationCount: prev.inFlightHtmxMutationCount + 1,
        lastSwapHadFeedback: false,
      };
    case 'attention_htmx_mutation_finished':
      return {
        ...prev,
        inFlightHtmxMutationCount: Math.max(0, prev.inFlightHtmxMutationCount - 1),
        activePostFailed: prev.activePostFailed || action.failed,
      };
    case 'attention_post_started':
      return {
        ...prev,
        activePostCount: prev.activePostCount + 1,
        activePostFailed: false,
        lastSwapHadFeedback: false,
      };
    case 'attention_post_failed':
      return prev.activePostFailed ? prev : { ...prev, activePostFailed: true };
    case 'attention_post_finished':
      return {
        ...prev,
        activePostCount: Math.max(0, prev.activePostCount - 1),
        activePostFailed: false,
      };
    case 'attention_deferred_refresh_set':
      return prev.deferredRefreshPending === action.pending
        ? prev
        : { ...prev, deferredRefreshPending: action.pending };
    case 'attention_feedback_set':
      return prev.lastSwapHadFeedback === action.hasFeedback
        ? prev
        : { ...prev, lastSwapHadFeedback: action.hasFeedback };
    case 'attention_reset':
      return createInitialAttentionState();
    default:
      return null;
  }
}

export function reducePanelStore(
  prev: PanelStoreState,
  action: PanelStoreAction,
): PanelStoreState {
  const nextAttention = reduceAttention(prev.attention, action);
  if (nextAttention !== null) {
    return Object.is(nextAttention, prev.attention) ? prev : { ...prev, attention: nextAttention };
  }
  switch (action.type) {
    case 'timeline_scroll_reset':
      return {
        ...prev,
        timelineScroll: {
          trackTop: action.trackTop,
          trackHeight: action.trackHeight,
          userUp: false,
        },
      };
    case 'timeline_user_scroll_up':
      return prev.timelineScroll.userUp
        ? prev
        : { ...prev, timelineScroll: { ...prev.timelineScroll, userUp: true } };
    case 'timeline_user_wheel_down':
      return !prev.timelineScroll.userUp
        ? prev
        : { ...prev, timelineScroll: { ...prev.timelineScroll, userUp: false } };
    case 'timeline_scroll_synced':
      return {
        ...prev,
        timelineScroll: {
          trackTop: action.trackTop,
          trackHeight: action.trackHeight,
          userUp: action.clearUserUp ? false : prev.timelineScroll.userUp,
        },
      };
    case 'timeline_scroll_applied':
      return { ...prev, timelineScroll: action.next };
    case 'host_request_started':
      return { ...prev, host: { inFlight: true, requestSeq: prev.host.requestSeq + 1 } };
    case 'host_request_finished':
      return action.seq === prev.host.requestSeq && prev.host.inFlight
        ? { ...prev, host: { ...prev.host, inFlight: false } }
        : prev;
    case 'host_request_aborted':
      return { ...prev, host: { inFlight: false, requestSeq: prev.host.requestSeq + 1 } };
    case 'host_reset':
      return { ...prev, host: { inFlight: false, requestSeq: 0 } };
    case 'inspector_panel_bumped':
      return {
        ...prev,
        inspectorSeq: {
          ...prev.inspectorSeq,
          [action.tab]: prev.inspectorSeq[action.tab] + 1,
        },
      };
    case 'inspector_reset':
      return { ...prev, inspectorSeq: { changes: 0, history: 0, panels: 0 } };
    case 'server_update_available_set':
      return Object.is(action.info, prev.serverUpdate.availableUpdateInfo)
        ? prev
        : { ...prev, serverUpdate: { ...prev.serverUpdate, availableUpdateInfo: action.info } };
    case 'server_update_bg_checked_set':
      return action.version === prev.serverUpdate.lastBgCheckedVersion
        ? prev
        : { ...prev, serverUpdate: { ...prev.serverUpdate, lastBgCheckedVersion: action.version } };
    case 'server_update_restart_bumped':
      return {
        ...prev,
        serverUpdate: {
          ...prev.serverUpdate,
          restartPollGen: nextRestartPollGen(),
        },
      };
    case 'server_update_reset':
      return {
        ...prev,
        serverUpdate: {
          availableUpdateInfo: null,
          lastBgCheckedVersion: '',
          restartPollGen: nextRestartPollGen(),
        },
      };
    default:
      return prev;
  }
}

export const panelStore = createStore(createInitialPanelStoreState, reducePanelStore);
export const panelEffects = new EffectSlotManager();

export function getPanelStoreState(): PanelStoreState {
  return panelStore.getState();
}

export function dispatchPanelAction(action: PanelStoreAction): PanelStoreState {
  return panelStore.dispatch(action);
}

export function resetPanelStore(): void {
  panelEffects.reset();
  panelStore.reset();
}
