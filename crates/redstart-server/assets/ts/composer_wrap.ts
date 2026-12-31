/** Composer prompt-history navigation and soft-wrap visual caret edge measurement. */
import { syncComposerMarkdownOverlay } from '@rs/composer_markdown';
import { editQueuedPrompt, getSessionQueue } from '@rs/queue';
import { appHooks, state } from '@rs/state';

export interface ComposerHistoryNavState {
  sessionId: string | null;
  idx: number;
  savedDraft: string;
  lastRecalledPos: number;
}

export const composerHistoryNav: ComposerHistoryNavState = {
  sessionId: null,
  idx: -1,
  savedDraft: '',
  lastRecalledPos: -1,
};

const MIRROR_STYLE_PROPS = [
  'font',
  'fontFamily',
  'fontSize',
  'fontWeight',
  'letterSpacing',
  'lineHeight',
  'paddingTop',
  'paddingRight',
  'paddingBottom',
  'paddingLeft',
] as const;

let composerWrapMirror: HTMLDivElement | null = null;

export function resetComposerWrapMirrorForTest(): void {
  if (composerWrapMirror) {
    if (typeof composerWrapMirror.remove === 'function') composerWrapMirror.remove();
    composerWrapMirror = null;
  }
}

export function resetComposerHistoryNav(): void {
  composerHistoryNav.sessionId = null;
  composerHistoryNav.idx = -1;
  composerHistoryNav.savedDraft = '';
  composerHistoryNav.lastRecalledPos = -1;
}

export function getSessionPromptHistory(): string[] {
  const out: string[] = [];
  for (const it of state.items || []) {
    if (it && it.type === 'user' && typeof it.body === 'string' && it.body.trim()) {
      out.push(it.body);
    }
  }
  return out;
}

export function composerCharRangeBounds(text: string, idx: number): [number, number] {
  let start = Math.max(0, Math.min(text.length - 1, idx));
  const code = text.charCodeAt(start);
  if (code >= 0xdc00 && code <= 0xdfff && start > 0) {
    const prev = text.charCodeAt(start - 1);
    if (prev >= 0xd800 && prev <= 0xdbff) start -= 1;
  }
  const lead = text.charCodeAt(start);
  const end = lead >= 0xd800 && lead <= 0xdbff && start + 1 < text.length ? start + 2 : start + 1;
  return [start, end];
}

export function measureComposerCharTop(
  range: Range,
  textNode: Text,
  text: string,
  idx: number,
): number | null {
  const [start, end] = composerCharRangeBounds(text, idx);
  range.setStart(textNode, start);
  range.setEnd(textNode, end);
  const rects = typeof range.getClientRects === 'function' ? range.getClientRects() : null;
  if (rects && rects.length > 0 && rects[0]) return rects[0].top;
  if (typeof range.getBoundingClientRect === 'function') {
    const r = range.getBoundingClientRect();
    if (r && (r.height > 0 || r.width > 0)) return r.top;
  }
  return null;
}

export function measureComposerCaretEdge(
  input: HTMLTextAreaElement,
  pos: number,
  edge: 'first' | 'last',
): boolean | null {
  if (
    typeof document === 'undefined' ||
    typeof globalThis.getComputedStyle !== 'function' ||
    typeof document.createRange !== 'function'
  ) {
    return null;
  }
  const text = input.value;
  const width = input.clientWidth;
  if (!text || !width || width <= 0) return null;
  if (!composerWrapMirror) {
    composerWrapMirror = document.createElement('div');
    composerWrapMirror.setAttribute('aria-hidden', 'true');
    composerWrapMirror.style.cssText =
      'position:fixed;top:-9999px;left:-9999px;visibility:hidden;pointer-events:none;white-space:pre-wrap;word-wrap:break-word;overflow-wrap:break-word;box-sizing:border-box;overflow:hidden;';
    document.body.appendChild(composerWrapMirror);
  }
  const cs = globalThis.getComputedStyle(input);
  const mirror = composerWrapMirror;
  mirror.style.width = `${width}px`;
  for (const prop of MIRROR_STYLE_PROPS) {
    mirror.style[prop] = cs[prop];
  }
  mirror.style.tabSize = cs.tabSize || '';
  mirror.textContent = '';
  const textNode = document.createTextNode(text);
  mirror.appendChild(textNode);
  const range = document.createRange();
  const caretIdx = pos < text.length && text[pos] !== '\n' ? pos : Math.max(0, pos - 1);
  let caretTop = measureComposerCharTop(range, textNode, text, caretIdx);
  if (caretTop === null && caretIdx > 0) {
    caretTop = measureComposerCharTop(range, textNode, text, caretIdx - 1);
  }
  const edgeIdx = edge === 'first' ? 0 : text.length - 1;
  const edgeTop = measureComposerCharTop(range, textNode, text, edgeIdx);
  mirror.textContent = '';
  if (caretTop === null || edgeTop === null) return null;
  return Math.abs(caretTop - edgeTop) <= 2;
}

export function isCursorOnFirstLine(input: HTMLTextAreaElement): boolean {
  const pos = input.selectionStart ?? 0;
  if (input.selectionEnd !== pos) return false;
  if (pos === 0) return true;
  if (input.value.slice(0, pos).includes('\n')) return false;
  const visual = measureComposerCaretEdge(input, pos, 'first');
  return visual === null ? true : visual;
}

export function isCursorOnLastLine(input: HTMLTextAreaElement): boolean {
  const pos = input.selectionStart ?? input.value.length;
  if (input.selectionEnd !== pos) return false;
  if (pos === input.value.length) return true;
  if (input.value.slice(pos).includes('\n')) return false;
  const visual = measureComposerCaretEdge(input, pos, 'last');
  return visual === null ? true : visual;
}

export function setComposerTextAtEnd(input: HTMLTextAreaElement, text: string): void {
  input.value = text;
  const end = text.length;
  try {
    input.setSelectionRange(end, end);
  } catch {
    /* ignore selection errors */
  }
  composerHistoryNav.lastRecalledPos = composerHistoryNav.idx !== -1 ? end : -1;
  syncComposerMarkdownOverlay(input);
  appHooks.syncComposerActionButton();
}

export function isUnmovedAfterHistoryRecall(input: HTMLTextAreaElement): boolean {
  return (
    composerHistoryNav.idx !== -1 &&
    composerHistoryNav.lastRecalledPos >= 0 &&
    input.selectionStart === composerHistoryNav.lastRecalledPos &&
    input.selectionEnd === composerHistoryNav.lastRecalledPos
  );
}

export function handleComposerArrowKey(
  ev: KeyboardEvent,
  input: HTMLTextAreaElement | null | undefined,
): boolean {
  if (!input || ev.isComposing || ev.ctrlKey || ev.metaKey || ev.altKey || ev.shiftKey) {
    return false;
  }
  if (composerHistoryNav.sessionId !== state.sessionId) resetComposerHistoryNav();

  if (
    ev.key === 'ArrowUp' &&
    (isUnmovedAfterHistoryRecall(input) || isCursorOnFirstLine(input))
  ) {
    const q = getSessionQueue(state.sessionId);
    const lastQueued = q[q.length - 1];
    if (composerHistoryNav.idx === -1 && !input.value.trim() && lastQueued) {
      ev.preventDefault();
      void editQueuedPrompt(state.sessionId, lastQueued.id);
      return true;
    }
    const history = getSessionPromptHistory();
    if (!history.length) return false;
    ev.preventDefault();
    if (composerHistoryNav.idx === -1) {
      composerHistoryNav.sessionId = state.sessionId;
      composerHistoryNav.savedDraft = input.value;
      composerHistoryNav.idx = history.length - 1;
    } else if (composerHistoryNav.idx > 0) {
      composerHistoryNav.idx -= 1;
    }
    const recalled = history[composerHistoryNav.idx];
    if (recalled !== undefined) setComposerTextAtEnd(input, recalled);
    return true;
  }

  if (
    ev.key === 'ArrowDown' &&
    composerHistoryNav.idx !== -1 &&
    (isUnmovedAfterHistoryRecall(input) || isCursorOnLastLine(input))
  ) {
    ev.preventDefault();
    const history = getSessionPromptHistory();
    composerHistoryNav.idx += 1;
    if (composerHistoryNav.idx >= history.length) {
      const draft = composerHistoryNav.savedDraft;
      resetComposerHistoryNav();
      setComposerTextAtEnd(input, draft);
    } else {
      const recalled = history[composerHistoryNav.idx];
      if (recalled !== undefined) setComposerTextAtEnd(input, recalled);
    }
    return true;
  }

  if (ev.key === 'Escape' && composerHistoryNav.idx !== -1) {
    ev.preventDefault();
    const draft = composerHistoryNav.savedDraft;
    resetComposerHistoryNav();
    setComposerTextAtEnd(input, draft);
    return true;
  }

  return false;
}
