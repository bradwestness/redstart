/** Push-to-Talk state machine (Web SpeechRecognition + MediaRecorder fallback). */
import { $, escapeHtml, getErrorMessage } from '@rs/dom';
import { renderSlashPopup } from '@rs/mentions';
import { appHooks, showTransientNotice, state } from '@rs/state';
import {
  getSpeechRecognitionCtor,
  hasMediaRecorder,
  prefs,
  type SpeechRecognitionInstance,
  ttsStop,
} from '@rs/tts';

export const MAX_PTT_AUDIO_BYTES = 8 * 1024 * 1024;
export type PttMode = 'speech' | 'media' | null;

export interface PttRuntimeState {
  active: boolean;
  mode: PttMode;
  sessionSeq: number;
  downAt: number;
  toggleMode: boolean;
  stopRequested: boolean;
  ignoreNextUp: boolean;
  suppressNextClick: boolean;
  lastErrorShown: boolean;
  emptyRestarts: number;
  recognition: SpeechRecognitionInstance | null;
  mediaRecorder: MediaRecorder | null;
  mediaStream: MediaStream | null;
  audioChunks: Blob[];
  audioBytes: number;
  baseText: string;
  accumulatedText: string;
  finalText: string;
  cancelled: boolean;
}

function createInitialPttState(): PttRuntimeState {
  return {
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
}

export const pttState: PttRuntimeState = createInitialPttState();
let boundPagehideFn: typeof globalThis.addEventListener | null = null;

export function resetPttForTest(): void {
  Object.assign(pttState, createInitialPttState());
  boundPagehideFn = null;
}

const getPromptInput = (): HTMLTextAreaElement | null => $<HTMLTextAreaElement>('rs-prompt-input');
const setPromptValue = (value: string): HTMLTextAreaElement | null => {
  const inp = getPromptInput();
  if (inp) inp.value = value;
  return inp;
};
const formatPttPreview = (spoken: string): string =>
  pttState.baseText
    ? (spoken ? `${pttState.baseText.trimEnd()} ${spoken}` : pttState.baseText)
    : spoken;
const restoreCancelledPrompt = (baseText: string): void => {
  setPromptValue(baseText);
  renderSlashPopup();
  appHooks.syncComposerActionButton();
};
const requestComposerSubmit = (): void => {
  const form = $<HTMLFormElement>('rs-composer-form');
  if (form && typeof form.requestSubmit === 'function') form.requestSubmit();
};
const runQuietly = (fn: () => void): void => {
  try {
    fn();
  } catch { /* ignore media/speech teardown errors */ }
};
const stopStreamTracks = (stream: MediaStream | null): void => {
  stream?.getTracks().forEach((t) => {
    t.onended = null;
    runQuietly(() => t.stop());
  });
};
function clearSpeechPttRuntime(): void {
  pttState.active = pttState.toggleMode = pttState.stopRequested = false;
  pttState.lastErrorShown = false;
  pttState.mode = pttState.recognition = null;
  pttState.emptyRestarts = 0;
  pttState.accumulatedText = pttState.finalText = '';
}

export function resetMediaPttState(
  streamToStop: MediaStream | null = null,
  keepErrorPill = false,
): void {
  stopStreamTracks(streamToStop || pttState.mediaStream);
  pttState.active = pttState.toggleMode = pttState.stopRequested = false;
  pttState.mode = pttState.mediaRecorder = pttState.mediaStream = null;
  pttState.audioChunks = [];
  pttState.audioBytes = 0;
  setPttVisual(false, null, keepErrorPill);
}

export function currentPttHint(mode: PttMode, latched: boolean): string {
  const prefix = mode === 'media' ? 'Recording audio…' : 'Listening…';
  return latched ? `${prefix} tap to send` : `${prefix} release to send`;
}

export function combinedPttTranscript(): string {
  return [pttState.accumulatedText, pttState.finalText]
    .map((s) => (s || '').trim())
    .filter(Boolean)
    .join(' ');
}

export function setPttVisual(
  active: boolean,
  label: string | null = null,
  keepErrorPill = false,
): void {
  if (active) appHooks.hideActiveNudge();
  else if (!state.isGenerating) appHooks.evaluateNudgesSoon(900);
  appHooks.syncComposerActionButton();
  const pill = $('rs-activity-pill');
  if (active && pill) {
    pill.innerHTML = `<span class="rs-activity-dot"></span>${escapeHtml(label || 'Listening…')}`;
    pill.hidden = false;
  } else if (!active && pill && !state.isGenerating && !keepErrorPill) {
    pill.hidden = true;
  }
}

export function finalizePttText(spoken: string): void {
  const clean = (spoken || '').trim();
  const promptInputEl = setPromptValue(formatPttPreview(clean));
  renderSlashPopup();
  appHooks.syncComposerActionButton();
  if (clean && prefs.pttAutoSend) requestComposerSubmit();
  else promptInputEl?.focus();
}

function showTemporaryMicPill(text: string, ms: number, checkPttActive: boolean): void {
  const pill = $('rs-activity-pill');
  if (!pill) return;
  pill.textContent = text;
  pill.hidden = false;
  setTimeout(() => {
    if (!state.isGenerating && (!checkPttActive || !pttState.active)) pill.hidden = true;
  }, ms);
}

function attachVoiceNoteBlob(chunks: Blob[], mime: string, startSid: string | null): void {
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
    appHooks.renderPendingAttachments();
    if (prefs.pttAutoSend) requestComposerSubmit();
  };
  reader.readAsDataURL(blob);
}

function startMediaPtt(seq: number, startSid: string | null): void {
  pttState.active = true;
  pttState.mode = 'media';
  pttState.audioChunks = [];
  pttState.audioBytes = 0;
  setPttVisual(true, currentPttHint('media', pttState.toggleMode));
  globalThis.navigator.mediaDevices.getUserMedia({ audio: true }).then((stream) => {
    if (seq !== pttState.sessionSeq || !pttState.active || pttState.cancelled) {
      stopStreamTracks(stream);
      return;
    }
    pttState.mediaStream = stream;
    try {
      const Rec = globalThis.MediaRecorder;
      const preferredMime = ['audio/webm;codecs=opus', 'audio/webm', 'audio/mp4', 'audio/ogg']
        .find((m) => typeof Rec.isTypeSupported === 'function' && Rec.isTypeSupported(m)) || '';
      const recorder = preferredMime
        ? new Rec(stream, { mimeType: preferredMime })
        : new Rec(stream);
      pttState.mediaRecorder = recorder;
      const handleMediaFailure = (msg: string) => {
        if (seq !== pttState.sessionSeq) return;
        pttState.sessionSeq += 1;
        resetMediaPttState(stream, true);
        showTransientNotice(msg, 3200);
      };
      stream.getTracks().forEach((track) => {
        track.onended = () => {
          if (seq !== pttState.sessionSeq || !pttState.active || pttState.mode !== 'media') return;
          if (recorder.state !== 'inactive') {
            try {
              recorder.stop();
              return;
            } catch { /* fall through */ }
          }
          handleMediaFailure('Microphone disconnected');
        };
      });
      recorder.onerror = () => handleMediaFailure('Mic recording error');
      recorder.ondataavailable = (ev: BlobEvent) => {
        if (seq !== pttState.sessionSeq || !ev.data || ev.data.size <= 0) return;
        if (pttState.audioBytes + ev.data.size > MAX_PTT_AUDIO_BYTES) {
          if (!pttState.stopRequested) {
            showTransientNotice('Max voice note size (8 MB) reached', 3500);
            stopPtt(false);
          }
          return;
        }
        pttState.audioChunks.push(ev.data);
        pttState.audioBytes += ev.data.size;
      };
      recorder.onstop = () => {
        if (seq !== pttState.sessionSeq) return stopStreamTracks(stream);
        const chunks = pttState.audioChunks.slice();
        const mime = (recorder.mimeType || preferredMime || 'audio/webm').split(';')[0] ||
          'audio/webm';
        const wasCancelled = pttState.cancelled;
        resetMediaPttState(stream);
        if (!wasCancelled && chunks.length && state.sessionId === startSid) {
          attachVoiceNoteBlob(chunks, mime, startSid);
        }
      };
      recorder.start(1000);
    } catch (err) {
      stopStreamTracks(stream);
      if (pttState.mediaStream === stream) pttState.mediaStream = null;
      pttState.mediaRecorder = null;
      throw err;
    }
  }).catch((err: unknown) => {
    if (seq !== pttState.sessionSeq) return;
    resetMediaPttState(null, true);
    showTemporaryMicPill(`Mic denied: ${getErrorMessage(err, 'permission needed')}`, 3200, false);
  });
}

export function startPtt(): void {
  if (pttState.active || appHooks.isHardIncompatibleServer()) return;
  appHooks.hideActiveNudge();
  ttsStop();
  const seq = ++pttState.sessionSeq;
  const startSid = state.sessionId;
  pttState.cancelled = pttState.stopRequested = pttState.lastErrorShown = false;
  pttState.emptyRestarts = 0;
  pttState.baseText = getPromptInput()?.value ?? '';
  pttState.accumulatedText = pttState.finalText = '';
  const SpeechRecCtor = getSpeechRecognitionCtor();

  if (SpeechRecCtor && !prefs.pttRawAudio) {
    try {
      const rec = new SpeechRecCtor();
      rec.continuous = rec.interimResults = true;
      rec.lang = globalThis.navigator?.language || 'en-US';
      pttState.active = true;
      pttState.mode = 'speech';
      pttState.recognition = rec;
      setPttVisual(true, currentPttHint('speech', pttState.toggleMode));

      rec.onresult = (ev) => {
        if (seq !== pttState.sessionSeq || pttState.recognition !== rec) return;
        if (state.sessionId !== startSid) return;
        let finals = '';
        let interim = '';
        for (let i = 0; i < ev.results.length; i += 1) {
          const res = ev.results[i];
          if (!res) continue;
          const text = res[0]?.transcript || '';
          if (res.isFinal) finals += text;
          else interim += text;
        }
        pttState.finalText = (finals + interim).trim();
        if (pttState.finalText) pttState.emptyRestarts = 0;
        setPromptValue(formatPttPreview(combinedPttTranscript()));
      };
      rec.onerror = (ev) => {
        if (seq !== pttState.sessionSeq || pttState.recognition !== rec) return;
        const err = ev?.error ? String(ev.error) : 'error';
        if (err === 'aborted') pttState.stopRequested = true;
        else if (err !== 'no-speech') {
          pttState.stopRequested = pttState.lastErrorShown = true;
          setPttVisual(false, null, true);
          showTemporaryMicPill(`Mic error: ${err}`, 3000, true);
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
            } catch { /* fall through */ }
          }
        }
        const spoken = combinedPttTranscript();
        const wasCancelled = pttState.cancelled;
        const keepErr = pttState.lastErrorShown;
        clearSpeechPttRuntime();
        setPttVisual(false, null, keepErr);
        if (wasCancelled) restoreCancelledPrompt(pttState.baseText);
        else if (state.sessionId === startSid) finalizePttText(spoken);
      };
      rec.start();
      return;
    } catch {
      clearSpeechPttRuntime();
    }
  }
  if (!hasMediaRecorder()) {
    return showTemporaryMicPill('Microphone API unavailable in this browser', 3200, false);
  }
  startMediaPtt(seq, startSid);
}

export function stopPtt(cancel = false): void {
  if (!pttState.active) return;
  pttState.cancelled = cancel;
  pttState.stopRequested = true;
  if (pttState.mode === 'speech' && pttState.recognition) {
    const rec = pttState.recognition;
    if (!cancel) return runQuietly(() => rec.stop());
    const baseText = pttState.baseText;
    pttState.sessionSeq += 1;
    clearSpeechPttRuntime();
    runQuietly(() => rec.abort());
    setPttVisual(false);
    restoreCancelledPrompt(baseText);
  } else if (pttState.mode === 'media') {
    const recorder = pttState.mediaRecorder;
    if (!cancel && recorder && recorder.state !== 'inactive') runQuietly(() => recorder.stop());
    else {
      pttState.sessionSeq += 1;
      if (recorder && recorder.state !== 'inactive') runQuietly(() => recorder.stop());
      resetMediaPttState();
    }
  }
}

export function bindVoicePagehide(): void {
  if (typeof globalThis.addEventListener !== 'function') return;
  if (boundPagehideFn === globalThis.addEventListener) return;
  boundPagehideFn = globalThis.addEventListener;
  globalThis.addEventListener('pagehide', () => {
    stopPtt(true);
    ttsStop();
  });
}

appHooks.stopPtt = (opts) => stopPtt(Boolean(opts?.cancel));
appHooks.isPttActive = () => pttState.active;
