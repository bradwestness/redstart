const promptInputEl = $('rs-prompt-input');

// --- Voice (Web Speech TTS + Push-to-Talk) & Composer Preferences ---
const SpeechRecognitionCtor = window.SpeechRecognition || window.webkitSpeechRecognition || null;
const hasSpeechSynthesis = ('speechSynthesis' in window) && typeof SpeechSynthesisUtterance !== 'undefined';
const hasMediaRecorder = Boolean(navigator.mediaDevices && navigator.mediaDevices.getUserMedia && typeof MediaRecorder !== 'undefined');

function readBoolPref(key, fallback) {
  try {
    const v = localStorage.getItem(key);
    if (v === '1' || v === 'true') return true;
    if (v === '0' || v === 'false') return false;
  } catch {}
  return fallback;
}
function writePref(key, val) {
  try { localStorage.setItem(key, String(val)); } catch {}
}

const prefs = {
  busySendMode: (() => {
    try { return localStorage.getItem('rs_pref_busy_send_mode') === 'interrupt' ? 'interrupt' : 'queue'; } catch { return 'queue'; }
  })(),
  enterToSend: readBoolPref('rs_pref_enter_to_send', true),
  browserNotifications: readBoolPref('rs_pref_browser_notifications', true),
  pttAutoSend: readBoolPref('rs_pref_ptt_auto_send', true),
  voiceReplies: readBoolPref('rs_pref_voice_replies', false),
  conciseMode: readBoolPref('rs_pref_concise_mode', false),
  pttRawAudio: readBoolPref('rs_pref_ptt_raw_audio', !SpeechRecognitionCtor),
  ttsVoice: (() => { try { return localStorage.getItem('rs_pref_tts_voice') || ''; } catch { return ''; } })(),
  ttsRate: (() => {
    try {
      const n = parseFloat(localStorage.getItem('rs_pref_tts_rate') || '1.0');
      return Number.isFinite(n) ? Math.min(1.5, Math.max(0.8, n)) : 1.0;
    } catch { return 1.0; }
  })(),
};

const ttsState = { buffer: '', inCodeFence: false, speakingCount: 0, fenceCarry: '' };

function sanitizeSpeechText(raw) {
  let t = String(raw || '');
  t = t.replace(/!\[[^\]]*\]\([^)]*\)/g, ' ');
  t = t.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1');
  t = t.replace(/https?:\/\/\S+/g, ' ');
  t = t.replace(/`([^`]{1,48})`/g, '$1');
  t = t.replace(/`[^`]+`/g, ' ');
  t = t.replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '');
  t = t.replace(/[*_~]+/g, '');
  t = t.replace(/\s+/g, ' ').trim();
  return t;
}

function updateTtsSpeakingUi() {
  const stopBtn = $('rs-pref-tts-stop');
  if (stopBtn) stopBtn.hidden = ttsState.speakingCount <= 0;
  if (ttsState.speakingCount > 0 && !state.isGenerating && !pttState.active) {
    const pill = $('rs-activity-pill');
    if (pill) {
      pill.innerHTML = '<span class="rs-activity-dot"></span>Speaking…';
      pill.hidden = false;
    }
  } else if (!state.isGenerating && !pttState.active) {
    const pill = $('rs-activity-pill');
    if (pill && pill.textContent === 'Speaking…') pill.hidden = true;
  }
}

function ttsSpeakChunk(rawSentence) {
  if (!hasSpeechSynthesis || !prefs.voiceReplies) return;
  const clean = sanitizeSpeechText(rawSentence);
  if (!clean || !/[A-Za-z0-9]/.test(clean)) return;
  try {
    const utt = new SpeechSynthesisUtterance(clean);
    utt.rate = prefs.ttsRate;
    if (prefs.ttsVoice) {
      const match = window.speechSynthesis.getVoices().find((v) => v.voiceURI === prefs.ttsVoice || v.name === prefs.ttsVoice);
      if (match) utt.voice = match;
    }
    utt.onstart = () => { ttsState.speakingCount += 1; updateTtsSpeakingUi(); };
    const done = () => { ttsState.speakingCount = Math.max(0, ttsState.speakingCount - 1); updateTtsSpeakingUi(); };
    utt.onend = done;
    utt.onerror = done;
    window.speechSynthesis.speak(utt);
  } catch {}
}

function ttsFeedDelta(delta) {
  if (!hasSpeechSynthesis || !prefs.voiceReplies || !delta) return;
  const combined = ttsState.fenceCarry + String(delta);
  ttsState.fenceCarry = '';
  let i = 0;
  while (i < combined.length) {
    const idx = combined.indexOf('```', i);
    if (idx === -1) {
      let tail = combined.slice(i);
      const m = tail.match(/`{1,2}$/);
      if (m) {
        ttsState.fenceCarry = m[0];
        tail = tail.slice(0, tail.length - m[0].length);
      }
      if (!ttsState.inCodeFence) ttsState.buffer += tail;
      break;
    }
    if (!ttsState.inCodeFence) ttsState.buffer += combined.slice(i, idx);
    ttsState.inCodeFence = !ttsState.inCodeFence;
    i = idx + 3;
    if (ttsState.inCodeFence) {
      const nl = combined.indexOf('\n', i);
      if (nl !== -1) i = nl + 1;
    }
  }
  const re = /[.!?]+(?:\s+|$)|\n{2,}/g;
  let lastEnd = 0;
  for (let m; (m = re.exec(ttsState.buffer)) !== null;) {
    const end = m.index + m[0].length;
    const sentence = ttsState.buffer.slice(lastEnd, end);
    if (sentence.trim().length >= 3) { ttsSpeakChunk(sentence); lastEnd = end; }
  }
  if (lastEnd > 0) ttsState.buffer = ttsState.buffer.slice(lastEnd);
  while (ttsState.buffer.length > 8192) {
    const cut = Math.max(ttsState.buffer.lastIndexOf('\n', 8192), ttsState.buffer.lastIndexOf(' ', 8192));
    const splitAt = cut >= 2048 ? cut + 1 : 8192;
    ttsSpeakChunk(ttsState.buffer.slice(0, splitAt));
    ttsState.buffer = ttsState.buffer.slice(splitAt);
  }
}

function ttsFlush() {
  if (!hasSpeechSynthesis || !prefs.voiceReplies) {
    ttsState.buffer = '';
    ttsState.fenceCarry = '';
    ttsState.inCodeFence = false;
    return;
  }
  const rem = ttsState.buffer.trim();
  ttsState.buffer = '';
  ttsState.fenceCarry = '';
  ttsState.inCodeFence = false;
  if (rem) ttsSpeakChunk(rem);
}

function ttsStop() {
  ttsState.buffer = '';
  ttsState.fenceCarry = '';
  ttsState.inCodeFence = false;
  ttsState.speakingCount = 0;
  if (hasSpeechSynthesis) {
    try { window.speechSynthesis.cancel(); } catch {}
  }
  updateTtsSpeakingUi();
}

function populateTtsVoices() {
  const sel = $('rs-pref-tts-voice');
  if (!sel || !hasSpeechSynthesis) return;
  const voices = window.speechSynthesis.getVoices() || [];
  const cur = prefs.ttsVoice;
  sel.innerHTML = '<option value="">System default</option>';
  voices.forEach((v) => {
    const opt = document.createElement('option');
    opt.value = v.voiceURI || v.name;
    opt.textContent = `${v.name} (${v.lang})${v.localService ? '' : ' · cloud'}`;
    sel.appendChild(opt);
  });
  if (cur) sel.value = cur;
}
if (hasSpeechSynthesis) {
  populateTtsVoices();
  window.speechSynthesis.onvoiceschanged = populateTtsVoices;
}

const MAX_PTT_AUDIO_BYTES = 8 * 1024 * 1024;
const pttState = {
  active: false,
  mode: null,
  sessionSeq: 0,
  downAt: 0,
  toggleMode: false,
  stopRequested: false,
  ignoreNextUp: false,
  suppressNextClick: false,
  lastErrorShown: false,
  emptyRestarts: 0,
  recognition: null,
  mediaRecorder: null,
  mediaStream: null,
  audioChunks: [],
  audioBytes: 0,
  baseText: '',
  accumulatedText: '',
  finalText: '',
  cancelled: false,
};

function resetMediaPttState(streamToStop = null, keepErrorPill = false) {
  const s = streamToStop || pttState.mediaStream;
  if (s) s.getTracks().forEach((t) => { t.onended = null; try { t.stop(); } catch {} });
  pttState.active = false;
  pttState.mode = null;
  pttState.mediaRecorder = null;
  pttState.mediaStream = null;
  pttState.audioChunks = [];
  pttState.audioBytes = 0;
  pttState.toggleMode = false;
  pttState.stopRequested = false;
  setPttVisual(false, null, keepErrorPill);
}

function currentPttHint(mode, latched) {
  const prefix = mode === 'media' ? 'Recording audio…' : 'Listening…';
  return latched ? `${prefix} tap to send` : `${prefix} release to send`;
}

function combinedPttTranscript() {
  return [pttState.accumulatedText, pttState.finalText].map((s) => (s || '').trim()).filter(Boolean).join(' ');
}

function setPttVisual(active, label, keepErrorPill = false) {
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  const pill = $('rs-activity-pill');
  if (active && pill) {
    pill.innerHTML = `<span class="rs-activity-dot"></span>${escapeHtml(label || 'Listening…')}`;
    pill.hidden = false;
  } else if (!active && pill && !state.isGenerating && !keepErrorPill) {
    pill.hidden = true;
  }
}

function finalizePttText(spoken) {
  const clean = (spoken || '').trim();
  const combined = pttState.baseText
    ? (clean ? `${pttState.baseText.trimEnd()} ${clean}` : pttState.baseText)
    : clean;
  promptInputEl.value = combined;
  renderSlashPopup();
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (clean && prefs.pttAutoSend) {
    $('rs-composer-form').requestSubmit();
  } else {
    promptInputEl.focus();
  }
}

function startPtt() {
  if (pttState.active || (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer())) return;
  ttsStop();
  const seq = ++pttState.sessionSeq;
  const startSid = state.sessionId;
  pttState.cancelled = false;
  pttState.stopRequested = false;
  pttState.lastErrorShown = false;
  pttState.emptyRestarts = 0;
  pttState.baseText = promptInputEl.value;
  pttState.accumulatedText = '';
  pttState.finalText = '';
  const useSpeech = Boolean(SpeechRecognitionCtor) && !prefs.pttRawAudio;

  if (useSpeech) {
    try {
      const rec = new SpeechRecognitionCtor();
      rec.continuous = true;
      rec.interimResults = true;
      rec.lang = navigator.language || 'en-US';
      pttState.active = true;
      pttState.mode = 'speech';
      pttState.recognition = rec;
      setPttVisual(true, currentPttHint('speech', pttState.toggleMode));

      rec.onresult = (ev) => {
        if (seq !== pttState.sessionSeq || pttState.recognition !== rec || state.sessionId !== startSid) return;
        let finals = '';
        let interim = '';
        for (let i = 0; i < ev.results.length; i += 1) {
          const res = ev.results[i];
          const text = (res[0] && res[0].transcript) || '';
          if (res.isFinal) finals += text;
          else interim += text;
        }
        pttState.finalText = (finals + interim).trim();
        if (pttState.finalText) pttState.emptyRestarts = 0;
        const spoken = combinedPttTranscript();
        const preview = pttState.baseText
          ? (spoken ? `${pttState.baseText.trimEnd()} ${spoken}` : pttState.baseText)
          : spoken;
        promptInputEl.value = preview;
      };
      rec.onerror = (ev) => {
        if (seq !== pttState.sessionSeq || pttState.recognition !== rec) return;
        const err = ev && ev.error ? String(ev.error) : 'error';
        if (err === 'aborted') {
          pttState.stopRequested = true;
        } else if (err !== 'no-speech') {
          pttState.stopRequested = true;
          pttState.lastErrorShown = true;
          setPttVisual(false, null, true);
          const pill = $('rs-activity-pill');
          if (pill) {
            pill.textContent = `Mic error: ${err}`;
            pill.hidden = false;
            setTimeout(() => { if (!state.isGenerating && !pttState.active) pill.hidden = true; }, 3000);
          }
        }
      };
      rec.onend = () => {
        if (seq !== pttState.sessionSeq || pttState.recognition !== rec) return;
        if (pttState.active && !pttState.cancelled && !pttState.stopRequested) {
          const hadText = Boolean(pttState.finalText);
          pttState.accumulatedText = combinedPttTranscript();
          pttState.finalText = '';
          pttState.emptyRestarts = hadText ? 0 : (pttState.emptyRestarts + 1);
          if (pttState.emptyRestarts <= 12) {
            try {
              rec.start();
              return;
            } catch {}
          }
        }
        const spoken = combinedPttTranscript();
        const wasCancelled = pttState.cancelled;
        const keepErr = pttState.lastErrorShown;
        pttState.active = false;
        pttState.mode = null;
        pttState.recognition = null;
        pttState.toggleMode = false;
        pttState.stopRequested = false;
        pttState.lastErrorShown = false;
        pttState.emptyRestarts = 0;
        pttState.accumulatedText = '';
        pttState.finalText = '';
        setPttVisual(false, null, keepErr);
        if (wasCancelled) {
          promptInputEl.value = pttState.baseText;
          renderSlashPopup();
          if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
        } else if (state.sessionId === startSid) {
          finalizePttText(spoken);
        }
      };
      rec.start();
      return;
    } catch {
      pttState.active = false;
      pttState.mode = null;
      pttState.recognition = null;
      pttState.toggleMode = false;
      pttState.stopRequested = false;
    }
  }

  if (!hasMediaRecorder) {
    const pill = $('rs-activity-pill');
    if (pill) {
      pill.textContent = 'Microphone API unavailable in this browser';
      pill.hidden = false;
      setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 3200);
    }
    return;
  }

  pttState.active = true;
  pttState.mode = 'media';
  pttState.audioChunks = [];
  pttState.audioBytes = 0;
  setPttVisual(true, currentPttHint('media', pttState.toggleMode));
  navigator.mediaDevices.getUserMedia({ audio: true }).then((stream) => {
    if (seq !== pttState.sessionSeq || !pttState.active || pttState.cancelled) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    pttState.mediaStream = stream;
    try {
      const preferredMime = ['audio/webm;codecs=opus', 'audio/webm', 'audio/mp4', 'audio/ogg']
        .find((m) => MediaRecorder.isTypeSupported && MediaRecorder.isTypeSupported(m)) || '';
      const recorder = preferredMime ? new MediaRecorder(stream, { mimeType: preferredMime }) : new MediaRecorder(stream);
      pttState.mediaRecorder = recorder;
      const handleMediaFailure = (msg) => {
        if (seq !== pttState.sessionSeq) return;
        pttState.sessionSeq += 1;
        resetMediaPttState(stream, true);
        if (typeof showTransientNotice === 'function') showTransientNotice(msg, 3200);
      };
      stream.getTracks().forEach((track) => {
        track.onended = () => {
          if (seq !== pttState.sessionSeq || !pttState.active || pttState.mode !== 'media') return;
          if (recorder.state !== 'inactive') {
            try { recorder.stop(); return; } catch {}
          }
          handleMediaFailure('Microphone disconnected');
        };
      });
      recorder.onerror = () => handleMediaFailure('Mic recording error');
      recorder.ondataavailable = (ev) => {
        if (seq !== pttState.sessionSeq || !ev.data || ev.data.size <= 0) return;
        if (pttState.audioBytes + ev.data.size > MAX_PTT_AUDIO_BYTES) {
          if (!pttState.stopRequested) {
            if (typeof showTransientNotice === 'function') showTransientNotice('Max voice note size (8 MB) reached', 3500);
            stopPtt(false);
          }
          return;
        }
        pttState.audioChunks.push(ev.data);
        pttState.audioBytes += ev.data.size;
      };
      recorder.onstop = () => {
        if (seq !== pttState.sessionSeq) {
          stream.getTracks().forEach((t) => { t.onended = null; try { t.stop(); } catch {} });
          return;
        }
        const chunks = pttState.audioChunks.slice();
        const mime = (recorder.mimeType || preferredMime || 'audio/webm').split(';')[0];
        const wasCancelled = pttState.cancelled;
        resetMediaPttState(stream);
        if (wasCancelled || !chunks.length || state.sessionId !== startSid) return;
        const blob = new Blob(chunks, { type: mime });
        if (blob.size > MAX_PTT_AUDIO_BYTES) return;
        const ext = mime.includes('mp4') ? 'm4a' : (mime.includes('ogg') ? 'ogg' : 'webm');
        const reader = new FileReader();
        reader.onload = () => {
          if (state.sessionId !== startSid) return;
          const b64 = String(reader.result || '').split(',')[1] || '';
          if (!b64) return;
          state.pendingFiles.push({
            kind: 'audio',
            mimeType: mime,
            data: b64,
            name: `voice-note.${ext}`,
            size: blob.size,
          });
          renderPendingAttachments();
          if (prefs.pttAutoSend) $('rs-composer-form').requestSubmit();
        };
        reader.readAsDataURL(blob);
      };
      recorder.start(1000);
    } catch (err) {
      stream.getTracks().forEach((t) => { t.onended = null; try { t.stop(); } catch {} });
      if (pttState.mediaStream === stream) pttState.mediaStream = null;
      pttState.mediaRecorder = null;
      throw err;
    }
  }).catch((err) => {
    if (seq !== pttState.sessionSeq) return;
    resetMediaPttState(null, true);
    const pill = $('rs-activity-pill');
    if (pill) {
      pill.textContent = `Mic denied: ${err && err.message ? err.message : 'permission needed'}`;
      pill.hidden = false;
      setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 3200);
    }
  });
}

function stopPtt(cancel = false) {
  if (!pttState.active) return;
  pttState.cancelled = cancel;
  pttState.stopRequested = true;
  if (pttState.mode === 'speech' && pttState.recognition) {
    const rec = pttState.recognition;
    if (cancel) {
      const baseText = pttState.baseText;
      pttState.sessionSeq += 1;
      pttState.active = false;
      pttState.mode = null;
      pttState.recognition = null;
      pttState.toggleMode = false;
      pttState.stopRequested = false;
      pttState.lastErrorShown = false;
      pttState.emptyRestarts = 0;
      pttState.accumulatedText = '';
      pttState.finalText = '';
      try { rec.abort(); } catch {}
      setPttVisual(false);
      promptInputEl.value = baseText;
      renderSlashPopup();
      if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
      return;
    }
    try { rec.stop(); } catch {}
  } else if (pttState.mode === 'media') {
    if (!cancel && pttState.mediaRecorder && pttState.mediaRecorder.state !== 'inactive') {
      try { pttState.mediaRecorder.stop(); } catch {}
    } else {
      pttState.sessionSeq += 1;
      if (pttState.mediaRecorder && pttState.mediaRecorder.state !== 'inactive') {
        try { pttState.mediaRecorder.stop(); } catch {}
      }
      resetMediaPttState();
    }
  }
}

if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  window.addEventListener('pagehide', () => {
    stopPtt(true);
    ttsStop();
  });
}
