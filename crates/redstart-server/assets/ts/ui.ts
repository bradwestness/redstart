/** Web UI entry point: shell controls, dialogs, theme, resizer, phone bridge, and subsystem boot. */
import * as api from '@rs/api';
import { bindAttachmentEvents } from '@rs/attachments';
import {
  bindAttentionEvents,
  markSessionReadAndRefresh,
  refreshAttentionInbox,
} from '@rs/attention';
import { initChangesPill } from '@rs/changes_pill';
import { bindComposerEvents } from '@rs/composer';
import * as cfgPop from '@rs/config_popover';
import { $, escapeHtml, getBasePrefix, getShellEl, isRecord, lucideSvg } from '@rs/dom';
import { initFleetCommandCenter, pushFleetPrefs, syncFleetPrefsFromHost } from '@rs/fleet';
import { handleFleetOpPhoneAction, syncPendingFleetOps } from '@rs/fleet_ops';
import { handleMcpHubPhoneAction, initMcpHub } from '@rs/mcp_hub';
import { startNewSession } from '@rs/history';
import * as hostStats from '@rs/host_stats';
import * as inspector from '@rs/inspector';
import * as plan from '@rs/plan';
import { applyPrefsUI, bindPrefsEvents } from '@rs/prefs';
import { bindScheduleEvents } from '@rs/schedules';
import { syncServerSelfUpdateUi } from '@rs/server_update';
import { renderSessions, setSessionFilter } from '@rs/sessions';
import { appHooks, showTransientNotice, state } from '@rs/state';
import { refreshAllSvgCardsForTheme } from '@rs/svg_cards';
import { bindTabStatusEvents } from '@rs/tab_status';
import { bindTtsVoiceList, ttsSpeakChunk, ttsStop } from '@rs/tts';
import { bindUsagePopoverControls } from '@rs/usage';
import { bindViewerEvents } from '@rs/viewer';
import { bindVoicePagehide } from '@rs/voice';
import { boot } from '@rs/ws';
import { handleNewSessionFormSubmit, initWorktreesUi, isWorktreeCreateBusy } from '@rs/worktrees';
import { isHardIncompatibleServer } from '@rs/ws_handshake';

export type ThemePref = 'system' | 'light' | 'dark';
export interface PhoneBridgeToastOptions {
  icon: string;
  title: string;
  preview?: string;
  actionLabel: string;
  onAction: () => void | Promise<void>;
}

let webUiInitialized = false;
const onClick = (id: string, fn: () => void): void => {
  const el = $(id);
  if (el) el.onclick = fn;
};
const onClicks = (ids: readonly string[], fn: () => void): void =>
  ids.forEach((i) => onClick(i, fn));
const storage = (key: string, val?: string): string | null => {
  try {
    if (val === undefined) return localStorage.getItem(key);
    localStorage.setItem(key, val);
  } catch { /* unavailable */ }
  return null;
};
const themeMq = (): MediaQueryList | null =>
  globalThis.matchMedia?.('(prefers-color-scheme: light)') ?? null;

function triggerDownload(href: string, filename: string, revokeAfterMs?: number): void {
  const a = Object.assign(document.createElement('a'), { href, download: filename });
  document.body?.appendChild(a);
  a.click();
  a.remove();
  if (revokeAfterMs !== undefined) setTimeout(() => URL.revokeObjectURL(href), revokeAfterMs);
}

export function syncWorkspaceToggleIcon(): void {
  const btn = $('rs-ws-toggle-btn');
  const shell = getShellEl();
  if (!btn || !shell) return;
  const open = globalThis.innerWidth <= 1024
    ? shell.classList.contains('show-mobile-inspector')
    : !shell.classList.contains('hide-inspector');
  btn.innerHTML = lucideSvg(open ? 'panelRightClose' : 'panelRightOpen', 18);
  btn.title = open ? 'Hide workspace panel' : 'Show workspace panel';
  btn.setAttribute('aria-label', btn.title);
  hostStats.syncHostLivePolling();
}

export function getStoredThemePref(): ThemePref {
  const v = storage('rs_theme_pref');
  return v === 'light' || v === 'dark' ? v : 'system';
}

export function applyThemePref(pref: string): void {
  const mode: ThemePref = pref === 'light' || pref === 'dark' ? pref : 'system';
  const eff = mode === 'system' ? (themeMq()?.matches ? 'light' : 'dark') : mode;
  if (typeof document !== 'undefined') document.documentElement.setAttribute('data-theme', eff);
  $('rs-theme-chips')?.querySelectorAll<HTMLButtonElement>('button[data-theme-pref]').forEach(
    (b) => b.classList.toggle('active', b.dataset.themePref === mode),
  );
  refreshAllSvgCardsForTheme();
  hostStats.refreshHostPanelForTheme();
}

export function exportCurrentTranscript(): void {
  const lines = [`# ${$('rs-session-title')?.textContent ?? 'Redstart'}\n`];
  for (const i of state.items) {
    if (i.type === 'user') lines.push(`## You\n\n${i.body}\n`);
    else if (i.type === 'agent' && i.body) lines.push(`## Agent\n\n${i.body}\n`);
  }
  const url = URL.createObjectURL(new Blob([lines.join('\n')], { type: 'text/markdown' }));
  triggerDownload(url, 'redstart-transcript.md', 1000);
}

export function formatBridgeBytes(n: number): string {
  if (!Number.isFinite(n) || n < 1024) return `${Math.max(0, Math.round(n || 0))} B`;
  return n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

export function showPhoneBridgeToast(opts: PhoneBridgeToastOptions): void {
  const { icon, title, preview, actionLabel, onAction } = opts;
  if (typeof document === 'undefined' || !document.body) return;
  document.getElementById('rs-phone-bridge-toast')?.remove();
  const card = Object.assign(document.createElement('div'), { id: 'rs-phone-bridge-toast' });
  card.setAttribute('role', 'status');
  card.style.cssText =
    'position:fixed;right:1rem;bottom:5.25rem;z-index:950;max-width:min(24rem,calc(100vw - 2rem));background:var(--rs-surface,#181c24);border:1px solid var(--rs-border,#2d3340);border-radius:0.75rem;padding:0.7rem 0.85rem;box-shadow:0 12px 32px rgba(0,0,0,0.45);display:flex;flex-direction:column;gap:0.45rem;font-size:0.84rem;';
  const prevHtml = preview
    ? `<div class="rs-mono rs-muted" style="font-size:0.76rem;max-height:4.2rem;overflow:hidden;word-break:break-all;white-space:pre-wrap;">${
      escapeHtml(preview)
    }</div>`
    : '';
  const [ic, closeIc, runIc] = [lucideSvg(icon, 16), lucideSvg('x', 14), lucideSvg(icon, 13)];
  card.innerHTML =
    `<div style="display:flex;align-items:center;gap:0.45rem;"><span style="color:var(--rs-accent);display:inline-flex;">${ic}</span><strong style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
      escapeHtml(title)
    }</strong><button type="button" class="rs-mini-icon-btn" data-dismiss aria-label="Dismiss">${closeIc}</button></div>${prevHtml}<div style="display:flex;justify-content:flex-end;gap:0.45rem;"><button type="button" class="rs-chip active" data-run style="display:inline-flex;align-items:center;gap:0.3rem;">${runIc}<span>${
      escapeHtml(actionLabel)
    }</span></button></div>`;
  const dismiss = card.querySelector<HTMLButtonElement>('[data-dismiss]');
  if (dismiss) dismiss.onclick = () => card.remove();
  const run = card.querySelector<HTMLButtonElement>('[data-run]');
  if (run) run.onclick = () => void Promise.resolve(onAction()).finally(() => card.remove());
  document.body.appendChild(card);
}

export function handlePhoneBridgeAction(
  params: Record<string, unknown> | null | undefined,
): boolean {
  if (!params || typeof params.action !== 'string' || !params.action) return false;
  if (handleFleetOpPhoneAction(params)) return true;
  if (handleMcpHubPhoneAction(params)) return true;
  const label = typeof params.label === 'string' && params.label ? params.label : '';
  if (params.action === 'speak' && params.text) {
    const text = String(params.text);
    if (params.interrupt) ttsStop();
    ttsSpeakChunk(text);
    showTransientNotice(text.slice(0, 80), 4500);
    return true;
  }
  const toast = (opts: PhoneBridgeToastOptions): true => {
    showPhoneBridgeToast(opts);
    return true;
  };
  if (params.action === 'copy_clipboard' && params.text) {
    const text = String(params.text);
    return toast({
      icon: 'copy',
      title: label || 'Copy snippet',
      preview: params.sensitive ? '•••••••••••• (sensitive)' : text.slice(0, 180),
      actionLabel: 'Copy',
      onAction: async () => {
        if (!navigator.clipboard?.writeText) return;
        await navigator.clipboard.writeText(text);
        showTransientNotice('Copied to clipboard');
      },
    });
  }
  if (params.action === 'receive_file' && params.path && params.cwd) {
    const path = String(params.path);
    const filename = (typeof params.filename === 'string' && params.filename) ||
      path.split('/').pop() || 'download';
    const qs = `cwd=${encodeURIComponent(String(params.cwd))}&path=${encodeURIComponent(path)}`;
    return toast({
      icon: 'download',
      title: label || filename,
      preview: `${filename} · ${formatBridgeBytes(Number(params.sizeBytes || 0))}`,
      actionLabel: 'Download',
      onAction: () => triggerDownload(`${getBasePrefix()}/workspace/download?${qs}`, filename),
    });
  }
  if (params.action === 'open_url' && params.url && /^https?:\/\//i.test(String(params.url))) {
    const url = String(params.url);
    return toast({
      icon: 'eye',
      title: label || 'Open link',
      preview: url,
      actionLabel: 'Open',
      onAction: () => void globalThis.open(url, '_blank', 'noopener,noreferrer'),
    });
  }
  return false;
}

function initInspectorResizer(shell: HTMLElement): void {
  const resizer = $('rs-inspector-resizer');
  if (!resizer) return;
  const [DEFAULT_W, MIN_W, MAX_W, KEY] = [340, 260, 680, 'rs_inspector_width'] as const;
  const saved = Number(storage(KEY));
  let preferred = Number.isFinite(saved) && saved >= MIN_W && saved <= MAX_W
    ? Math.round(saved)
    : DEFAULT_W;
  const applyW = (rawPx: number, persist = false): number => {
    const vw = globalThis.innerWidth || 1280;
    const max = Math.max(MIN_W, Math.min(MAX_W, Math.floor(vw * 0.5), vw - 700));
    const w = Math.max(MIN_W, Math.min(max, Math.round(rawPx)));
    shell.style.setProperty('--rs-inspector-width', `${w}px`);
    for (const [k, v] of [['min', MIN_W], ['max', max], ['now', w]] as const) {
      resizer.setAttribute(`aria-value${k}`, String(v));
    }
    if (persist) storage(KEY, String(preferred = w));
    return w;
  };
  applyW(preferred, false);
  globalThis.addEventListener(
    'resize',
    () => globalThis.innerWidth > 1024 && applyW(preferred, false),
  );
  let dragId: number | null = null;
  let lastW = preferred;
  const setDrag = (on: boolean): void => {
    shell.classList.toggle('is-resizing', on);
    resizer.classList.toggle('is-dragging', on);
  };
  const endPointer = (commit: boolean) => (ev: PointerEvent): void => {
    if (ev.pointerId !== dragId) return;
    try {
      resizer.releasePointerCapture(dragId);
    } catch { /* ignore */ }
    dragId = null;
    setDrag(false);
    if (commit) applyW(lastW, true);
  };
  const on = resizer.addEventListener.bind(resizer);
  on('pointerdown', (ev: PointerEvent) => {
    if (globalThis.innerWidth <= 1024 || ev.button !== 0) return;
    ev.preventDefault();
    resizer.setPointerCapture(dragId = ev.pointerId);
    setDrag(true);
    lastW = applyW(globalThis.innerWidth - ev.clientX, false);
  });
  on('pointermove', (ev: PointerEvent) => {
    if (ev.pointerId === dragId) lastW = applyW(globalThis.innerWidth - ev.clientX, false);
  });
  on('pointerup', endPointer(true));
  on('pointercancel', endPointer(false));
  on('dblclick', () => globalThis.innerWidth > 1024 && applyW(DEFAULT_W, true));
  on('keydown', (ev: KeyboardEvent) => {
    if (globalThis.innerWidth <= 1024) return;
    const step = ev.shiftKey ? 40 : 20;
    const cur = Number(resizer.getAttribute('aria-valuenow')) || preferred;
    const delta = ev.key === 'ArrowLeft' ? step : ev.key === 'ArrowRight' ? -step : 0;
    const next = delta ? cur + delta : (ev.key === 'Home' || ev.key === 'Enter' ? DEFAULT_W : null);
    if (next !== null) {
      ev.preventDefault();
      applyW(next, true);
    }
  });
}

function bindDialogs(shell: HTMLElement, urlParams: URLSearchParams): void {
  const newDlg = $<HTMLDialogElement>('rs-new-session-dialog');
  const cwdInp = $<HTMLInputElement>('rs-new-cwd-input');
  onClick('rs-new-session-btn', () => !isWorktreeCreateBusy() && cfgPop.openNewSessionDialog());
  onClicks(
    ['rs-new-session-close', 'rs-new-session-cancel'],
    () => !isWorktreeCreateBusy() && newDlg?.close(),
  );
  onClick('rs-dir-home-btn', () => {
    if (cwdInp) {
      cwdInp.value = '~';
      cwdInp.dispatchEvent(new Event('change'));
    }
    cfgPop.loadDirSuggestions('~');
  });
  let dirTimer: ReturnType<typeof setTimeout> | null = null;
  cwdInp?.addEventListener('input', () => {
    if (dirTimer !== null) clearTimeout(dirTimer);
    dirTimer = setTimeout(() => cfgPop.loadDirSuggestions(cwdInp.value), 120);
  });
  cwdInp?.addEventListener('keydown', (ev: KeyboardEvent) => {
    const top = state.dirListing?.entries?.[0];
    if (ev.key !== 'Tab' || !top) return;
    ev.preventDefault();
    cwdInp.value = top.path;
    cwdInp.dispatchEvent(new Event('change'));
    cfgPop.loadDirSuggestions(top.path);
  });
  const newForm = $<HTMLFormElement>('rs-new-session-form');
  if (newForm) {
    newForm.onsubmit = async (ev: SubmitEvent) => {
      ev.preventDefault();
      const targetCwd = cwdInp?.value.trim() || state.cwd;
      if (await handleNewSessionFormSubmit(targetCwd, () => newDlg?.close())) return;
      newDlg?.close();
      shell.classList.remove('show-mobile-sidebar');
      await startNewSession(targetCwd);
    };
  }
  const pairDlg = $<HTMLDialogElement>('rs-pair-dialog');
  const openPair = (): void => {
    shell.classList.remove('show-mobile-sidebar');
    void api.loadAuthImageInto($<HTMLImageElement>('rs-pair-qr-img'), '/pair.svg');
    pairDlg?.showModal();
  };
  onClick('rs-side-pair-btn', openPair);
  onClicks(['rs-pair-close', 'rs-pair-done'], () => pairDlg?.close());
  pairDlg?.addEventListener('close', () => {
    storage('rs_pair_onboarded', '1');
    api.revokeAuthImageBlob($<HTMLImageElement>('rs-pair-qr-img'));
  });
  if (pairDlg && !storage('rs_pair_onboarded') && urlParams.get('nopair') !== '1') openPair();
  const aboutDlg = $<HTMLDialogElement>('rs-about-dialog');
  onClick('rs-about-btn', () => {
    shell.classList.remove('show-mobile-sidebar');
    if (aboutDlg && !aboutDlg.open) aboutDlg.showModal();
  });
  onClicks(['rs-about-close', 'rs-about-done'], () => aboutDlg?.close());
  const hostsDlg = $<HTMLDialogElement>('rs-hosts-dialog');
  onClick('rs-host-switcher-btn', () => {
    shell.classList.remove('show-mobile-sidebar');
    if (hostsDlg && !hostsDlg.open) {
      hostsDlg.showModal();
      document.body.dispatchEvent(new CustomEvent('rs:hosts-open'));
    }
  });
  onClick('rs-hosts-close', () => hostsDlg?.close());
  for (const d of [aboutDlg, hostsDlg]) {
    d?.addEventListener('click', (ev: MouseEvent) => ev.target === d && d.close());
  }
  initFleetCommandCenter();
}

function bindShellControls(shell: HTMLElement): void {
  const toggleWs = (): void => {
    if (globalThis.innerWidth <= 1024) {
      shell.classList.remove('show-mobile-sidebar');
      shell.classList.toggle('show-mobile-inspector');
    } else shell.classList.toggle('hide-inspector');
    syncWorkspaceToggleIcon();
  };
  onClicks(['rs-topbar-cwd', 'rs-ws-toggle-btn'], toggleWs);
  inspector.updateTopbarCwd();
  onClick('rs-ws-refresh-btn', () => void inspector.refreshInspector());
  onClick('rs-menu-btn', () => {
    shell.classList.remove('show-mobile-inspector');
    shell.classList.toggle('show-mobile-sidebar');
    syncWorkspaceToggleIcon();
  });
  onClick('rs-drawer-backdrop', () => {
    shell.classList.remove('show-mobile-sidebar', 'show-mobile-inspector');
    syncWorkspaceToggleIcon();
  });
  globalThis.addEventListener('resize', syncWorkspaceToggleIcon);
  syncWorkspaceToggleIcon();
  initInspectorResizer(shell);
  const bindChips = (id: string, fn: (btn: HTMLElement) => void, sel = '.rs-chip'): void =>
    $(id)?.querySelectorAll<HTMLElement>(sel).forEach((b) => (b.onclick = () => fn(b)));
  bindChips('rs-theme-chips', (b) => {
    const next = b.dataset.themePref || 'system';
    storage('rs_theme_pref', next);
    applyThemePref(next);
    void pushFleetPrefs({ theme: next });
  }, 'button[data-theme-pref]');
  themeMq()?.addEventListener(
    'change',
    () => getStoredThemePref() === 'system' && applyThemePref('system'),
  );
  applyThemePref(getStoredThemePref());
  onClick('rs-export-btn', exportCurrentTranscript);
  bindChips('rs-filter-chips', (b) => setSessionFilter(b.dataset.filter || 'recent'));
  bindChips(
    'rs-inspector-tabs',
    (b) => b.dataset.tab && inspector.switchInspectorTab(b.dataset.tab),
  );
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  const searchInp = $<HTMLInputElement>('rs-search-input');
  if (searchInp) {
    searchInp.oninput = () => {
      state.searchQuery = searchInp.value;
      if (searchTimer !== null) clearTimeout(searchTimer);
      if (state.searchQuery.trim().length < 2) {
        state.searchSnippets = {};
        return renderSessions();
      }
      searchTimer = setTimeout(async () => {
        const q = state.searchQuery;
        try {
          const hits = await api.apiGet<unknown>(`/api/search?q=${encodeURIComponent(q)}`);
          if (state.searchQuery !== q) return;
          state.searchSnippets = {};
          for (const h of Array.isArray(hits) ? hits : []) {
            if (isRecord(h) && typeof h.session_id === 'string' && typeof h.snippet === 'string') {
              state.searchSnippets[h.session_id] = h.snippet;
            }
          }
        } catch { /* ignore */ }
        if (state.searchQuery === q) renderSessions();
      }, 150);
    };
  }
  const tl = $('rs-timeline');
  tl?.addEventListener('scroll', () => {
    if (Date.now() < state.autoScrollingUntil) return;
    const near = tl.scrollHeight - tl.scrollTop - tl.clientHeight <= 48;
    if (near === state.isPinnedToBottom) return;
    state.isPinnedToBottom = near;
    if (near) state.unseenUpdates = 0;
    plan.updateJumpLatestBtn();
  }, { passive: true });
  onClick('rs-jump-latest-btn', () => {
    Object.assign(state, {
      isPinnedToBottom: true,
      autoScrollingUntil: Date.now() + 650,
      unseenUpdates: 0,
    });
    plan.updateJumpLatestBtn();
    tl?.scrollTo({ top: tl.scrollHeight, behavior: 'smooth' });
  });
}

async function handleVisibilityChange(): Promise<void> {
  if (document.visibilityState !== 'visible') return;
  const banner = $('rs-continue-banner');
  const show = (msg: string): void => {
    const m = $('rs-continue-msg');
    if (m) m.textContent = msg;
    if (banner) banner.hidden = false;
  };
  if (isHardIncompatibleServer()) return void (banner && (banner.hidden = true));
  if (state.ws?.readyState !== WebSocket.OPEN) {
    return show('Redstart was paused while in the background.');
  }
  try {
    const latest = await api.apiGet<unknown>('/api/state');
    const sid = isRecord(latest) && typeof latest.active_session_id === 'string'
      ? latest.active_session_id
      : '';
    if (sid && sid !== state.sessionId) show('Another device switched sessions.');
    void plan.syncActiveTurns();
    void syncPendingFleetOps();
    if (state.sessionId) markSessionReadAndRefresh(state.sessionId);
    else refreshAttentionInbox();
  } catch { /* ignore */ }
}

export function initWebUi(): void {
  if (webUiInitialized || typeof document === 'undefined') return;
  const shell = getShellEl();
  if (!shell) return;
  webUiInitialized = true;
  const urlParams = new URLSearchParams(globalThis.location?.search ?? '');
  const initialTab = urlParams.get('tab');
  if (initialTab && ['changes', 'files', 'history', 'host'].includes(initialTab)) {
    state.inspectorTab = initialTab;
    $('rs-inspector-tabs')?.querySelectorAll<HTMLElement>('.rs-chip').forEach((c) =>
      c.classList.toggle('active', c.dataset.tab === initialTab)
    );
  }
  onClick('rs-continue-btn', () => {
    if (isHardIncompatibleServer()) return globalThis.location.reload();
    const b = $('rs-continue-banner');
    if (b) b.hidden = true;
    void boot();
  });
  document.addEventListener('visibilitychange', () => void handleVisibilityChange());
  api.bindHtmxAuthHeaders();
  plan.bindPlanEvents();
  bindTabStatusEvents();
  bindAttentionEvents();
  bindUsagePopoverControls();
  cfgPop.bindConfigPopoverDismiss();
  bindViewerEvents();
  hostStats.bindHostVisibilityListener();
  bindScheduleEvents();
  bindTtsVoiceList();
  bindVoicePagehide();
  bindPrefsEvents();
  applyPrefsUI();
  bindAttachmentEvents();
  bindComposerEvents();
  syncServerSelfUpdateUi();
  bindDialogs(shell, urlParams);
  initMcpHub();
  initChangesPill();
  initWorktreesUi();
  bindShellControls(shell);
  void syncFleetPrefsFromHost((theme) => applyThemePref(theme as ThemePref));
  void syncPendingFleetOps();
  void boot();
}

appHooks.exportCurrentSessionMarkdown = exportCurrentTranscript;
appHooks.handlePhoneBridgeAction = handlePhoneBridgeAction;
if (typeof document !== 'undefined' && document.querySelector('.rs-shell')) initWebUi();
