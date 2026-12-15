/** In-place inline DOM morphing and token-fade reveal for streaming Markdown text elements. */
import {
  hydrateWorkspaceMedia,
  replaceInnerHtmlPreservingMedia,
  teardownMediaElements,
} from '@rs/workspace_media';

export interface PatchedInlineElement extends HTMLElement {
  _rsPlainHtml?: string;
  _rsHtml?: string;
  _rsHasTokenFades?: boolean;
}

const MAX_ACTIVE_TOKEN_FADE_SPANS = 18;
const STREAM_INLINE_CONTAINER_TAGS = new Set(['STRONG', 'EM', 'DEL', 'CODE']);

export function createTokenFadeSpan(value: string, asHtml = false): HTMLSpanElement {
  const span = document.createElement('span');
  span.className = 'rs-token-fade';
  span.dataset.rsFadeWrap = '1';
  if (asHtml) span.innerHTML = value;
  else span.textContent = value;
  return span;
}

export function collapseOldTokenFadeSpans(el: Element): void {
  if (typeof el.querySelectorAll !== 'function') return;
  const fades = Array.from(el.querySelectorAll<HTMLElement>(':scope > .rs-token-fade'));
  for (let i = 0; i < fades.length - MAX_ACTIVE_TOKEN_FADE_SPANS; i += 1) {
    const node = fades[i];
    if (!node) continue;
    if (node.dataset?.rsFadeWrap !== '1') {
      node.classList?.remove('rs-token-fade');
      continue;
    }
    const prev = node.previousSibling;
    const text = node.textContent || '';
    if (prev && prev.nodeType === 3) {
      prev.nodeValue = `${prev.nodeValue || ''}${text}`;
      node.remove();
    } else {
      node.replaceWith(document.createTextNode(text));
    }
  }
}

function stripTokenFadeClass(className: string): string {
  return className
    .split(/\s+/)
    .filter((token) => token && token !== 'rs-token-fade')
    .join(' ');
}

function canPatchInlineWrapperTail(a: Node | undefined, b: Node | undefined): boolean {
  if (!a || !b || a.nodeType !== 1 || b.nodeType !== 1) return false;
  const aEl = a as PatchedInlineElement;
  const bEl = b as HTMLElement;
  if (aEl.dataset?.rsFadeWrap === '1') return false;
  return (
    aEl.tagName === bEl.tagName &&
    stripTokenFadeClass(aEl.className || '') === stripTokenFadeClass(bEl.className || '') &&
    STREAM_INLINE_CONTAINER_TAGS.has(aEl.tagName)
  );
}

function morphInlineChildrenPreservingPrefix(
  cur: PatchedInlineElement,
  nextEl: PatchedInlineElement,
): boolean {
  if (!cur.childNodes || !nextEl.childNodes || typeof document.createTextNode !== 'function') {
    return false;
  }
  const curNodes = Array.from(cur.childNodes);
  const nextNodes = Array.from(nextEl.childNodes);
  // Count how many leading children are structurally identical (skipping text fade wrappers).
  let prefix = 0;
  while (prefix < curNodes.length && prefix < nextNodes.length) {
    const a = curNodes[prefix];
    const b = nextNodes[prefix];
    if (!a || !b || a.nodeType !== b.nodeType) break;
    if (a.nodeType === 3) {
      if (a.nodeValue !== b.nodeValue) break;
    } else if (a.nodeType === 1) {
      const aEl = a as PatchedInlineElement;
      const bEl = b as HTMLElement;
      if (aEl.dataset?.rsFadeWrap === '1' || (aEl._rsHtml ?? aEl.outerHTML) !== bEl.outerHTML) {
        break;
      }
    } else {
      break;
    }
    prefix += 1;
  }

  // If the first diverging child is a trailing inline formatting wrapper (e.g. an optimistically
  // auto-closed <strong>, <em>, <del>, or <code>), patch it recursively in place so previously
  // revealed words inside the wrapper stay rock-solid and only the newly streamed words fade in.
  if (
    prefix < curNodes.length &&
    prefix < nextNodes.length &&
    canPatchInlineWrapperTail(curNodes[prefix], nextNodes[prefix])
  ) {
    const curTail = curNodes[prefix] as PatchedInlineElement;
    const nextTail = nextNodes[prefix] as PatchedInlineElement;
    patchStreamingInlineElement(curTail, nextTail, true);
    prefix += 1;
  }

  if (prefix === 0) return false;
  while (cur.childNodes.length > prefix) {
    const tail = cur.lastChild;
    if (!tail) break;
    if (tail.nodeType === 1) teardownMediaElements(tail as HTMLElement);
    tail.remove();
  }
  for (let i = prefix; i < nextNodes.length; i += 1) {
    const node = nextNodes[i];
    if (!node) continue;
    const cloned = node.cloneNode(true);
    if (cloned.nodeType === 3 && cloned.nodeValue) {
      cur.appendChild(createTokenFadeSpan(cloned.nodeValue));
    } else if (cloned.nodeType === 1) {
      const clonedEl = cloned as PatchedInlineElement;
      clonedEl._rsHtml = clonedEl.outerHTML;
      clonedEl.classList?.add('rs-token-fade');
      cur.appendChild(clonedEl);
      hydrateWorkspaceMedia(clonedEl);
    } else {
      cur.appendChild(cloned);
    }
  }
  return true;
}

export function patchStreamingInlineElement(
  cur: PatchedInlineElement,
  nextEl: PatchedInlineElement,
  isStreaming: boolean,
): void {
  const nextInner = nextEl.innerHTML;
  const prevInner = cur._rsPlainHtml != null ? cur._rsPlainHtml : cur.innerHTML;
  if (prevInner === nextInner) {
    if (!isStreaming && cur._rsHasTokenFades) {
      replaceInnerHtmlPreservingMedia(cur as HTMLElement, nextInner);
      cur._rsHasTokenFades = false;
    }
    return;
  }
  let patchedInPlace = false;
  if (isStreaming && nextInner.startsWith(prevInner) && nextInner.length > prevInner.length) {
    const tailHtml = nextInner.slice(prevInner.length);
    if (tailHtml && !/[<>]/.test(tailHtml) && !/&[^;\s]*$/.test(prevInner.slice(-16))) {
      cur.appendChild(createTokenFadeSpan(tailHtml, true));
      patchedInPlace = true;
    }
  }
  if (!patchedInPlace && isStreaming) {
    patchedInPlace = morphInlineChildrenPreservingPrefix(cur, nextEl);
  }
  if (patchedInPlace) {
    collapseOldTokenFadeSpans(cur);
    cur._rsPlainHtml = nextInner;
    cur._rsHtml = nextEl.outerHTML;
    cur._rsHasTokenFades = true;
    return;
  }
  const prevTextLen = (cur.textContent || '').length;
  replaceInnerHtmlPreservingMedia(cur as HTMLElement, nextInner);
  cur._rsPlainHtml = nextInner;
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = false;
  if (!isStreaming) return;
  const last = cur.lastChild;
  const added = (cur.textContent || '').length - prevTextLen;
  if (last && last.nodeType === 3 && added > 0 && last.nodeValue) {
    const val = last.nodeValue;
    const cut = Math.max(0, val.length - added);
    const before = val.slice(0, cut);
    const fresh = val.slice(cut);
    if (fresh) {
      if (before) last.nodeValue = before;
      else last.remove();
      cur.appendChild(createTokenFadeSpan(fresh));
      cur._rsHasTokenFades = true;
    }
  }
}
