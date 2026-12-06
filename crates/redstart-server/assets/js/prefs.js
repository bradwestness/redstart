function hasComposerDraftContent() {
  return Boolean(
    (promptInputEl && promptInputEl.value.trim())
    || state.pendingImages.length
    || state.pendingFiles.length
  );
}

function syncComposerActionButton() {
  const btn = $('rs-send-btn');
  if (!btn) return;
  const hardIncompat = typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer();
  btn.disabled = hardIncompat;
  const canPtt = !hardIncompat && Boolean(SpeechRecognitionCtor || hasMediaRecorder);
  let mode = 'send';
  if (pttState.active) mode = pttState.toggleMode ? 'recording-latched' : 'recording-held';
  else if (!hasComposerDraftContent() && canPtt) mode = 'ptt';

  const prevMode = btn.dataset.mode;
  const isRec = mode === 'recording-held' || mode === 'recording-latched';
  btn.dataset.mode = mode;
  btn.classList.toggle('listening', isRec);
  btn.classList.toggle('latched', mode === 'recording-latched');

  const awaitingElicit = typeof getActivePendingElicitation === 'function' && Boolean(getActivePendingElicitation());
  if (promptInputEl) {
    promptInputEl.placeholder = hardIncompat
      ? 'Reload this tab to update Redstart before sending…'
      : (awaitingElicit
        ? 'Reply to agent\'s question…'
        : (state.isGenerating
          ? (prefs.busySendMode === 'interrupt' ? 'Interrupt & steer…' : 'Queue a follow-up message…')
          : (prefs.enterToSend
            ? 'Message, /command, or @file…'
            : 'Message, /command, or @file… (Ctrl/Cmd+Enter to send)')));
  }
  if (mode === 'recording-latched') {
    if (prevMode !== 'recording-latched') btn.innerHTML = lucideSvg('square', 19);
    btn.title = 'Listening… tap to stop & send (Esc to cancel)';
    btn.setAttribute('aria-label', 'Stop recording and send');
  } else if (mode === 'recording-held') {
    if (prevMode !== 'recording-held') btn.innerHTML = lucideSvg('mic', 20);
    btn.title = 'Listening… release to send';
    btn.setAttribute('aria-label', 'Release to send');
  } else if (mode === 'ptt') {
    if (prevMode !== 'ptt') btn.innerHTML = lucideSvg('mic', 20);
    btn.title = `Tap to dictate · Hold for push-to-talk (${prefs.pttAutoSend ? 'auto-send' : 'fill composer'})`;
    btn.setAttribute('aria-label', 'Tap to dictate or hold to talk');
  } else {
    if (prevMode !== 'send') btn.innerHTML = lucideSvg('send', 20);
    btn.title = awaitingElicit
      ? 'Reply to agent\'s question'
      : (state.isGenerating
        ? (prefs.busySendMode === 'interrupt' ? 'Interrupt & send' : 'Queue follow-up')
        : 'Send');
    btn.setAttribute('aria-label', btn.title);
  }
}

function applyPrefsUI() {
  promptInputEl.setAttribute('enterkeyhint', prefs.enterToSend ? 'send' : 'enter');
  promptInputEl.placeholder = prefs.enterToSend
    ? 'Message, /command, or @file…'
    : 'Message, /command, or @file… (Ctrl/Cmd+Enter to send)';
  const ttsBtn = $('rs-tts-btn');
  if (ttsBtn) {
    ttsBtn.hidden = !hasSpeechSynthesis;
    ttsBtn.classList.toggle('active', prefs.voiceReplies);
    ttsBtn.innerHTML = lucideSvg(prefs.voiceReplies ? 'volume2' : 'volumeX', 18);
    ttsBtn.title = prefs.voiceReplies ? 'Spoken Replies (On — click to turn off)' : 'Spoken Replies (Off — click to enable)';
  }
  syncComposerActionButton();
  const busySeg = $('rs-pref-busy-mode');
  if (busySeg) {
    busySeg.querySelectorAll('[data-busy-mode]').forEach((b) => {
      const active = b.dataset.busyMode === prefs.busySendMode;
      b.classList.toggle('active', active);
      b.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
  }
  const cbNotif = $('rs-pref-notifications');
  const notifBadge = $('rs-pref-notif-badge');
  const notifDesc = $('rs-pref-notif-desc');
  const notifActions = $('rs-pref-notif-actions');
  const notifEnableBtn = $('rs-pref-notif-enable');
  const notifTestBtn = $('rs-pref-notif-test');
  if (cbNotif) {
    const perm = typeof getBrowserNotificationStatus === 'function' ? getBrowserNotificationStatus() : 'unsupported';
    const supported = perm !== 'unsupported';
    cbNotif.disabled = !supported || perm === 'denied';
    cbNotif.checked = supported && perm !== 'denied' && prefs.browserNotifications;
    if (notifBadge) {
      if (!supported) notifBadge.textContent = 'Unsupported';
      else if (perm === 'denied') notifBadge.textContent = 'Blocked';
      else if (!prefs.browserNotifications) notifBadge.textContent = 'Muted';
      else if (perm === 'granted') notifBadge.textContent = 'Enabled';
      else notifBadge.textContent = 'Needs permission';
    }
    if (notifDesc) {
      if (!supported) {
        notifDesc.textContent = 'This browser does not support desktop notifications (tab title and favicon still update).';
      } else if (perm === 'denied') {
        notifDesc.textContent = 'Blocked by browser site settings. Re-enable notifications for this site in your browser toolbar.';
      } else {
        notifDesc.textContent = 'Notify when an agent finishes a turn or needs your input while this tab is in the background.';
      }
    }
    const showEnable = supported && perm === 'default' && prefs.browserNotifications;
    const showTest = supported && perm === 'granted' && prefs.browserNotifications;
    if (notifEnableBtn) notifEnableBtn.hidden = !showEnable;
    if (notifTestBtn) notifTestBtn.hidden = !showTest;
    if (notifActions) notifActions.hidden = !(showEnable || showTest);
  }
  const cbEnter = $('rs-pref-enter-send');
  if (cbEnter) cbEnter.checked = prefs.enterToSend;
  const cbPttAuto = $('rs-pref-ptt-autosend');
  if (cbPttAuto) cbPttAuto.checked = prefs.pttAutoSend;
  const cbVoice = $('rs-pref-voice-replies');
  if (cbVoice) {
    cbVoice.checked = prefs.voiceReplies;
    cbVoice.disabled = !hasSpeechSynthesis;
  }
  const cbConcise = $('rs-pref-concise-mode');
  if (cbConcise) cbConcise.checked = Boolean(prefs.conciseMode);
  const ttsControls = $('rs-pref-tts-controls');
  if (ttsControls) ttsControls.hidden = !hasSpeechSynthesis;
  const rateInput = $('rs-pref-tts-rate');
  if (rateInput) rateInput.value = String(prefs.ttsRate);
  const rateVal = $('rs-pref-tts-rate-val');
  if (rateVal) rateVal.textContent = `${prefs.ttsRate.toFixed(2)}×`;
  const cbRaw = $('rs-pref-ptt-raw');
  if (cbRaw) {
    cbRaw.checked = prefs.pttRawAudio || !SpeechRecognitionCtor;
    cbRaw.disabled = !SpeechRecognitionCtor || !hasMediaRecorder;
  }
  const rawDesc = $('rs-pref-ptt-raw-desc');
  if (rawDesc && !SpeechRecognitionCtor) {
    rawDesc.textContent = 'This browser does not support SpeechRecognition; Push-to-Talk automatically records local audio clips via MediaRecorder.';
  }
}

function normalizeBusySendMode(mode) {
  return String(mode || '').toLowerCase() === 'interrupt' ? 'interrupt' : 'queue';
}

function applyBusySendModeFromServer(mode) {
  if (!mode) return;
  const next = normalizeBusySendMode(mode);
  if (prefs.busySendMode === next) return;
  prefs.busySendMode = next;
  writePref('rs_pref_busy_send_mode', next);
  applyPrefsUI();
}

function setBusySendMode(mode) {
  const next = normalizeBusySendMode(mode);
  prefs.busySendMode = next;
  writePref('rs_pref_busy_send_mode', next);
  applyPrefsUI();
  persistClientState({ busy_send_mode: next });
}

function setVoiceRepliesEnabled(next) {
  prefs.voiceReplies = Boolean(next) && hasSpeechSynthesis;
  writePref('rs_pref_voice_replies', prefs.voiceReplies ? '1' : '0');
  if (!prefs.voiceReplies) {
    ttsStop();
  } else if (hasSpeechSynthesis) {
    try {
      const unlock = new SpeechSynthesisUtterance('');
      unlock.volume = 0;
      window.speechSynthesis.speak(unlock);
    } catch {}
  }
  applyPrefsUI();
}

const actionBtnEl = $('rs-send-btn');
if (actionBtnEl) {
  actionBtnEl.addEventListener('pointerdown', (ev) => {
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
    pttState.toggleMode = false;
    pttState.ignoreNextUp = false;
    try { actionBtnEl.setPointerCapture(ev.pointerId); } catch {}
    startPtt();
  });
  actionBtnEl.addEventListener('pointerup', (ev) => {
    try { actionBtnEl.releasePointerCapture(ev.pointerId); } catch {}
    if (pttState.ignoreNextUp) {
      pttState.ignoreNextUp = false;
      return;
    }
    if (!pttState.active) return;
    const heldMs = Date.now() - pttState.downAt;
    if (heldMs >= 320) {
      stopPtt(false);
    } else {
      pttState.toggleMode = true;
      setPttVisual(true, currentPttHint(pttState.mode, true));
    }
  });
  actionBtnEl.addEventListener('pointercancel', () => {
    pttState.ignoreNextUp = false;
    pttState.suppressNextClick = false;
    if (pttState.active && !pttState.toggleMode) stopPtt(true);
  });
  actionBtnEl.addEventListener('click', () => {
    if (pttState.suppressNextClick) {
      pttState.suppressNextClick = false;
      return;
    }
    if (actionBtnEl.dataset.mode === 'send') {
      $('rs-composer-form').requestSubmit();
    }
  });
  actionBtnEl.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      const mode = actionBtnEl.dataset.mode;
      if (mode === 'recording-held' || mode === 'recording-latched') stopPtt(false);
      else if (mode === 'ptt') { pttState.toggleMode = true; startPtt(); }
      else $('rs-composer-form').requestSubmit();
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && pttState.active) {
      ev.preventDefault();
      stopPtt(true);
    }
  });
}

if ($('rs-tts-btn')) {
  $('rs-tts-btn').onclick = () => setVoiceRepliesEnabled(!prefs.voiceReplies);
}
const prefsDialog = $('rs-prefs-dialog');
const openPrefsDialog = () => {
  shell.classList.remove('show-mobile-sidebar');
  populateTtsVoices();
  applyPrefsUI();
  updateTtsSpeakingUi();
  if (prefsDialog && !prefsDialog.open) prefsDialog.showModal();
};
if ($('rs-side-prefs-btn')) $('rs-side-prefs-btn').onclick = openPrefsDialog;
if ($('rs-prefs-close')) $('rs-prefs-close').onclick = () => prefsDialog.close();
if ($('rs-prefs-done')) $('rs-prefs-done').onclick = () => prefsDialog.close();
if (prefsDialog) {
  prefsDialog.addEventListener('click', (ev) => {
    if (ev.target === prefsDialog) prefsDialog.close();
  });
}
if ($('rs-pref-busy-mode')) {
  $('rs-pref-busy-mode').querySelectorAll('[data-busy-mode]').forEach((btn) => {
    btn.onclick = () => setBusySendMode(btn.dataset.busyMode);
  });
}
if ($('rs-pref-notifications')) {
  $('rs-pref-notifications').onchange = async (ev) => {
    prefs.browserNotifications = Boolean(ev.target.checked);
    writePref('rs_pref_browser_notifications', prefs.browserNotifications ? '1' : '0');
    if (prefs.browserNotifications && typeof getBrowserNotificationStatus === 'function' && getBrowserNotificationStatus() === 'default') {
      await requestBrowserNotificationPermission();
    }
    applyPrefsUI();
  };
}
if ($('rs-pref-notif-enable')) {
  $('rs-pref-notif-enable').onclick = async () => {
    prefs.browserNotifications = true;
    writePref('rs_pref_browser_notifications', '1');
    await requestBrowserNotificationPermission();
    applyPrefsUI();
  };
}
if ($('rs-pref-notif-test')) {
  $('rs-pref-notif-test').onclick = () => {
    if (typeof notifyBrowserAttention === 'function') {
      notifyBrowserAttention('Redstart · Test notification', 'Desktop notifications are working for this browser.', null, { force: true });
    }
  };
}
if ($('rs-pref-enter-send')) {
  $('rs-pref-enter-send').onchange = (ev) => {
    prefs.enterToSend = Boolean(ev.target.checked);
    writePref('rs_pref_enter_to_send', prefs.enterToSend ? '1' : '0');
    applyPrefsUI();
  };
}
if ($('rs-pref-ptt-autosend')) {
  $('rs-pref-ptt-autosend').onchange = (ev) => {
    prefs.pttAutoSend = Boolean(ev.target.checked);
    writePref('rs_pref_ptt_auto_send', prefs.pttAutoSend ? '1' : '0');
    applyPrefsUI();
  };
}
if ($('rs-pref-voice-replies')) {
  $('rs-pref-voice-replies').onchange = (ev) => setVoiceRepliesEnabled(ev.target.checked);
}
if ($('rs-pref-concise-mode')) {
  $('rs-pref-concise-mode').onchange = (ev) => {
    prefs.conciseMode = Boolean(ev.target.checked);
    writePref('rs_pref_concise_mode', prefs.conciseMode ? '1' : '0');
    applyPrefsUI();
  };
}
if ($('rs-pref-tts-voice')) {
  $('rs-pref-tts-voice').onchange = (ev) => {
    prefs.ttsVoice = ev.target.value || '';
    writePref('rs_pref_tts_voice', prefs.ttsVoice);
  };
}
if ($('rs-pref-tts-rate')) {
  $('rs-pref-tts-rate').oninput = (ev) => {
    const val = parseFloat(ev.target.value);
    if (Number.isFinite(val)) {
      prefs.ttsRate = val;
      writePref('rs_pref_tts_rate', String(val));
      const lbl = $('rs-pref-tts-rate-val');
      if (lbl) lbl.textContent = `${val.toFixed(2)}×`;
    }
  };
}
if ($('rs-pref-ptt-raw')) {
  $('rs-pref-ptt-raw').onchange = (ev) => {
    prefs.pttRawAudio = Boolean(ev.target.checked);
    writePref('rs_pref_ptt_raw_audio', prefs.pttRawAudio ? '1' : '0');
    applyPrefsUI();
  };
}
if ($('rs-pref-tts-stop')) {
  $('rs-pref-tts-stop').onclick = ttsStop;
}
