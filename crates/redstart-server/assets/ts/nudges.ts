/** Cross-platform contextual feature-discovery nudges & anchored coach marks (Web UI). */
import { $ } from '@rs/dom';
import {
  ANCHOR_RING_CLASS,
  buildNudgePopoverElement,
  findAnchorElement,
  hasBlockingWebOverlay,
  isElementVisibleForAnchor,
  observeWebBlockingOverlays,
  POPOVER_ID,
  positionNudgePopover,
} from '@rs/nudge_dom';
import { appHooks, showTransientNotice, state } from '@rs/state';

export type NudgeId =
  | 'driving_mode'
  | 'host_switcher'
  | 'file_mentions'
  | 'slash_commands'
  | 'prompt_queue'
  | 'diagram_export'
  | 'git_actions';

export type NudgeTipState = 'active' | 'dismissed' | 'used';

export const ALL_NUDGE_IDS: readonly NudgeId[] = [
  'driving_mode',
  'host_switcher',
  'file_mentions',
  'slash_commands',
  'prompt_queue',
  'diagram_export',
  'git_actions',
];

export interface WebNudgeSpec {
  id: NudgeId;
  title: string;
  body: string;
  anchorSelector: string;
  priority: number;
  isContextualMatch: () => boolean;
}

interface StoredNudgeCache {
  enabled: boolean;
  states: Partial<Record<NudgeId, NudgeTipState>>;
}

const STORAGE_KEY = 'rs_nudges_v1';
const DISMISS_COOLDOWN_MS = 25_000;
const INITIAL_SETTLE_MS = 1_400;
const SYNC_FALLBACK_MS = 2_600;

export const WEB_NUDGES: readonly WebNudgeSpec[] = [
  {
    id: 'diagram_export',
    title: 'Export diagrams in multiple formats',
    body: 'Click Export on any diagram to download SVG, high-res PNG, or Mermaid source.',
    anchorSelector:
      '.rs-svg-card[data-svg-ready="1"] .rs-svg-dl:not([hidden]), .rs-svg-card[data-svg-ready="1"]',
    priority: 10,
    isContextualMatch: () => Boolean(document.querySelector('.rs-svg-card[data-svg-ready="1"]')),
  },
  {
    id: 'git_actions',
    title: 'Stage, commit & push in-app',
    body:
      'Open Workspace Changes to stage files, commit, switch branches, or push without spending an agent turn.',
    anchorSelector: '#rs-branch-pill:not([hidden]), #rs-ws-toggle-btn',
    priority: 20,
    isContextualMatch: () => (state.gitStatus?.files?.length ?? 0) > 0,
  },
  {
    id: 'host_switcher',
    title: 'Switch hosts & manage peers',
    body:
      'Click your hostname to jump between tailnet machines, wake sleeping hosts, or sync settings.',
    anchorSelector: '#rs-host-switcher-btn',
    priority: 30,
    isContextualMatch: () => Boolean(state.ws && state.ws.readyState === WebSocket.OPEN),
  },
  {
    id: 'file_mentions',
    title: 'Reference files with @',
    body:
      'Type @ followed by a filename to search and attach workspace files directly into your prompt.',
    anchorSelector: '#rs-prompt-input',
    priority: 40,
    isContextualMatch: () => state.wsFiles.length > 0,
  },
  {
    id: 'slash_commands',
    title: 'Quick commands with /',
    body: 'Type / to browse agent slash commands, /compact, /usage, or installed skills.',
    anchorSelector: '#rs-prompt-input',
    priority: 50,
    isContextualMatch: () =>
      Boolean(state.ws && state.ws.readyState === WebSocket.OPEN) &&
      (state.slashCommands.length > 0 || state.items.length > 0),
  },
  {
    id: 'prompt_queue',
    title: 'Queue follow-ups while busy',
    body:
      'Send another message while an agent is replying to queue it—or switch to Interrupt mode in Preferences.',
    anchorSelector: '#rs-send-btn',
    priority: 60,
    isContextualMatch: () => state.items.length >= 2,
  },
];

let tipsEnabled = true;
const tipStates = new Map<NudgeId, NudgeTipState>();
let cacheLoaded = false;
let prefsSynced = false;
let activeNudgeId: NudgeId | null = null;
let activeAnchorEl: HTMLElement | null = null;
let lastDismissedAt = 0;
let evalTimer: ReturnType<typeof setTimeout> | null = null;
let syncFallbackTimer: ReturnType<typeof setTimeout> | null = null;
let globalListenersBound = false;
let disconnectOverlayObservers: (() => void) | null = null;
let pushPrefsFn: ((patch: Record<string, string>) => Promise<void> | void) | null = null;

function isNudgeTipState(v: unknown): v is NudgeTipState {
  return v === 'active' || v === 'dismissed' || v === 'used';
}

function isNudgeId(v: string): v is NudgeId {
  return (ALL_NUDGE_IDS as readonly string[]).includes(v);
}

function loadLocalCacheOnce(): void {
  if (cacheLoaded) return;
  cacheLoaded = true;
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as StoredNudgeCache;
    if (typeof parsed.enabled === 'boolean') tipsEnabled = parsed.enabled;
    if (parsed.states && typeof parsed.states === 'object') {
      for (const [k, v] of Object.entries(parsed.states)) {
        if (isNudgeId(k) && isNudgeTipState(v)) tipStates.set(k, v);
      }
    }
  } catch { /* localStorage unavailable or malformed */ }
}

function saveLocalCache(): void {
  try {
    const statesObj: Partial<Record<NudgeId, NudgeTipState>> = {};
    for (const [k, v] of tipStates.entries()) statesObj[k] = v;
    globalThis.localStorage?.setItem(
      STORAGE_KEY,
      JSON.stringify({ enabled: tipsEnabled, states: statesObj }),
    );
  } catch { /* localStorage unavailable */ }
}

function pushPatch(patch: Record<string, string>): void {
  try {
    void pushPrefsFn?.(patch);
  } catch { /* best-effort sync */ }
}

export function setNudgePrefPusher(
  fn: (patch: Record<string, string>) => Promise<void> | void,
): void {
  pushPrefsFn = fn;
}

export function areFeatureTipsEnabled(): boolean {
  loadLocalCacheOnce();
  return tipsEnabled;
}

export function getNudgeState(id: NudgeId): NudgeTipState {
  loadLocalCacheOnce();
  return tipStates.get(id) ?? 'active';
}

export function getActiveNudgeId(): NudgeId | null {
  return activeNudgeId;
}

export function syncTipsPrefControl(): void {
  loadLocalCacheOnce();
  const cb = $<HTMLInputElement>('rs-pref-tips-enabled');
  if (cb) cb.checked = tipsEnabled;
}

/** Applies LWW-synced tip preferences fetched from `/api/fleet/prefs`. */
export function applySyncedNudgePrefs(map: Record<string, string> | null | undefined): void {
  loadLocalCacheOnce();
  if (map) {
    if (map.tips_enabled === 'true' || map.tips_enabled === 'false') {
      tipsEnabled = map.tips_enabled === 'true';
    }
    for (const id of ALL_NUDGE_IDS) {
      const val = map[`tip_${id}`];
      if (isNudgeTipState(val)) tipStates.set(id, val);
    }
    saveLocalCache();
  }
  prefsSynced = true;
  if (syncFallbackTimer !== null) {
    clearTimeout(syncFallbackTimer);
    syncFallbackTimer = null;
  }
  syncTipsPrefControl();
  if (!tipsEnabled || (activeNudgeId && getNudgeState(activeNudgeId) !== 'active')) {
    hideActiveNudge();
  }
  scheduleNudgeEvaluation(INITIAL_SETTLE_MS);
}

/** Silently marks a feature as discovered/used and syncs across hosts/clients. */
export function markNudgeUsed(id: NudgeId): void {
  loadLocalCacheOnce();
  const prev = tipStates.get(id) ?? 'active';
  if (activeNudgeId === id) hideActiveNudge();
  if (prev === 'used') return;
  tipStates.set(id, 'used');
  saveLocalCache();
  pushPatch({ [`tip_${id}`]: 'used' });
}

/** Explicitly dismisses a tip and syncs across hosts/clients. */
export function dismissNudge(id: NudgeId, nowMs: number = Date.now()): void {
  loadLocalCacheOnce();
  lastDismissedAt = nowMs;
  if (activeNudgeId === id) hideActiveNudge();
  tipStates.set(id, 'dismissed');
  saveLocalCache();
  pushPatch({ [`tip_${id}`]: 'dismissed' });
}

/** Enables or disables feature-discovery tips globally (synced across hosts/clients). */
export function setFeatureTipsEnabled(enabled: boolean): void {
  loadLocalCacheOnce();
  tipsEnabled = enabled;
  saveLocalCache();
  syncTipsPrefControl();
  if (!enabled) {
    hideActiveNudge();
  } else {
    lastDismissedAt = 0;
    scheduleNudgeEvaluation(600);
  }
  pushPatch({ tips_enabled: enabled ? 'true' : 'false' });
}

/** Re-enables feature tips and resets all dismissed/used tips across hosts and clients. */
export function resetAllNudges(): void {
  loadLocalCacheOnce();
  tipsEnabled = true;
  lastDismissedAt = 0;
  const patch: Record<string, string> = { tips_enabled: 'true' };
  for (const id of ALL_NUDGE_IDS) {
    tipStates.set(id, 'active');
    patch[`tip_${id}`] = 'active';
  }
  saveLocalCache();
  syncTipsPrefControl();
  hideActiveNudge();
  pushPatch(patch);
  showTransientNotice('Feature tips reset — hints will reappear in context.', 3000);
  scheduleNudgeEvaluation(900);
}

function hasPendingInteractive(): boolean {
  if (appHooks.getActivePendingElicitation()) return true;
  if (
    state.items.some((it) =>
      (it.type === 'permission' || it.type === 'elicitation') && !it.resolved
    )
  ) {
    return true;
  }
  if (state.sessionId) {
    if (state.pendingPermissions.get(state.sessionId)?.some((p) => !p.resolved)) return true;
    if (state.pendingElicitations.get(state.sessionId)?.some((e) => !e.resolved)) return true;
  }
  if (
    document.querySelector('.rs-perm-card:not(.resolved)') ||
    document.querySelector('.rs-elicit-card:not(.resolved)')
  ) {
    return true;
  }
  return false;
}

function isNudgeContextAllowed(): boolean {
  loadLocalCacheOnce();
  if (!tipsEnabled || !prefsSynced) return false;
  if (typeof document === 'undefined' || document.hidden) return false;
  if (state.isGenerating || state.isReplaying) return false;
  if (state.sessionId && state.activeTurns.has(state.sessionId)) return false;
  if (appHooks.isPttActive() || hasPendingInteractive()) return false;
  if (hasBlockingWebOverlay()) return false;
  const input = $<HTMLTextAreaElement>('rs-prompt-input');
  if (
    (input && input.value.trim().length > 0) ||
    state.pendingImages.length > 0 ||
    state.pendingFiles.length > 0
  ) {
    return false;
  }
  return true;
}

/** Returns true iff showing a contextual nudge will not interrupt an active workflow. */
export function canShowNudgeNow(nowMs: number = Date.now()): boolean {
  if (!isNudgeContextAllowed()) return false;
  if (lastDismissedAt > 0 && nowMs - lastDismissedAt < DISMISS_COOLDOWN_MS) return false;
  return true;
}

/** Selects the single highest-priority eligible nudge for the current UI state. */
export function selectNextEligibleNudge(
  nowMs: number = Date.now(),
): { spec: WebNudgeSpec; anchor: HTMLElement } | null {
  if (!canShowNudgeNow(nowMs)) return null;
  const ordered = [...WEB_NUDGES].sort((a, b) => a.priority - b.priority);
  for (const spec of ordered) {
    if (getNudgeState(spec.id) !== 'active') continue;
    if (!spec.isContextualMatch()) continue;
    const anchor = findAnchorElement(spec.anchorSelector);
    if (anchor) return { spec, anchor };
  }
  return null;
}

function clearAnchorHighlight(): void {
  if (activeAnchorEl) {
    activeAnchorEl.classList.remove(ANCHOR_RING_CLASS);
    activeAnchorEl = null;
  }
}

export function hideActiveNudge(): void {
  activeNudgeId = null;
  clearAnchorHighlight();
  const pop = $(POPOVER_ID);
  if (pop && typeof pop.remove === 'function') pop.remove();
}

function showNudgePopover(spec: WebNudgeSpec, anchor: HTMLElement): void {
  hideActiveNudge();
  if (typeof document === 'undefined' || !document.body) return;
  const pop = buildNudgePopoverElement(spec, {
    onDismiss: () => dismissNudge(spec.id),
    onDisable: () => {
      setFeatureTipsEnabled(false);
      showTransientNotice('Feature tips turned off. Re-enable anytime in Preferences.', 3500);
    },
  });
  document.body.appendChild(pop);
  activeNudgeId = spec.id;
  activeAnchorEl = anchor;
  anchor.classList.add(ANCHOR_RING_CLASS);
  positionNudgePopover(pop, anchor);
}

/** Repositions the active nudge or immediately hides it if blocked, detached, or scrolled away. */
export function syncActiveNudge(): void {
  if (!activeNudgeId) return;
  if (
    !isNudgeContextAllowed() ||
    getNudgeState(activeNudgeId) !== 'active' ||
    !isElementVisibleForAnchor(activeAnchorEl)
  ) {
    hideActiveNudge();
    return;
  }
  const pop = $(POPOVER_ID);
  if (pop && activeAnchorEl) positionNudgePopover(pop, activeAnchorEl);
}

/** Evaluates eligibility immediately: hides an active nudge if blocked, or shows the next eligible tip. */
export function evaluateNudgesNow(nowMs: number = Date.now()): NudgeId | null {
  if (activeNudgeId) {
    if (
      !canShowNudgeNow(nowMs) ||
      getNudgeState(activeNudgeId) !== 'active' ||
      !isElementVisibleForAnchor(activeAnchorEl)
    ) {
      hideActiveNudge();
    } else {
      const pop = $(POPOVER_ID);
      if (pop && activeAnchorEl) positionNudgePopover(pop, activeAnchorEl);
      return activeNudgeId;
    }
  }
  const next = selectNextEligibleNudge(nowMs);
  if (!next) return null;
  showNudgePopover(next.spec, next.anchor);
  return next.spec.id;
}

export function scheduleNudgeEvaluation(delayMs = 500): void {
  if (evalTimer !== null) clearTimeout(evalTimer);
  evalTimer = setTimeout(() => {
    evalTimer = null;
    evaluateNudgesNow();
  }, delayMs);
}

function bindOverlayObservers(): void {
  if (disconnectOverlayObservers) return;
  disconnectOverlayObservers = observeWebBlockingOverlays(
    hideActiveNudge,
    () => scheduleNudgeEvaluation(600),
  );
}

export function initNudges(): void {
  loadLocalCacheOnce();
  syncTipsPrefControl();
  if (!prefsSynced && syncFallbackTimer === null) {
    syncFallbackTimer = setTimeout(() => {
      syncFallbackTimer = null;
      if (!prefsSynced) {
        prefsSynced = true;
        evaluateNudgesNow();
      }
    }, SYNC_FALLBACK_MS);
  }
  if (globalListenersBound || typeof document === 'undefined') return;
  globalListenersBound = true;
  document.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key !== 'Escape' || !activeNudgeId) return;
    if (!isNudgeContextAllowed() || !isElementVisibleForAnchor(activeAnchorEl)) {
      hideActiveNudge();
      return;
    }
    dismissNudge(activeNudgeId);
  });
  globalThis.addEventListener?.('resize', syncActiveNudge);
  document.addEventListener('scroll', syncActiveNudge, { capture: true, passive: true });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) hideActiveNudge();
    else scheduleNudgeEvaluation(700);
  });
  bindOverlayObservers();
}

export function resetNudgesForTest(): void {
  if (evalTimer !== null) {
    clearTimeout(evalTimer);
    evalTimer = null;
  }
  if (syncFallbackTimer !== null) {
    clearTimeout(syncFallbackTimer);
    syncFallbackTimer = null;
  }
  disconnectOverlayObservers?.();
  disconnectOverlayObservers = null;
  hideActiveNudge();
  tipsEnabled = true;
  tipStates.clear();
  cacheLoaded = false;
  prefsSynced = false;
  lastDismissedAt = 0;
  globalListenersBound = false;
  pushPrefsFn = null;
}

appHooks.markNudgeUsed = (id: string) => {
  if (isNudgeId(id)) markNudgeUsed(id);
};
appHooks.evaluateNudgesSoon = scheduleNudgeEvaluation;
appHooks.hideActiveNudge = hideActiveNudge;
appHooks.syncActiveNudge = syncActiveNudge;
