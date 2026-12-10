/** Browser voice capability detection, persisted voice/composer preferences, and Web Speech TTS. */
import { $ } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import type { VoicePrefs } from '@rs/types';

export interface SpeechRecognitionAlternativeLike {
  transcript?: string;
}
export interface SpeechRecognitionResultLike {
  isFinal?: boolean;
  length: number;
  [index: number]: SpeechRecognitionAlternativeLike | undefined;
}
export interface SpeechRecognitionEventLike {
  results: ArrayLike<SpeechRecognitionResultLike>;
}
export interface SpeechRecognitionErrorEventLike {
  error?: string;
}
export interface SpeechRecognitionInstance {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((ev: SpeechRecognitionEventLike) => void) | null;
  onerror: ((ev: SpeechRecognitionErrorEventLike) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}
export type SpeechRecognitionCtor = new () => SpeechRecognitionInstance;
export interface TtsRuntimeState {
  buffer: string;
  inCodeFence: boolean;
  speakingCount: number;
  fenceCarry: string;
}

interface GlobalVoiceApis {
  SpeechRecognition?: SpeechRecognitionCtor;
  webkitSpeechRecognition?: SpeechRecognitionCtor;
}

export function getSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  const g = globalThis as typeof globalThis & GlobalVoiceApis;
  const ctor = g.SpeechRecognition ?? g.webkitSpeechRecognition ?? null;
  return typeof ctor === 'function' ? ctor : null;
}

export function hasSpeechSynthesis(): boolean {
  return 'speechSynthesis' in globalThis && Boolean(globalThis.speechSynthesis) &&
    typeof globalThis.SpeechSynthesisUtterance === 'function';
}

export function hasMediaRecorder(): boolean {
  const md = globalThis.navigator?.mediaDevices;
  return Boolean(
    typeof md?.getUserMedia === 'function' && typeof globalThis.MediaRecorder === 'function',
  );
}

function readStrPref(key: string): string | null {
  try {
    return globalThis.localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function readBoolPref(key: string, fallback: boolean): boolean {
  const v = readStrPref(key);
  return v === '1' || v === 'true' ? true : (v === '0' || v === 'false' ? false : fallback);
}

export function writePref(key: string, val: string | number | boolean): void {
  try {
    globalThis.localStorage.setItem(key, String(val));
  } catch { /* localStorage unavailable */ }
}

export function normalizeAutoArchiveDays(raw: unknown): '0' | '7' | '14' | '30' {
  const s = String(raw ?? '').trim();
  return s === '7' || s === '14' || s === '30' ? s : '0';
}

function createInitialPrefs(): VoicePrefs {
  const rate = parseFloat(readStrPref('rs_pref_tts_rate') || '1.0');
  return {
    busySendMode: readStrPref('rs_pref_busy_send_mode') === 'interrupt' ? 'interrupt' : 'queue',
    autoArchiveDays: normalizeAutoArchiveDays(readStrPref('rs_pref_auto_archive_days')),
    enterToSend: readBoolPref('rs_pref_enter_to_send', true),
    browserNotifications: readBoolPref('rs_pref_browser_notifications', true),
    pttAutoSend: readBoolPref('rs_pref_ptt_auto_send', true),
    voiceReplies: readBoolPref('rs_pref_voice_replies', false),
    conciseMode: readBoolPref('rs_pref_concise_mode', false),
    pttRawAudio: readBoolPref('rs_pref_ptt_raw_audio', !getSpeechRecognitionCtor()),
    ttsVoice: readStrPref('rs_pref_tts_voice') || '',
    ttsRate: Number.isFinite(rate) ? Math.min(1.5, Math.max(0.8, rate)) : 1.0,
  };
}

export const prefs: VoicePrefs = createInitialPrefs();
export function resetPrefsForTest(): void {
  Object.assign(prefs, createInitialPrefs());
}
export const ttsState: TtsRuntimeState = {
  buffer: '',
  inCodeFence: false,
  speakingCount: 0,
  fenceCarry: '',
};
let boundVoiceSynth: SpeechSynthesis | null = null;
function clearTtsBuffer(): void {
  Object.assign(ttsState, { buffer: '', fenceCarry: '', inCodeFence: false });
}
export function resetTtsForTest(): void {
  clearTtsBuffer();
  ttsState.speakingCount = 0;
  boundVoiceSynth = null;
}

export function sanitizeSpeechText(raw: unknown): string {
  return String(raw || '')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/https?:\/\/\S+/g, ' ')
    .replace(/`([^`]{1,48})`/g, '$1')
    .replace(/`[^`]+`/g, ' ')
    .replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '')
    .replace(/[*_~]+/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

export function updateTtsSpeakingUi(): void {
  const stopBtn = $('rs-pref-tts-stop');
  if (stopBtn) stopBtn.hidden = ttsState.speakingCount <= 0;
  if (state.isGenerating || appHooks.isPttActive()) return;
  const pill = $('rs-activity-pill');
  if (!pill) return;
  if (ttsState.speakingCount > 0) {
    pill.innerHTML = '<span class="rs-activity-dot"></span>Speaking…';
    pill.hidden = false;
  } else if (pill.textContent === 'Speaking…') {
    pill.hidden = true;
  }
}

export function ttsSpeakChunk(rawSentence: unknown): void {
  if (!hasSpeechSynthesis() || !prefs.voiceReplies) return;
  const clean = sanitizeSpeechText(rawSentence);
  if (!clean || !/[A-Za-z0-9]/.test(clean)) return;
  try {
    const utt = new globalThis.SpeechSynthesisUtterance(clean);
    utt.rate = prefs.ttsRate;
    if (prefs.ttsVoice) {
      const voices = globalThis.speechSynthesis.getVoices() || [];
      const match = voices.find((v) => v.voiceURI === prefs.ttsVoice || v.name === prefs.ttsVoice);
      if (match) utt.voice = match;
    }
    utt.onstart = () => {
      ttsState.speakingCount += 1;
      updateTtsSpeakingUi();
    };
    const done = () => {
      ttsState.speakingCount = Math.max(0, ttsState.speakingCount - 1);
      updateTtsSpeakingUi();
    };
    utt.onend = done;
    utt.onerror = done;
    globalThis.speechSynthesis.speak(utt);
  } catch { /* ignore speechSynthesis errors */ }
}

export function ttsFeedDelta(delta: unknown): void {
  if (!hasSpeechSynthesis() || !prefs.voiceReplies || !delta) return;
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
  for (let m = re.exec(ttsState.buffer); m !== null; m = re.exec(ttsState.buffer)) {
    const end = m.index + m[0].length;
    const sentence = ttsState.buffer.slice(lastEnd, end);
    if (sentence.trim().length >= 3) {
      ttsSpeakChunk(sentence);
      lastEnd = end;
    }
  }
  if (lastEnd > 0) ttsState.buffer = ttsState.buffer.slice(lastEnd);
  while (ttsState.buffer.length > 8192) {
    const cut = Math.max(
      ttsState.buffer.lastIndexOf('\n', 8192),
      ttsState.buffer.lastIndexOf(' ', 8192),
    );
    const splitAt = cut >= 2048 ? cut + 1 : 8192;
    ttsSpeakChunk(ttsState.buffer.slice(0, splitAt));
    ttsState.buffer = ttsState.buffer.slice(splitAt);
  }
}

export function ttsFlush(): void {
  const rem = hasSpeechSynthesis() && prefs.voiceReplies ? ttsState.buffer.trim() : '';
  clearTtsBuffer();
  if (rem) ttsSpeakChunk(rem);
}

export function ttsStop(): void {
  clearTtsBuffer();
  ttsState.speakingCount = 0;
  try {
    if (hasSpeechSynthesis()) globalThis.speechSynthesis.cancel();
  } catch { /* ignore cancel errors */ }
  updateTtsSpeakingUi();
}

export function populateTtsVoices(): void {
  const sel = $<HTMLSelectElement>('rs-pref-tts-voice');
  if (!sel || !hasSpeechSynthesis()) return;
  const voices = globalThis.speechSynthesis.getVoices() || [];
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

export function bindTtsVoiceList(): void {
  if (!hasSpeechSynthesis()) return;
  const synth = globalThis.speechSynthesis;
  if (boundVoiceSynth === synth) return;
  boundVoiceSynth = synth;
  populateTtsVoices();
  synth.onvoiceschanged = populateTtsVoices;
}

appHooks.ttsStop = ttsStop;
appHooks.ttsFlush = ttsFlush;
appHooks.ttsFeedDelta = ttsFeedDelta;
appHooks.ttsSpeakChunk = ttsSpeakChunk;
appHooks.isBrowserNotificationsEnabled = () => prefs.browserNotifications;
appHooks.isConciseModeEnabled = () => Boolean(prefs.conciseMode);
