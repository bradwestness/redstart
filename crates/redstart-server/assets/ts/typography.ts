/** Device-local chat typography preferences (font family & reading text size). */
import { $ } from '@rs/dom';

export type ChatFontPref = 'sans' | 'serif' | 'mono';
export type ChatSizePref = 'small' | 'medium' | 'large';

export const CHAT_FONT_STORAGE_KEY = 'rs_pref_chat_font';
export const CHAT_SIZE_STORAGE_KEY = 'rs_pref_chat_size';

function readStorage(key: string): string | null {
  try {
    return globalThis.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    globalThis.localStorage.setItem(key, value);
  } catch {
    /* ignore storage failures in restricted browsing modes */
  }
}

export function normalizeChatFontPref(raw: unknown): ChatFontPref {
  const s = String(raw ?? '').trim().toLowerCase();
  return s === 'serif' || s === 'mono' ? s : 'sans';
}

export function normalizeChatSizePref(raw: unknown): ChatSizePref {
  const s = String(raw ?? '').trim().toLowerCase();
  return s === 'small' || s === 'large' ? s : 'medium';
}

export function getStoredChatFontPref(): ChatFontPref {
  return normalizeChatFontPref(readStorage(CHAT_FONT_STORAGE_KEY));
}

export function getStoredChatSizePref(): ChatSizePref {
  return normalizeChatSizePref(readStorage(CHAT_SIZE_STORAGE_KEY));
}

function syncSegGroup(containerId: string, attrName: string, currentValue: string): void {
  $(containerId)?.querySelectorAll<HTMLElement>(`[data-${attrName}]`).forEach((btn) => {
    const active = btn.getAttribute(`data-${attrName}`) === currentValue;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  });
}

export function applyChatFontPref(pref: unknown): ChatFontPref {
  const mode = normalizeChatFontPref(pref);
  if (typeof document !== 'undefined') {
    document.documentElement.setAttribute('data-chat-font', mode);
  }
  syncSegGroup('rs-pref-chat-font', 'chat-font', mode);
  return mode;
}

export function applyChatSizePref(pref: unknown): ChatSizePref {
  const mode = normalizeChatSizePref(pref);
  if (typeof document !== 'undefined') {
    document.documentElement.setAttribute('data-chat-size', mode);
  }
  syncSegGroup('rs-pref-chat-size', 'chat-size', mode);
  return mode;
}

export function setChatFontPref(pref: unknown): ChatFontPref {
  const mode = applyChatFontPref(pref);
  writeStorage(CHAT_FONT_STORAGE_KEY, mode);
  return mode;
}

export function setChatSizePref(pref: unknown): ChatSizePref {
  const mode = applyChatSizePref(pref);
  writeStorage(CHAT_SIZE_STORAGE_KEY, mode);
  return mode;
}

export function syncTypographyPrefsUI(): void {
  applyChatFontPref(getStoredChatFontPref());
  applyChatSizePref(getStoredChatSizePref());
}

export function initTypographyPrefs(): void {
  $('rs-pref-chat-font')?.querySelectorAll<HTMLElement>('[data-chat-font]').forEach((btn) => {
    btn.onclick = () => {
      setChatFontPref(btn.dataset.chatFont);
    };
  });
  $('rs-pref-chat-size')?.querySelectorAll<HTMLElement>('[data-chat-size]').forEach((btn) => {
    btn.onclick = () => {
      setChatSizePref(btn.dataset.chatSize);
    };
  });
  syncTypographyPrefsUI();
}
