/** Composer action button mode sync, preferences dialog, and voice/notification controls. */
import { apiGet } from '@rs/api';
import { $, getShellEl, lucideSvg } from '@rs/dom';
import {
  hasSyncedBusySendModeFromFleet,
  markBusySendModeSyncedFromFleet,
  pushFleetPrefs,
} from '@rs/fleet';
import {
  hideActiveNudge,
  initNudges,
  resetAllNudges,
  scheduleNudgeEvaluation,
  setFeatureTipsEnabled,
  syncTipsPrefControl,
} from '@rs/nudges';
import { initPushPrefs, refreshPushEndpoints } from '@rs/push_prefs';
import { initPwa } from '@rs/pwa';
import { appHooks, persistClientState, state } from '@rs/state';
import {
  getBrowserNotificationStatus,
  notifyBrowserAttention,
  requestBrowserNotificationPermission,
} from '@rs/tab_status';
import {
  getSpeechRecognitionCtor,
  hasMediaRecorder,
  hasSpeechSynthesis,
  populateTtsVoices,
  prefs,
  ttsStop,
  updateTtsSpeakingUi,
  writePref,
} from '@rs/tts';
import { currentPttHint, pttState, setPttVisual, startPtt, stopPtt } from '@rs/voice';

const getPromptInput = (): HTMLTextAreaElement | null => $<HTMLTextAreaElement>('rs-prompt-input');
const requestComposerSubmit = (): void => {
  const form = $<HTMLFormElement>('rs-composer-form');
  if (form && typeof form.requestSubmit === 'function') form.requestSubmit();
};
const setChecked = (id: string, checked: boolean): HTMLInputElement | null => {
  const el = $<HTMLInputElement>(id);
  if (el) el.checked = checked;
  return el;
};
const setHidden = (id: string, hidden: boolean): void => {
  const el = $(id);
  if (el) el.hidden = hidden;
};

export function hasComposerDraftContent(): boolean {
  return Boolean(
    getPromptInput()?.value.trim() || state.pendingImages.length || state.pendingFiles.length,
  );
}

export function syncComposerActionButton(): void {
  const btn = $<HTMLButtonElement>('rs-send-btn');
  if (!btn) return;
  const hardIncompat = appHooks.isHardIncompatibleServer();
  btn.disabled = hardIncompat;
  const canPtt = !hardIncompat && Boolean(getSpeechRecognitionCtor() || hasMediaRecorder());
  let mode: 'send' | 'ptt' | 'recording-held' | 'recording-latched' = 'send';
  if (pttState.active) mode = pttState.toggleMode ? 'recording-latched' : 'recording-held';
  else if (!hasComposerDraftContent() && canPtt) mode = 'ptt';

  const prevMode = btn.dataset.mode;
  btn.dataset.mode = mode;
  btn.classList.toggle('listening', mode === 'recording-held' || mode === 'recording-latched');
  btn.classList.toggle('latched', mode === 'recording-latched');

  const awaitingElicit = Boolean(appHooks.getActivePendingElicitation());
  const promptInputEl = getPromptInput();
  if (promptInputEl) {
    promptInputEl.placeholder = hardIncompat
      ? 'Reload this tab to update Redstart before sending…'
      : awaitingElicit
      ? "Reply to agent's question…"
      : state.isGenerating
      ? (prefs.busySendMode === 'interrupt' ? 'Interrupt & steer…' : 'Queue a follow-up message…')
      : prefs.enterToSend
      ? 'Message, /command, or @file…'
      : 'Message, /command, or @file… (Ctrl/Cmd+Enter to send)';
  }
  if (mode === 'recording-latched') {
    if (prevMode !== mode) btn.innerHTML = lucideSvg('square', 19);
    btn.title = 'Listening… tap to stop & send (Esc to cancel)';
    btn.setAttribute('aria-label', 'Stop recording and send');
  } else if (mode === 'recording-held') {
    if (prevMode !== mode) btn.innerHTML = lucideSvg('mic', 20);
    btn.title = 'Listening… release to send';
    btn.setAttribute('aria-label', 'Release to send');
  } else if (mode === 'ptt') {
    if (prevMode !== mode) btn.innerHTML = lucideSvg('mic', 20);
    btn.title = `Tap to dictate · Hold for push-to-talk (${
      prefs.pttAutoSend ? 'auto-send' : 'fill composer'
    })`;
    btn.setAttribute('aria-label', 'Tap to dictate or hold to talk');
  } else {
    if (prevMode !== mode) btn.innerHTML = lucideSvg('send', 20);
    btn.title = awaitingElicit
      ? "Reply to agent's question"
      : state.isGenerating
      ? (prefs.busySendMode === 'interrupt' ? 'Interrupt & send' : 'Queue follow-up')
      : 'Send';
    btn.setAttribute('aria-label', btn.title);
  }
}

function syncNotificationPrefsUI(): void {
  const cbNotif = $<HTMLInputElement>('rs-pref-notifications');
  if (!cbNotif) return;
  const perm = getBrowserNotificationStatus();
  const supported = perm !== 'unsupported';
  cbNotif.disabled = !supported || perm === 'denied';
  cbNotif.checked = supported && perm !== 'denied' && prefs.browserNotifications;
  const notifBadge = $('rs-pref-notif-badge');
  if (notifBadge) {
    notifBadge.textContent = !supported
      ? 'Unsupported'
      : perm === 'denied'
      ? 'Blocked'
      : !prefs.browserNotifications
      ? 'Muted'
      : perm === 'granted'
      ? 'Enabled'
      : 'Needs permission';
  }
  const notifDesc = $('rs-pref-notif-desc');
  if (notifDesc) {
    notifDesc.textContent = !supported
      ? 'This browser does not support desktop notifications (tab title and favicon still update).'
      : perm === 'denied'
      ? 'Blocked by browser site settings. Re-enable notifications for this site in your browser toolbar.'
      : 'Notify when an agent finishes a turn or needs your input while this tab is in the background.';
  }
  const showEnable = supported && perm === 'default' && prefs.browserNotifications;
  const showTest = supported && perm === 'granted' && prefs.browserNotifications;
  setHidden('rs-pref-notif-enable', !showEnable);
  setHidden('rs-pref-notif-test', !showTest);
  setHidden('rs-pref-notif-actions', !(showEnable || showTest));
}

export function applyPrefsUI(): void {
  const ttsSupported = hasSpeechSynthesis();
  const speechRecSupported = Boolean(getSpeechRecognitionCtor());
  const promptInputEl = getPromptInput();
  if (promptInputEl) {
    promptInputEl.setAttribute('enterkeyhint', prefs.enterToSend ? 'send' : 'enter');
    promptInputEl.placeholder = prefs.enterToSend
      ? 'Message, /command, or @file…'
      : 'Message, /command, or @file… (Ctrl/Cmd+Enter to send)';
  }
  const ttsBtn = $('rs-tts-btn');
  if (ttsBtn) {
    ttsBtn.hidden = !ttsSupported;
    ttsBtn.classList.toggle('active', prefs.voiceReplies);
    ttsBtn.innerHTML = lucideSvg(prefs.voiceReplies ? 'volume2' : 'volumeX', 18);
    ttsBtn.title = prefs.voiceReplies
      ? 'Spoken Replies (On — click to turn off)'
      : 'Spoken Replies (Off — click to enable)';
  }
  syncComposerActionButton();
  $('rs-pref-busy-mode')?.querySelectorAll<HTMLElement>('[data-busy-mode]').forEach((b) => {
    const active = b.dataset.busyMode === prefs.busySendMode;
    b.classList.toggle('active', active);
    b.setAttribute('aria-pressed', active ? 'true' : 'false');
  });
  syncNotificationPrefsUI();
  syncTipsPrefControl();
  setChecked('rs-pref-enter-send', prefs.enterToSend);
  setChecked('rs-pref-ptt-autosend', prefs.pttAutoSend);
  const cbVoice = setChecked('rs-pref-voice-replies', prefs.voiceReplies);
  if (cbVoice) cbVoice.disabled = !ttsSupported;
  setChecked('rs-pref-concise-mode', Boolean(prefs.conciseMode));
  setHidden('rs-pref-tts-controls', !ttsSupported || !prefs.voiceReplies);
  const ttsVoiceEl = $<HTMLSelectElement>('rs-pref-tts-voice');
  if (ttsVoiceEl) ttsVoiceEl.value = prefs.ttsVoice;
  const rateInput = $<HTMLInputElement>('rs-pref-tts-rate');
  if (rateInput) rateInput.value = String(prefs.ttsRate);
  const rateVal = $('rs-pref-tts-rate-val');
  if (rateVal) rateVal.textContent = `${prefs.ttsRate.toFixed(2)}×`;
  const cbRaw = setChecked('rs-pref-ptt-raw', prefs.pttRawAudio || !speechRecSupported);
  if (cbRaw) cbRaw.disabled = !speechRecSupported || !hasMediaRecorder();
  const rawDesc = $('rs-pref-ptt-raw-desc');
  if (rawDesc && !speechRecSupported) {
    rawDesc.textContent =
      'This browser does not support SpeechRecognition; Push-to-Talk automatically records local audio clips via MediaRecorder.';
  }
}

export function normalizeBusySendMode(mode: unknown): 'queue' | 'interrupt' {
  return String(mode || '').toLowerCase() === 'interrupt' ? 'interrupt' : 'queue';
}

export function applyBusySendModeFromServer(
  mode: unknown,
  opts?: { fromBoot?: boolean },
): void {
  if (!mode) return;
  if (opts?.fromBoot && hasSyncedBusySendModeFromFleet()) return;
  const next = normalizeBusySendMode(mode);
  if (prefs.busySendMode === next) return;
  prefs.busySendMode = next;
  writePref('rs_pref_busy_send_mode', next);
  applyPrefsUI();
}

export function setBusySendMode(mode: unknown): void {
  const next = normalizeBusySendMode(mode);
  markBusySendModeSyncedFromFleet();
  prefs.busySendMode = next;
  writePref('rs_pref_busy_send_mode', next);
  applyPrefsUI();
  persistClientState({ busy_send_mode: next });
  void pushFleetPrefs({ busy_send_mode: next });
}

export function setVoiceRepliesEnabled(next: unknown): void {
  const ttsSupported = hasSpeechSynthesis();
  prefs.voiceReplies = Boolean(next) && ttsSupported;
  writePref('rs_pref_voice_replies', prefs.voiceReplies ? '1' : '0');
  if (!prefs.voiceReplies) ttsStop();
  else if (ttsSupported) {
    try {
      const unlock = new globalThis.SpeechSynthesisUtterance('');
      unlock.volume = 0;
      globalThis.speechSynthesis.speak(unlock);
    } catch { /* ignore unlock failure */ }
  }
  applyPrefsUI();
  void pushFleetPrefs({ voice_replies: prefs.voiceReplies ? 'true' : 'false' });
}

export type PrefsTabId = 'general' | 'voice' | 'auth';

export function selectPrefsTab(tab: PrefsTabId): void {
  const normalized: PrefsTabId = tab === 'voice' || tab === 'auth' ? tab : 'general';
  $('rs-prefs-tabs')?.querySelectorAll<HTMLElement>('[data-prefs-tab]').forEach((btn) => {
    const active = btn.dataset.prefsTab === normalized;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-selected', active ? 'true' : 'false');
  });
  $('rs-prefs-dialog')?.querySelectorAll<HTMLElement>('[data-prefs-panel]').forEach((panel) => {
    panel.hidden = panel.dataset.prefsPanel !== normalized;
  });
}

let hostAuthSeq = 0;

async function refreshHostAuthStatus(): Promise<void> {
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
    const caller = data?.caller;
    const kind = caller?.auth_kind || 'unknown';
    const who = caller?.login || caller?.node_name || '';
    const kindLabel = kind === 'tailscale_owner'
      ? `Signed in via Tailscale${who ? ` (${who})` : ''}`
      : kind === 'tailscale_peer'
      ? `Tailscale Mesh Peer${who ? ` (${who})` : ''}`
      : kind === 'session_cookie'
      ? 'Signed in via browser session cookie'
      : kind === 'bearer_token'
      ? 'Authenticated via bearer token'
      : kind === 'query_token'
      ? 'Authenticated via query token'
      : kind === 'no_auth_configured'
      ? 'Open loopback access (no token configured)'
      : 'Authentication status unavailable';
    statusEl.textContent = kindLabel;
    if (metaEl) {
      const parts: string[] = [
        `Mode: ${data.tailscale_auth_mode || 'auto'}`,
        data.tailscale_auth_active ? 'Tailscale active' : 'Tailscale inactive',
      ];
      if (data.role) parts.push(`Role: ${data.role}`);
      if (data.tailscale_tags?.length) parts.push(`Tags: ${data.tailscale_tags.join(', ')}`);
      metaEl.textContent = parts.join(' · ');
      metaEl.hidden = false;
    }
  } catch {
    if (seq !== hostAuthSeq) return;
    statusEl.textContent = 'Unable to load host authentication status.';
    if (metaEl) metaEl.hidden = true;
  }
}
export function openPrefsDialog(initialTab: PrefsTabId = 'general'): void {
  getShellEl()?.classList.remove('show-mobile-sidebar');
  selectPrefsTab(initialTab);
  populateTtsVoices();
  applyPrefsUI();
  updateTtsSpeakingUi();
  void refreshPushEndpoints();
  void refreshHostAuthStatus();
  const prefsDialog = $<HTMLDialogElement>('rs-prefs-dialog');
  if (prefsDialog && !prefsDialog.open) prefsDialog.showModal();
}

const boundActionButtons = new WeakSet<HTMLElement>();
const boundEscapeDocuments = new WeakSet<Document>();
const boundPrefsDialogs = new WeakSet<HTMLElement>();

function bindActionButtonEvents(): void {
  const actionBtnEl = $<HTMLButtonElement>('rs-send-btn');
  if (!actionBtnEl || boundActionButtons.has(actionBtnEl)) return;
  boundActionButtons.add(actionBtnEl);
  actionBtnEl.addEventListener('pointerdown', (ev: PointerEvent) => {
    if (ev.button !== 0) return;
    const mode = actionBtnEl.dataset.mode;
    if (mode !== 'ptt' && mode !== 'recording-held' && mode !== 'recording-latched') {
      pttState.suppressNextClick = false;
      return;
    }
    ev.preventDefault();
    pttState.suppressNextClick = true;
    if (pttState.active) {
      pttState.ignoreNextUp = true;
      stopPtt(false);
      return;
    }
    pttState.downAt = Date.now();
    pttState.toggleMode = pttState.ignoreNextUp = false;
    try {
      actionBtnEl.setPointerCapture(ev.pointerId);
    } catch { /* unsupported */ }
    startPtt();
  });
  actionBtnEl.addEventListener('pointerup', (ev: PointerEvent) => {
    try {
      actionBtnEl.releasePointerCapture(ev.pointerId);
    } catch { /* not held */ }
    if (pttState.ignoreNextUp) {
      pttState.ignoreNextUp = false;
      return;
    }
    if (!pttState.active) return;
    if (Date.now() - pttState.downAt >= 320) stopPtt(false);
    else {
      pttState.toggleMode = true;
      setPttVisual(true, currentPttHint(pttState.mode, true));
    }
  });
  actionBtnEl.addEventListener('pointercancel', () => {
    pttState.ignoreNextUp = pttState.suppressNextClick = false;
    if (pttState.active && !pttState.toggleMode) stopPtt(true);
  });
  actionBtnEl.addEventListener('click', () => {
    if (pttState.suppressNextClick) {
      pttState.suppressNextClick = false;
      return;
    }
    if (actionBtnEl.dataset.mode === 'send') requestComposerSubmit();
  });
  actionBtnEl.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key !== 'Enter' && ev.key !== ' ') return;
    ev.preventDefault();
    const mode = actionBtnEl.dataset.mode;
    if (mode === 'recording-held' || mode === 'recording-latched') stopPtt(false);
    else if (mode === 'ptt') {
      pttState.toggleMode = true;
      startPtt();
    } else requestComposerSubmit();
  });
  if (typeof document !== 'undefined' && !boundEscapeDocuments.has(document)) {
    boundEscapeDocuments.add(document);
    document.addEventListener('keydown', (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && pttState.active) {
        ev.preventDefault();
        stopPtt(true);
      }
    });
  }
}

type BoolPrefField = 'enterToSend' | 'pttAutoSend' | 'conciseMode' | 'pttRawAudio';

const BOOL_PREF_SYNC_KEY: Record<BoolPrefField, string> = {
  enterToSend: 'enter_to_send',
  pttAutoSend: 'ptt_auto_send',
  conciseMode: 'concise_mode',
  pttRawAudio: 'ptt_raw_audio',
};

function bindBoolPrefCheckbox(id: string, storageKey: string, field: BoolPrefField): void {
  const cb = $<HTMLInputElement>(id);
  if (!cb) return;
  cb.onchange = () => {
    prefs[field] = Boolean(cb.checked);
    writePref(storageKey, prefs[field] ? '1' : '0');
    void pushFleetPrefs({ [BOOL_PREF_SYNC_KEY[field]]: prefs[field] ? 'true' : 'false' });
    applyPrefsUI();
  };
}

function bindClick(id: string, handler: () => void | Promise<void>): void {
  const el = $(id);
  if (el) el.onclick = handler;
}

export function bindPrefsEvents(): void {
  initNudges();
  initPushPrefs();
  initPwa();
  bindActionButtonEvents();
  bindClick('rs-tts-btn', () => setVoiceRepliesEnabled(!prefs.voiceReplies));
  bindClick('rs-side-prefs-btn', () => {
    hideActiveNudge();
    openPrefsDialog('general');
  });
  $('rs-prefs-tabs')?.querySelectorAll<HTMLElement>('[data-prefs-tab]').forEach((btn) => {
    btn.onclick = () => selectPrefsTab((btn.dataset.prefsTab as PrefsTabId) || 'general');
  });
  const closeDialog = () => $<HTMLDialogElement>('rs-prefs-dialog')?.close();
  bindClick('rs-prefs-close', closeDialog);
  bindClick('rs-prefs-done', closeDialog);
  const prefsDialog = $<HTMLDialogElement>('rs-prefs-dialog');
  if (prefsDialog && !boundPrefsDialogs.has(prefsDialog)) {
    boundPrefsDialogs.add(prefsDialog);
    prefsDialog.addEventListener('click', (ev: MouseEvent) => {
      if (ev.target === prefsDialog) prefsDialog.close();
    });
    prefsDialog.addEventListener('close', () => scheduleNudgeEvaluation(600));
  }
  $('rs-pref-busy-mode')?.querySelectorAll<HTMLElement>('[data-busy-mode]').forEach((btn) => {
    btn.onclick = () => setBusySendMode(btn.dataset.busyMode);
  });
  const setNotifEnabled = async (enabled: boolean, alwaysRequest: boolean) => {
    prefs.browserNotifications = enabled;
    writePref('rs_pref_browser_notifications', enabled ? '1' : '0');
    void pushFleetPrefs({ browser_notifications: enabled ? 'true' : 'false' });
    if (enabled && (alwaysRequest || getBrowserNotificationStatus() === 'default')) {
      await requestBrowserNotificationPermission();
    }
    applyPrefsUI();
  };
  const cbNotif = $<HTMLInputElement>('rs-pref-notifications');
  if (cbNotif) cbNotif.onchange = () => setNotifEnabled(Boolean(cbNotif.checked), false);
  bindClick('rs-pref-notif-enable', () => setNotifEnabled(true, true));
  bindClick('rs-pref-notif-test', () => {
    notifyBrowserAttention(
      'Redstart · Test notification',
      'Desktop notifications are working for this browser.',
      null,
      { force: true },
    );
  });
  bindBoolPrefCheckbox('rs-pref-enter-send', 'rs_pref_enter_to_send', 'enterToSend');
  bindBoolPrefCheckbox('rs-pref-ptt-autosend', 'rs_pref_ptt_auto_send', 'pttAutoSend');
  bindBoolPrefCheckbox('rs-pref-concise-mode', 'rs_pref_concise_mode', 'conciseMode');
  bindBoolPrefCheckbox('rs-pref-ptt-raw', 'rs_pref_ptt_raw_audio', 'pttRawAudio');
  const cbVoice = $<HTMLInputElement>('rs-pref-voice-replies');
  if (cbVoice) cbVoice.onchange = () => setVoiceRepliesEnabled(cbVoice.checked);
  const ttsVoiceEl = $<HTMLSelectElement>('rs-pref-tts-voice');
  if (ttsVoiceEl) {
    ttsVoiceEl.onchange = () => {
      prefs.ttsVoice = ttsVoiceEl.value || '';
      writePref('rs_pref_tts_voice', prefs.ttsVoice);
      void pushFleetPrefs({ tts_voice: prefs.ttsVoice });
    };
  }
  const ttsRateEl = $<HTMLInputElement>('rs-pref-tts-rate');
  if (ttsRateEl) {
    ttsRateEl.oninput = () => {
      const val = parseFloat(ttsRateEl.value);
      if (Number.isFinite(val)) {
        prefs.ttsRate = val;
        writePref('rs_pref_tts_rate', String(val));
        const lbl = $('rs-pref-tts-rate-val');
        if (lbl) lbl.textContent = `${val.toFixed(2)}×`;
      }
    };
    ttsRateEl.onchange = () => {
      void pushFleetPrefs({ tts_rate: String(prefs.ttsRate) });
    };
  }
  bindClick('rs-pref-tts-stop', ttsStop);
  const cbTips = $<HTMLInputElement>('rs-pref-tips-enabled');
  if (cbTips) cbTips.onchange = () => setFeatureTipsEnabled(Boolean(cbTips.checked));
  bindClick('rs-pref-reset-tips', resetAllNudges);
}

appHooks.syncComposerActionButton = syncComposerActionButton;
appHooks.applyPrefsUI = applyPrefsUI;
appHooks.applyBusySendModeFromServer = applyBusySendModeFromServer;
