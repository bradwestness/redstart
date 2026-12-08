/** Multi-Host Fleet Command Center modal, Wake-on-LAN auto-connect polling, and synced prefs. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import { prefs, writePref } from '@rs/tts';

export type FleetTab = 'inbox' | 'health' | 'schedules' | 'search';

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
}

const WOL_POLL_INTERVAL_MS = 3000;
const WOL_MAX_WAIT_MS = 60_000;

let activeTab: FleetTab = 'inbox';
let wakePollTimer: ReturnType<typeof setTimeout> | null = null;
let wakePollGen = 0;

function stopWakePoll(): void {
  wakePollGen += 1;
  if (wakePollTimer !== null) {
    clearTimeout(wakePollTimer);
    wakePollTimer = null;
  }
}

/** Validates that a peer redirect URL uses HTTPS or loopback HTTP only. */
export function isSafeFleetJumpUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (!trimmed) return false;
  try {
    const u = new URL(trimmed);
    if (u.protocol === 'https:') return true;
    if (u.protocol === 'http:') {
      const host = u.hostname.toLowerCase();
      return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]';
    }
    return false;
  } catch {
    return false;
  }
}

function setFeedbackHtml(html: string): void {
  const box = $('rs-fleet-feedback');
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
  xhr?: FleetHtmxXhr | null;
  shouldSwap?: boolean;
}

/**
 * Tracks in-flight HTMX requests targeting `#rs-fleet-body` so rapid tab switches,
 * searches, or dialog closes abort superseded XHRs and discard any late swaps.
 */
export function createFleetBodyRequestGuard(): {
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
      if (detail.target?.id !== 'rs-fleet-body') return;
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
      if (detail.target?.id !== 'rs-fleet-body') return;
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

function loadActiveTab(tab: FleetTab): void {
  activeTab = tab;
  const dlg = $<HTMLDialogElement>('rs-fleet-dialog');
  if (!dlg) return;
  dlg.querySelectorAll<HTMLButtonElement>('.rs-fleet-tab').forEach((btn) => {
    const isActive = btn.dataset.fleetTab === tab;
    btn.classList.toggle('active', isActive);
    btn.setAttribute('aria-selected', isActive ? 'true' : 'false');
  });
  const btn = dlg.querySelector<HTMLButtonElement>(`.rs-fleet-tab[data-fleet-tab="${tab}"]`);
  const url = btn?.getAttribute('hx-get');
  const body = $('rs-fleet-body');
  const htmx = getHtmx();
  if (url && body && htmx) {
    htmx.ajax('GET', url, {
      source: btn ?? undefined,
      target: '#rs-fleet-body',
      swap: 'innerHTML',
    });
  }
}

export function openFleetDialog(tab: FleetTab = 'inbox'): void {
  const dlg = $<HTMLDialogElement>('rs-fleet-dialog');
  if (!dlg) return;
  setFeedbackHtml('');
  if (!dlg.open) dlg.showModal();
  loadActiveTab(tab);
}

async function handleWakeClick(btn: HTMLButtonElement): Promise<void> {
  const wakePath = btn.dataset.fleetWakeUrl || '';
  const targetWeb = btn.dataset.fleetTargetWeb || '';
  const targetName = btn.dataset.fleetTargetName || 'host';
  if (!wakePath) return;

  btn.disabled = true;
  setFeedbackText(`Sending Wake-on-LAN magic packet to ${targetName}…`);
  try {
    const res = await apiPost<{ ok?: boolean; relayed_via?: string; detail?: string }>(
      wakePath,
      {},
    );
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
        if (activeTab === 'health') loadActiveTab('health');
        const safeHref = isSafeFleetJumpUrl(match.web_url) ? match.web_url : '';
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
  try {
    const res = await apiGet<FleetPrefsJson>('/api/fleet/prefs');
    const map = res?.prefs;
    if (!map) return;
    if (map.theme && applyTheme) {
      try {
        localStorage.setItem('rs_theme_pref', map.theme);
      } catch { /* ignore */ }
      applyTheme(map.theme);
    }
    if (map.enter_to_send === 'true' || map.enter_to_send === 'false') {
      prefs.enterToSend = map.enter_to_send === 'true';
      writePref('rs_enter_to_send', prefs.enterToSend ? '1' : '0');
    }
    if (map.voice_replies === 'true' || map.voice_replies === 'false') {
      prefs.voiceReplies = map.voice_replies === 'true';
      writePref('rs_voice_replies', prefs.voiceReplies ? '1' : '0');
    }
    if (map.concise_mode === 'true' || map.concise_mode === 'false') {
      prefs.conciseMode = map.concise_mode === 'true';
      writePref('rs_concise_mode', prefs.conciseMode ? '1' : '0');
    }
    if (map.ptt_auto_send === 'true' || map.ptt_auto_send === 'false') {
      prefs.pttAutoSend = map.ptt_auto_send === 'true';
      writePref('rs_ptt_auto_send', prefs.pttAutoSend ? '1' : '0');
    }
    if (map.tts_voice) {
      prefs.ttsVoice = map.tts_voice;
      writePref('rs_tts_voice', map.tts_voice);
    }
    if (map.tts_rate) {
      const rate = Number(map.tts_rate);
      if (Number.isFinite(rate) && rate >= 0.5 && rate <= 2.0) {
        prefs.ttsRate = rate;
        writePref('rs_tts_rate', String(rate));
      }
    }
  } catch {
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

/** Reads an optional `?session=<id>` deep-link parameter from the current page URL. */
export function readDeepLinkSessionId(search: string = globalThis.location?.search || ''): string {
  try {
    const params = new URLSearchParams(search);
    return (params.get('session') || '').trim();
  } catch {
    return '';
  }
}

/** Wires up the Fleet Command Center modal, tabs, jump-and-switch, and Wake-on-LAN buttons. */
export function initFleetCommandCenter(): void {
  const dlg = $<HTMLDialogElement>('rs-fleet-dialog');
  if (!dlg) return;

  const bodyGuard = createFleetBodyRequestGuard();

  $('rs-fleet-btn')?.addEventListener('click', () => openFleetDialog('inbox'));
  $('rs-fleet-close')?.addEventListener('click', () => {
    stopWakePoll();
    bodyGuard.cancelAll();
    dlg.close();
  });
  dlg.addEventListener('close', () => {
    stopWakePoll();
    bodyGuard.cancelAll();
  });
  dlg.addEventListener('click', (ev: MouseEvent) => {
    if (ev.target === dlg) dlg.close();
  });
  dlg.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onBeforeRequest(detail);
  });
  dlg.addEventListener('htmx:beforeSwap', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onBeforeSwap(detail, dlg.open);
  });
  dlg.addEventListener('htmx:afterRequest', (ev: Event) => {
    const detail = (ev as CustomEvent<FleetHtmxEventDetail>).detail;
    if (detail) bodyGuard.onAfterRequest(detail);
  });

  $('rs-fleet-refresh-btn')?.addEventListener('click', () => loadActiveTab(activeTab));

  dlg.querySelectorAll<HTMLButtonElement>('.rs-fleet-tab').forEach((btn) => {
    btn.addEventListener('click', () => {
      const tab = (btn.dataset.fleetTab || 'inbox') as FleetTab;
      activeTab = tab;
      dlg.querySelectorAll<HTMLButtonElement>('.rs-fleet-tab').forEach((b) => {
        const isActive = b === btn;
        b.classList.toggle('active', isActive);
        b.setAttribute('aria-selected', isActive ? 'true' : 'false');
      });
    });
  });

  dlg.addEventListener('click', (ev: MouseEvent) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;

    const wakeBtn = target.closest<HTMLButtonElement>('[data-fleet-wake="1"]');
    if (wakeBtn) {
      ev.preventDefault();
      void handleWakeClick(wakeBtn);
      return;
    }

    const jumpBtn = target.closest<HTMLButtonElement>('[data-fleet-jump="1"]');
    if (jumpBtn) {
      ev.preventDefault();
      const isSelf = jumpBtn.dataset.fleetIsSelf === '1';
      const sid = (jumpBtn.dataset.fleetSession || '').trim();
      const agentId = (jumpBtn.dataset.fleetAgent || '').trim();
      const url = (jumpBtn.dataset.fleetUrl || '').trim();
      dlg.close();
      if (isSelf && sid) {
        const existing = state.sessions.find((s) => s.sessionId === sid) ?? { sessionId: sid };
        if (agentId) void appHooks.jumpToAgentSession(agentId, existing);
        else void appHooks.selectSession(existing);
      } else if (isSafeFleetJumpUrl(url)) {
        if (ev.metaKey || ev.ctrlKey) {
          globalThis.open(url, '_blank', 'noopener');
        } else {
          globalThis.location.assign(url);
        }
      }
    }
  });
}
