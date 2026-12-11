/** Unified tabless Hosts dialog, Wake-on-LAN & update polling, and synced prefs. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml } from '@rs/dom';
import { initMultiHostScopes, isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import {
  applySyncedNudgePrefs,
  hideActiveNudge,
  markNudgeUsed,
  setNudgePrefPusher,
} from '@rs/nudges';
import { stopPeerUpdatePoll, triggerFleetHostUpdate } from '@rs/fleet_update';
import { appHooks } from '@rs/state';
import { normalizeAutoArchiveDays, prefs, writePref } from '@rs/tts';

export { isSafeHostJumpUrl as isSafeFleetJumpUrl };

interface FleetHealthHostJson {
  host_id: string;
  host_name: string;
  web_url: string;
  online: boolean;
}

interface FleetHealthJson {
  hosts?: FleetHealthHostJson[];
}

interface FleetPrefsJson {
  prefs?: Record<string, string>;
  has_multiple_hosts?: boolean;
}

const WOL_POLL_INTERVAL_MS = 3000;
const WOL_MAX_WAIT_MS = 60_000;

let wakePollTimer: ReturnType<typeof setTimeout> | null = null;
let wakePollGen = 0;
let busySendModeSyncedFromFleet = false;
let fleetThemeApplicator: ((theme: string) => void) | undefined;
let prefsSyncGen = 0;

export function hasSyncedBusySendModeFromFleet(): boolean {
  return busySendModeSyncedFromFleet;
}

export function markBusySendModeSyncedFromFleet(): void {
  busySendModeSyncedFromFleet = true;
}

export function resetFleetForTest(): void {
  stopWakePoll();
  stopPeerUpdatePoll();
  busySendModeSyncedFromFleet = false;
  fleetThemeApplicator = undefined;
  prefsSyncGen += 1;
}

function stopWakePoll(): void {
  wakePollGen += 1;
  if (wakePollTimer !== null) {
    clearTimeout(wakePollTimer);
    wakePollTimer = null;
  }
}

function setFeedbackHtml(html: string): void {
  const box = $('rs-hosts-feedback');
  if (box) box.innerHTML = html;
}

function setFeedbackText(msg: string): void {
  setFeedbackHtml(`<div class="rs-fleet-notice" role="status">${escapeHtml(msg)}</div>`);
}

interface HtmxLike {
  ajax: (
    method: string,
    url: string,
    opts: { source?: Element; target: string; swap: string },
  ) => void;
}

export interface FleetHtmxXhr {
  abort?: () => void;
}

export interface FleetHtmxEventDetail {
  target?: { id?: string } | null;
  elt?: { id?: string } | null;
  xhr?: FleetHtmxXhr | null;
  shouldSwap?: boolean;
  successful?: boolean;
}

/**
 * Tracks in-flight HTMX requests targeting a container (default `#rs-hosts-list`) so rapid tab
 * switches or dialog closes abort superseded XHRs and discard any late swaps.
 */
export function createFleetBodyRequestGuard(targetId = 'rs-hosts-list'): {
  onBeforeRequest: (detail: FleetHtmxEventDetail) => void;
  onBeforeSwap: (detail: FleetHtmxEventDetail, dialogOpen: boolean) => void;
  onAfterRequest: (detail: FleetHtmxEventDetail) => void;
  cancelAll: () => void;
} {
  let gen = 0;
  let activeXhr: FleetHtmxXhr | null = null;
  const xhrGen = new WeakMap<FleetHtmxXhr, number>();

  const cancelAll = (): void => {
    gen += 1;
    const prev = activeXhr;
    activeXhr = null;
    try {
      prev?.abort?.();
    } catch {
      // Ignore abort errors from already-settled XHRs.
    }
  };

  return {
    onBeforeRequest(detail: FleetHtmxEventDetail): void {
      if (detail.target?.id !== targetId) return;
      const xhr = detail.xhr ?? null;
      if (activeXhr && activeXhr !== xhr) {
        try {
          activeXhr.abort?.();
        } catch {
          // Ignore abort errors from already-settled XHRs.
        }
      }
      gen += 1;
      activeXhr = xhr;
      if (xhr) xhrGen.set(xhr, gen);
    },
    onBeforeSwap(detail: FleetHtmxEventDetail, dialogOpen: boolean): void {
      if (detail.target?.id !== targetId) return;
      const tagged = detail.xhr ? xhrGen.get(detail.xhr) : undefined;
      if (!dialogOpen || (tagged !== undefined && tagged !== gen)) {
        detail.shouldSwap = false;
      }
    },
    onAfterRequest(detail: FleetHtmxEventDetail): void {
      if (detail.xhr && detail.xhr === activeXhr) {
        activeXhr = null;
      }
    },
    cancelAll,
  };
}

function getHtmx(): HtmxLike | null {
  const candidate = (globalThis as { htmx?: unknown }).htmx;
  if (
    candidate &&
    typeof candidate === 'object' &&
    'ajax' in candidate &&
    typeof (candidate as { ajax?: unknown }).ajax === 'function'
  ) {
    return candidate as HtmxLike;
  }
  return null;
}

function loadHostsView(checkUpdates = false): void {
  const body = $('rs-hosts-list');
  const htmx = getHtmx();
  const baseUrl = body?.dataset.hostsUrl || '';
  if (!baseUrl || !body || !htmx) return;
  const url = checkUpdates && !baseUrl.includes('check_updates=')
    ? `${baseUrl}${baseUrl.includes('?') ? '&' : '?'}check_updates=1`
    : baseUrl;
  htmx.ajax('GET', url, {
    source: $('rs-hosts-refresh-btn') ?? body,
    target: '#rs-hosts-list',
    swap: 'innerHTML',
  });
}

async function handleWakeClick(btn: HTMLButtonElement): Promise<void> {
  const wakePath = btn.dataset.fleetWakeUrl || '';
  const targetWeb = btn.dataset.fleetTargetWeb || '';
  const targetName = btn.dataset.fleetTargetName || 'host';
  if (!wakePath) return;

  btn.disabled = true;
  setFeedbackText(`Sending Wake-on-LAN magic packet to ${targetName}…`);
  try {
    const res = await apiPost<{ ok?: boolean; relayed_via?: string }>(wakePath, {});
    const via = res?.relayed_via ? ` via ${res.relayed_via}` : '';
    setFeedbackText(
      `Wake-on-LAN sent to ${targetName}${via} — waiting for /healthz to come online…`,
    );
    pollForAwakeHost(targetName, targetWeb);
  } catch (err) {
    btn.disabled = false;
    setFeedbackText(
      `Wake-on-LAN failed for ${targetName}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

function pollForAwakeHost(targetName: string, targetWeb: string): void {
  stopWakePoll();
  const myGen = wakePollGen;
  const deadline = Date.now() + WOL_MAX_WAIT_MS;

  const tick = async (): Promise<void> => {
    if (myGen !== wakePollGen) return;
    if (Date.now() > deadline) {
      setFeedbackText(`${targetName} did not respond within 60s. Retry when on the same LAN.`);
      return;
    }
    try {
      const health = await apiGet<FleetHealthJson>('/api/fleet/health');
      if (myGen !== wakePollGen) return;
      const match = (health?.hosts || []).find(
        (h) => h.online && (h.web_url === targetWeb || h.host_name === targetName),
      );
      if (match) {
        stopWakePoll();
        loadHostsView(false);
        const safeHref = isSafeHostJumpUrl(match.web_url) ? match.web_url : '';
        const openLink = safeHref
          ? ` <a href="${escapeHtml(safeHref)}" class="rs-mini-btn">Connect now</a>`
          : '';
        setFeedbackHtml(
          `<div class="rs-fleet-notice" role="status">${
            escapeHtml(targetName)
          } is online!${openLink}</div>`,
        );
        return;
      }
    } catch {
      // Keep polling until deadline.
    }
    if (myGen === wakePollGen) {
      wakePollTimer = setTimeout(() => void tick(), WOL_POLL_INTERVAL_MS);
    }
  };
  wakePollTimer = setTimeout(() => void tick(), WOL_POLL_INTERVAL_MS);
}

/** Pulls LWW-synced UI & voice preferences from the host and applies any updates locally. */
export async function syncFleetPrefsFromHost(
  applyTheme?: (theme: string) => void,
): Promise<void> {
  if (applyTheme) fleetThemeApplicator = applyTheme;
  const themeFn = applyTheme ?? fleetThemeApplicator;
  const myGen = ++prefsSyncGen;
  try {
    const res = await apiGet<FleetPrefsJson>('/api/fleet/prefs');
    if (myGen !== prefsSyncGen) return;
    const map = res?.prefs;
    const hasMultipleHosts = Boolean(res?.has_multiple_hosts);
    if (!map) {
      applySyncedNudgePrefs(null, { hasMultipleHosts });
      return;
    }
    if (
      (map.theme === 'system' || map.theme === 'light' || map.theme === 'dark') &&
      themeFn
    ) {
      try {
        localStorage.setItem('rs_theme_pref', map.theme);
      } catch { /* ignore */ }
      themeFn(map.theme);
    }
    if (map.busy_send_mode === 'queue' || map.busy_send_mode === 'interrupt') {
      busySendModeSyncedFromFleet = true;
      prefs.busySendMode = map.busy_send_mode;
      writePref('rs_pref_busy_send_mode', prefs.busySendMode);
    }
    if (
      map.auto_archive_days === '0' || map.auto_archive_days === '7' ||
      map.auto_archive_days === '14' || map.auto_archive_days === '30'
    ) {
      prefs.autoArchiveDays = normalizeAutoArchiveDays(map.auto_archive_days);
      writePref('rs_pref_auto_archive_days', prefs.autoArchiveDays);
    }
    if (map.enter_to_send === 'true' || map.enter_to_send === 'false') {
      prefs.enterToSend = map.enter_to_send === 'true';
      writePref('rs_pref_enter_to_send', prefs.enterToSend ? '1' : '0');
    }
    if (map.browser_notifications === 'true' || map.browser_notifications === 'false') {
      prefs.browserNotifications = map.browser_notifications === 'true';
      writePref('rs_pref_browser_notifications', prefs.browserNotifications ? '1' : '0');
    }
    if (map.voice_replies === 'true' || map.voice_replies === 'false') {
      prefs.voiceReplies = map.voice_replies === 'true';
      writePref('rs_pref_voice_replies', prefs.voiceReplies ? '1' : '0');
    }
    if (map.concise_mode === 'true' || map.concise_mode === 'false') {
      prefs.conciseMode = map.concise_mode === 'true';
      writePref('rs_pref_concise_mode', prefs.conciseMode ? '1' : '0');
    }
    if (map.ptt_auto_send === 'true' || map.ptt_auto_send === 'false') {
      prefs.pttAutoSend = map.ptt_auto_send === 'true';
      writePref('rs_pref_ptt_auto_send', prefs.pttAutoSend ? '1' : '0');
    }
    if (map.ptt_raw_audio === 'true' || map.ptt_raw_audio === 'false') {
      prefs.pttRawAudio = map.ptt_raw_audio === 'true';
      writePref('rs_pref_ptt_raw_audio', prefs.pttRawAudio ? '1' : '0');
    }
    if (typeof map.tts_voice === 'string') {
      prefs.ttsVoice = map.tts_voice;
      writePref('rs_pref_tts_voice', map.tts_voice);
    }
    if (map.tts_rate) {
      const rate = Number(map.tts_rate);
      if (Number.isFinite(rate) && rate >= 0.5 && rate <= 2.0) {
        prefs.ttsRate = rate;
        writePref('rs_pref_tts_rate', String(rate));
      }
    }
    appHooks.applyPrefsUI();
    applySyncedNudgePrefs(map, { hasMultipleHosts });
  } catch {
    if (myGen !== prefsSyncGen) return;
    applySyncedNudgePrefs(null);
    // Ignore when connected to an older server without /api/fleet/prefs.
  }
}

/** Pushes an allowlisted UI/voice preference patch to the host for peer-to-peer LWW sync. */
export async function pushFleetPrefs(patch: Record<string, string>): Promise<void> {
  try {
    await apiPost('/api/fleet/prefs', { prefs: patch });
  } catch {
    // Best-effort sync; local storage already updated.
  }
}

let hostAuthSeq = 0;

const AUTH_KIND_LABELS: Record<string, string> = {
  session_cookie: 'Signed in via browser session cookie',
  bearer_token: 'Authenticated via bearer token',
  query_token: 'Authenticated via query token',
  no_auth_configured: 'Open loopback access (no token configured)',
};

/** Refreshes the Preferences -> Auth host identity summary from `/api/host/manifest`. */
export async function refreshHostAuthStatus(): Promise<void> {
  const statusEl = $('rs-pref-host-auth-status');
  const metaEl = $('rs-pref-host-auth-meta');
  if (!statusEl) return;
  const seq = ++hostAuthSeq;
  try {
    const data = await apiGet<{
      tailscale_auth_mode?: string;
      tailscale_auth_active?: boolean;
      role?: string;
      tailscale_tags?: string[];
      caller?: { auth_kind?: string; login?: string; node_name?: string };
    }>('/api/host/manifest');
    if (seq !== hostAuthSeq) return;
    const kind = data?.caller?.auth_kind || 'unknown';
    const who = data?.caller?.login || data?.caller?.node_name || '';
    statusEl.textContent = kind === 'tailscale_owner'
      ? `Signed in via Tailscale${who ? ` (${who})` : ''}`
      : kind === 'tailscale_peer'
      ? `Tailscale Mesh Peer${who ? ` (${who})` : ''}`
      : (AUTH_KIND_LABELS[kind] ?? 'Authentication status unavailable');
    if (metaEl) {
      const parts = [
        `Mode: ${data.tailscale_auth_mode || 'auto'}`,
        data.tailscale_auth_active ? 'Tailscale active' : 'Tailscale inactive',
        ...(data.role ? [`Role: ${data.role}`] : []),
        ...(data.tailscale_tags?.length ? [`Tags: ${data.tailscale_tags.join(', ')}`] : []),
      ];
      metaEl.textContent = parts.join(' · ');
      metaEl.hidden = false;
    }
  } catch {
    if (seq !== hostAuthSeq) return;
    statusEl.textContent = 'Unable to load host authentication status.';
    if (metaEl) metaEl.hidden = true;
  }
}

/** Reads an optional `?session=<id>` deep-link parameter from the current page URL. */
export function readDeepLinkSessionId(search: string = globalThis.location?.search || ''): string {
  try {
    const params = new URLSearchParams(search);
    return (params.get('session') || '').trim();
  } catch {
    return '';
  }
}

/** Reads an optional `?agent=<id>` deep-link parameter from the current page URL. */
export function readDeepLinkAgentId(search: string = globalThis.location?.search || ''): string {
  try {
    const params = new URLSearchParams(search);
    return (params.get('agent') || '').trim();
  } catch {
    return '';
  }
}

/** Wires up unified tabless Hosts dialog, WoL/update polling, scope toggles, cross-host search & jumps. */
export function initFleetCommandCenter(applyTheme?: (theme: string) => void): void {
  if (applyTheme) fleetThemeApplicator = applyTheme;
  setNudgePrefPusher(pushFleetPrefs);
  initMultiHostScopes();

  const dlg = $<HTMLDialogElement>('rs-hosts-dialog');
  if (!dlg) return;

  const bodyGuard = createFleetBodyRequestGuard('rs-hosts-list');

  document.body?.addEventListener('rs:hosts-open', () => {
    hideActiveNudge();
    markNudgeUsed('host_switcher');
    setFeedbackHtml('');
    loadHostsView(false);
  });
  $('rs-hosts-close')?.addEventListener('click', () => {
    stopWakePoll();
    stopPeerUpdatePoll();
    bodyGuard.cancelAll();
  });
  dlg.addEventListener('close', () => {
    stopWakePoll();
    stopPeerUpdatePoll();
    bodyGuard.cancelAll();
  });
  dlg.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onBeforeRequest(detail);
  });
  dlg.addEventListener('htmx:beforeSwap', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onBeforeSwap(detail, dlg.open);
  });
  const handledSyncEvents = new WeakSet<Event>();
  const onSyncAfterRequest = (ev: Event): void => {
    if (handledSyncEvents.has(ev)) return;
    handledSyncEvents.add(ev);
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail?.successful) void syncFleetPrefsFromHost(fleetThemeApplicator);
  };
  $('rs-hosts-sync-btn')?.addEventListener('htmx:afterRequest', onSyncAfterRequest);
  dlg.addEventListener('htmx:afterRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onAfterRequest(detail);
    const srcEl = ev.target instanceof Element ? ev.target : null;
    if (srcEl?.id === 'rs-hosts-sync-btn') onSyncAfterRequest(ev);
  });

  $('rs-hosts-refresh-btn')?.addEventListener('click', () => loadHostsView(false));

  dlg.addEventListener('click', (ev: MouseEvent) => {
    const target = ev.target instanceof Element ? ev.target : null;
    const wakeBtn = target?.closest<HTMLButtonElement>('[data-fleet-wake="1"]');
    if (wakeBtn) {
      ev.preventDefault();
      void handleWakeClick(wakeBtn);
      return;
    }
    const updateBtn = target?.closest<HTMLButtonElement>('[data-fleet-update="1"]');
    if (updateBtn) {
      ev.preventDefault();
      updateBtn.disabled = true;
      const peerVersions: Record<string, { fromVersion: string; targetVersion: string }> = {};
      dlg.querySelectorAll<HTMLButtonElement>('[data-fleet-update="1"][data-host-id]').forEach(
        (b) => {
          const id = (b.dataset.hostId || '').trim();
          if (id) {
            peerVersions[id] = {
              fromVersion: (b.dataset.fromVersion || '').trim(),
              targetVersion: (b.dataset.targetVersion || '').trim(),
            };
          }
        },
      );
      void triggerFleetHostUpdate({
        hostId: (updateBtn.dataset.hostId || '').trim(),
        hostName: (updateBtn.dataset.hostName || '').trim(),
        isSelfSingle: updateBtn.dataset.isSelf === '1',
        includeSelf: updateBtn.dataset.isSelf === '1' || updateBtn.dataset.includeSelf === '1',
        fromVersion: (updateBtn.dataset.fromVersion || '').trim(),
        targetVersion: (updateBtn.dataset.targetVersion || '').trim(),
        peerVersions,
        onStatus: setFeedbackText,
        onRefreshHosts: (checkUpdates = false) => loadHostsView(checkUpdates),
        onSettled: () => {
          updateBtn.disabled = false;
        },
      }).catch(() => {
        updateBtn.disabled = false;
      });
    }
  });
}
