import { assertStrictEqual } from './assert.ts';
import { withBrowserEnv } from './test_env.ts';
import {
  applyChatFontPref,
  applyChatSizePref,
  CHAT_FONT_STORAGE_KEY,
  CHAT_SIZE_STORAGE_KEY,
  getStoredChatFontPref,
  getStoredChatSizePref,
  initTypographyPrefs,
  normalizeChatFontPref,
  normalizeChatSizePref,
  setChatFontPref,
  setChatSizePref,
} from '@rs/typography';

interface MockButton {
  dataset: Record<string, string>;
  attrs: Record<string, string>;
  classes: Set<string>;
  onclick: (() => void) | null;
  getAttribute(name: string): string | null;
  setAttribute(name: string, value: string): void;
  classList: {
    toggle(name: string, force?: boolean): boolean;
  };
}

function makeButton(attrName: string, datasetKey: string, value: string): MockButton {
  const attrs: Record<string, string> = { [attrName]: value };
  const classes = new Set<string>();
  return {
    dataset: { [datasetKey]: value },
    attrs,
    classes,
    onclick: null,
    getAttribute(name: string) {
      return Object.prototype.hasOwnProperty.call(attrs, name) ? (attrs[name] ?? null) : null;
    },
    setAttribute(name: string, val: string) {
      attrs[name] = val;
    },
    classList: {
      toggle(name: string, force?: boolean) {
        if (force === undefined) {
          if (classes.has(name)) {
            classes.delete(name);
            return false;
          }
          classes.add(name);
          return true;
        }
        if (force) classes.add(name);
        else classes.delete(name);
        return force;
      },
    },
  };
}

Deno.test('normalizeChatFontPref and normalizeChatSizePref default cleanly', () => {
  assertStrictEqual(normalizeChatFontPref('serif'), 'serif');
  assertStrictEqual(normalizeChatFontPref(' MONO '), 'mono');
  assertStrictEqual(normalizeChatFontPref('sans'), 'sans');
  assertStrictEqual(normalizeChatFontPref('comic-sans'), 'serif');
  assertStrictEqual(normalizeChatFontPref(null), 'serif');

  assertStrictEqual(normalizeChatSizePref('small'), 'small');
  assertStrictEqual(normalizeChatSizePref(' LARGE '), 'large');
  assertStrictEqual(normalizeChatSizePref('medium'), 'medium');
  assertStrictEqual(normalizeChatSizePref('huge'), 'medium');
  assertStrictEqual(normalizeChatSizePref(undefined), 'medium');
});

Deno.test('initTypographyPrefs binds segmented controls, persists to localStorage, and sets data attrs', async () => {
  const store = new Map<string, string>();
  const rootAttrs = new Map<string, string>();
  const fontBtns = [
    makeButton('data-chat-font', 'chatFont', 'sans'),
    makeButton('data-chat-font', 'chatFont', 'serif'),
    makeButton('data-chat-font', 'chatFont', 'mono'),
  ];
  const sizeBtns = [
    makeButton('data-chat-size', 'chatSize', 'small'),
    makeButton('data-chat-size', 'chatSize', 'medium'),
    makeButton('data-chat-size', 'chatSize', 'large'),
  ];
  const containers: Record<string, { querySelectorAll: (sel: string) => MockButton[] }> = {
    'rs-pref-chat-font': { querySelectorAll: () => fontBtns },
    'rs-pref-chat-size': { querySelectorAll: () => sizeBtns },
  };

  await withBrowserEnv(
    {
      localStorage: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => {
          store.set(k, v);
        },
        removeItem: (k: string) => {
          store.delete(k);
        },
      },
      document: {
        documentElement: {
          setAttribute: (k: string, v: string) => rootAttrs.set(k, v),
          getAttribute: (k: string) => rootAttrs.get(k) ?? null,
        },
        getElementById: (id: string) => containers[id] ?? null,
      },
    },
    () => {
      initTypographyPrefs();
      assertStrictEqual(rootAttrs.get('data-chat-font'), 'serif');
      assertStrictEqual(rootAttrs.get('data-chat-size'), 'medium');
      assertStrictEqual(fontBtns[1]?.classes.has('active'), true);
      assertStrictEqual(fontBtns[0]?.getAttribute('aria-pressed'), 'false');
      assertStrictEqual(sizeBtns[1]?.classes.has('active'), true);

      // Click Sans and Large
      fontBtns[0]?.onclick?.();
      sizeBtns[2]?.onclick?.();
      assertStrictEqual(store.get(CHAT_FONT_STORAGE_KEY), 'sans');
      assertStrictEqual(store.get(CHAT_SIZE_STORAGE_KEY), 'large');
      assertStrictEqual(rootAttrs.get('data-chat-font'), 'sans');
      assertStrictEqual(rootAttrs.get('data-chat-size'), 'large');
      assertStrictEqual(fontBtns[0]?.classes.has('active'), true);
      assertStrictEqual(fontBtns[0]?.getAttribute('aria-pressed'), 'true');
      assertStrictEqual(fontBtns[1]?.classes.has('active'), false);
      assertStrictEqual(sizeBtns[2]?.classes.has('active'), true);
      assertStrictEqual(getStoredChatFontPref(), 'sans');
      assertStrictEqual(getStoredChatSizePref(), 'large');

      // Direct setters & invalid values normalize cleanly
      assertStrictEqual(setChatFontPref('mono'), 'mono');
      assertStrictEqual(setChatSizePref('small'), 'small');
      assertStrictEqual(applyChatFontPref('unknown'), 'serif');
      assertStrictEqual(applyChatSizePref('unknown'), 'medium');
    },
  );
});
