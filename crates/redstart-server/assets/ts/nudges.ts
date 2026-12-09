/** Cross-platform contextual feature-discovery nudges & anchored coach marks (Web UI). */
import { $ } from '@rs/dom';
import {
  type ActiveNudgeId,
  ALL_NUDGE_IDS,
  ANCHOR_RING_CLASS,
  buildNudgePopoverElement,
  buildServerUpdatePopoverContent,
  findAnchorElement,
  hasBlockingWebOverlay,
  hasPendingInteractive,
  isElementVisibleForAnchor,
  isNudgeId,
  isNudgeTipState,
  normalizeReleaseVersion,
  type NudgeId,
  type NudgePopoverContent,
  type NudgeTipState,
  observeWebBlockingOverlays,
  POPOVER_ID,
  positionNudgePopover,
  setHasMultipleHosts,
  WEB_NUDGES,
  type WebNudgeSpec,
} from '@rs/nudge_dom';
import { getAvailableServerUpdate } from '@rs/server_update';
import { appHooks, showTransientNotice, state } from '@rs/state';

export { ALL_NUDGE_IDS, WEB_NUDGES };
export type { ActiveNudgeId, NudgeId, NudgeTipState, WebNudgeSpec };

interface StoredNudgeCache {
  enabled: boolean;
  states: Partial<Record<NudgeId, NudgeTipState>>;
  dismissedUpdateVersion?: string;
}

const STORAGE_KEY = 'rs_nudges_v1';
const DISMISS_COOLDOWN_MS = 25_000;
const INITIAL_SETTLE_MS = 1_400;
const SYNC_FALLBACK_MS = 2_600;

let tipsEnabled = true;
const tipStates = new Map<NudgeId, NudgeTipState>();
let dismissedUpdateVersion = '';
let cacheLoaded = false;
let prefsSynced = false;
let activeNudgeId: ActiveNudgeId | null = null;
let activeUpdateVersion = '';
let activeAnchorEl: HTMLElement | null = null;
let lastDismissedAt = 0;
let evalTimer: ReturnType<typeof setTimeout> | null = null;
let syncFallbackTimer: ReturnType<typeof setTimeout> | null = null;
let globalListenersBound = false;
let disconnectOverlayObservers: (() => void) | null = null;
let pushPrefsFn: ((patch: Record<string, string>) => Promise<void> | void) | null = null;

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
    if (typeof parsed.dismissedUpdateVersion === 'string') {
      dismissedUpdateVersion = normalizeReleaseVersion(parsed.dismissedUpdateVersion);
    }
  } catch { /* localStorage unavailable or malformed */ }
}

function saveLocalCache(): void {
  try {
    const statesObj: Partial<Record<NudgeId, NudgeTipState>> = {};
    for (const [k, v] of tipStates.entries()) statesObj[k] = v;
    globalThis.localStorage?.setItem(
      STORAGE_KEY,
      JSON.stringify({ enabled: tipsEnabled, states: statesObj, dismissedUpdateVersion }),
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

export function getActiveNudgeId(): ActiveNudgeId | null {
  return activeNudgeId;
}

export function getDismissedUpdateVersion(): string {
  loadLocalCacheOnce();
  return dismissedUpdateVersion;
}

export function syncTipsPrefControl(): void {
  loadLocalCacheOnce();
  const cb = $<HTMLInputElement>('rs-pref-tips-enabled');
  if (cb) cb.checked = tipsEnabled;
}

/** Applies LWW-synced tip preferences fetched from `/api/fleet/prefs`. */
export function applySyncedNudgePrefs(
  map: Record<string, string> | null | undefined,
  opts?: { hasMultipleHosts?: boolean },
): void {
  loadLocalCacheOnce();
  if (typeof opts?.hasMultipleHosts === 'boolean') {
    setHasMultipleHosts(opts.hasMultipleHosts);
  }
  if (map) {
    if (map.tips_enabled === 'true' || map.tips_enabled === 'false') {
      tipsEnabled = map.tips_enabled === 'true';
    }
    for (const id of ALL_NUDGE_IDS) {
      const val = map[`tip_${id}`];
      if (isNudgeTipState(val)) tipStates.set(id, val);
    }
    if (typeof map.dismissed_update_version === 'string') {
      dismissedUpdateVersion = normalizeReleaseVersion(map.dismissed_update_version);
    }
    saveLocalCache();
  }
  prefsSynced = true;
  if (syncFallbackTimer !== null) {
    clearTimeout(syncFallbackTimer);
    syncFallbackTimer = null;
  }
  syncTipsPrefControl();
  if (!tipsEnabled || !isActiveNudgeStillEligible()) {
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

/** Dismisses the server release update nudge for a specific release tag across hosts/clients. */
export function dismissServerUpdateNudge(version: string, nowMs: number = Date.now()): void {
  loadLocalCacheOnce();
  const norm = normalizeReleaseVersion(version);
  lastDismissedAt = nowMs;
  if (activeNudgeId === 'server_update') hideActiveNudge();
  if (!norm) return;
  dismissedUpdateVersion = norm;
  saveLocalCache();
  pushPatch({ dismissed_update_version: norm });
}

/** Re-enables feature tips and resets all dismissed/used tips across hosts and clients. */
export function resetAllNudges(): void {
  loadLocalCacheOnce();
  tipsEnabled = true;
  dismissedUpdateVersion = '';
  lastDismissedAt = 0;
  const patch: Record<string, string> = { tips_enabled: 'true', dismissed_update_version: '' };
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

function isNudgeContextAllowed(): boolean {
  loadLocalCacheOnce();
  if (!tipsEnabled || !prefsSynced) return false;
  if (typeof document === 'undefined' || document.hidden) return false;
  if (state.isGenerating || state.isReplaying || state.serverUpdateBusy) return false;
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

function getEligibleServerUpdate(): { latestVersion: string; currentVersion: string } | null {
  const avail = getAvailableServerUpdate();
  if (!avail) return null;
  const latest = normalizeReleaseVersion(avail.latestVersion);
  if (!latest || latest === dismissedUpdateVersion) return null;
  return { latestVersion: latest, currentVersion: normalizeReleaseVersion(avail.currentVersion) };
}

function isActiveNudgeStillEligible(): boolean {
  if (!activeNudgeId) return false;
  if (activeNudgeId === 'server_update') {
    const upd = getEligibleServerUpdate();
    return Boolean(upd && upd.latestVersion === activeUpdateVersion);
  }
  return getNudgeState(activeNudgeId) === 'active';
}

/** Selects the single highest-priority eligible nudge for the current UI state. */
export function selectNextEligibleNudge(
  nowMs: number = Date.now(),
): {
  id: ActiveNudgeId;
  content: NudgePopoverContent;
  anchor: HTMLElement;
  updateVersion?: string;
} | null {
  if (!canShowNudgeNow(nowMs)) return null;
  const upd = getEligibleServerUpdate();
  if (upd) {
    const anchor = findAnchorElement('#rs-host-switcher-btn, #rs-menu-btn');
    if (anchor) {
      return {
        id: 'server_update',
        content: buildServerUpdatePopoverContent(upd.latestVersion, upd.currentVersion),
        anchor,
        updateVersion: upd.latestVersion,
      };
    }
  }
  const ordered = [...WEB_NUDGES].sort((a, b) => a.priority - b.priority);
  for (const spec of ordered) {
    if (getNudgeState(spec.id) !== 'active') continue;
    if (!spec.isContextualMatch()) continue;
    const anchor = findAnchorElement(spec.anchorSelector);
    if (anchor) return { id: spec.id, content: spec, anchor };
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
  activeUpdateVersion = '';
  clearAnchorHighlight();
  const pop = $(POPOVER_ID);
  if (pop && typeof pop.remove === 'function') pop.remove();
}

function showNudgePopover(
  id: ActiveNudgeId,
  content: NudgePopoverContent,
  anchor: HTMLElement,
  updateVersion = '',
): void {
  hideActiveNudge();
  if (typeof document === 'undefined' || !document.body) return;
  const pop = buildNudgePopoverElement(
    content,
    id === 'server_update'
      ? {
        onDismiss: () => dismissServerUpdateNudge(updateVersion),
        onSecondary: () => dismissServerUpdateNudge(updateVersion),
        onPrimary: () => {
          hideActiveNudge();
          showTransientNotice(`Updating server to v${updateVersion}…`, 5000);
          void appHooks.triggerServerSelfUpdate();
        },
        onDisable: () => dismissServerUpdateNudge(updateVersion),
      }
      : {
        onDismiss: () => dismissNudge(id),
        onDisable: () => {
          setFeatureTipsEnabled(false);
          showTransientNotice('Feature tips turned off. Re-enable anytime in Preferences.', 3500);
        },
      },
  );
  document.body.appendChild(pop);
  activeNudgeId = id;
  activeUpdateVersion = updateVersion;
  activeAnchorEl = anchor;
  anchor.classList.add(ANCHOR_RING_CLASS);
  positionNudgePopover(pop, anchor);
}

/** Repositions the active nudge or immediately hides it if blocked, detached, or scrolled away. */
export function syncActiveNudge(): void {
  if (!activeNudgeId) return;
  if (
    !isNudgeContextAllowed() ||
    !isActiveNudgeStillEligible() ||
    !isElementVisibleForAnchor(activeAnchorEl)
  ) {
    hideActiveNudge();
    return;
  }
  const pop = $(POPOVER_ID);
  if (pop && activeAnchorEl) positionNudgePopover(pop, activeAnchorEl);
}

/** Evaluates eligibility immediately: hides an active nudge if blocked, or shows the next eligible tip. */
export function evaluateNudgesNow(nowMs: number = Date.now()): ActiveNudgeId | null {
  if (activeNudgeId) {
    if (
      !canShowNudgeNow(nowMs) ||
      !isActiveNudgeStillEligible() ||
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
  showNudgePopover(next.id, next.content, next.anchor, next.updateVersion ?? '');
  return next.id;
}

export function scheduleNudgeEvaluation(delayMs = 500): void {
  if (!prefsSynced) return;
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
    if (activeNudgeId === 'server_update') dismissServerUpdateNudge(activeUpdateVersion);
    else dismissNudge(activeNudgeId);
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
  dismissedUpdateVersion = '';
  setHasMultipleHosts(false);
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
