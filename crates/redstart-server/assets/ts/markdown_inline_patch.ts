/** In-place inline DOM morphing, media/image preservation, and token-fade reveal for streaming Markdown. */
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

interface HydratedImageElement extends HTMLImageElement {
  _rsImgHydrated?: boolean;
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

function hydrateSingleMarkdownImage(img: HydratedImageElement, eager: boolean): void {
  if (img.classList?.contains('rs-ws-media-img')) return;
  try {
    img.decoding = 'async';
    if (eager) img.loading = 'eager';
  } catch {
    /* ignore read-only properties in mock DOM */
  }
  const parent = img.parentElement;
  const standaloneP = parent && parent.tagName === 'P' && parent.childNodes?.length === 1 &&
    parent.firstElementChild === img;
  const standaloneLinkedP = parent && parent.tagName === 'A' && parent.childNodes?.length === 1 &&
    parent.parentElement?.tagName === 'P' &&
    parent.parentElement.childNodes?.length === 1 &&
    parent.parentElement.firstElementChild === parent;
  if (standaloneP || standaloneLinkedP) {
    img.classList?.add('rs-md-img-standalone');
  }
  if (img._rsImgHydrated) return;
  img._rsImgHydrated = true;
  if (img.complete) {
    img.classList?.remove('rs-img-pending');
    return;
  }
  img.classList?.add('rs-img-pending');
  if (typeof img.addEventListener !== 'function') return;
  img.addEventListener(
    'load',
    () => {
      img.classList?.remove('rs-img-pending');
      img.classList?.add('rs-img-reveal');
      img.addEventListener('animationend', () => img.classList?.remove('rs-img-reveal'), {
        once: true,
      });
    },
    { once: true },
  );
  img.addEventListener(
    'error',
    () => {
      img.classList?.remove('rs-img-pending');
      img.classList?.remove('rs-img-reveal');
    },
    { once: true },
  );
}

/** Hydrates plain Markdown `<img>` nodes for eager streaming fetch, placeholder stability, and fade-in. */
export function hydrateMarkdownImages(root: Element | null | undefined, eager = false): void {
  if (!root) return;
  if (root.tagName === 'IMG') {
    hydrateSingleMarkdownImage(root as HydratedImageElement, eager);
    return;
  }
  if (typeof root.querySelectorAll !== 'function') return;
  root.querySelectorAll<HydratedImageElement>('img').forEach((img) => {
    hydrateSingleMarkdownImage(img, eager);
  });
}

/** Replaces `el.innerHTML` while preserving both workspace media cards and plain `<img>` elements by `src`. */
export function replaceInnerHtmlPreservingInlineMedia(
  el: Element | null | undefined,
  nextInner: string,
  eager = false,
): void {
  if (!el) return;
  const preservedImgs = new Map<string, HydratedImageElement[]>();
  if (typeof el.querySelectorAll === 'function') {
    el.querySelectorAll<HydratedImageElement>('img').forEach((img) => {
      if (img.classList?.contains('rs-ws-media-img')) return;
      const src = img.getAttribute?.('src') || img.src || '';
      if (!src) return;
      const bucket = preservedImgs.get(src);
      if (bucket) bucket.push(img);
      else preservedImgs.set(src, [img]);
    });
  }
  replaceInnerHtmlPreservingMedia(el, nextInner);
  if (preservedImgs.size > 0 && typeof el.querySelectorAll === 'function') {
    el.querySelectorAll<HydratedImageElement>('img').forEach((nextImg) => {
      if (nextImg.classList?.contains('rs-ws-media-img')) return;
      const src = nextImg.getAttribute?.('src') || nextImg.src || '';
      const bucket = src ? preservedImgs.get(src) : undefined;
      if (bucket && bucket.length > 0 && typeof nextImg.replaceWith === 'function') {
        const reuse = bucket.shift();
        if (reuse) nextImg.replaceWith(reuse);
      }
    });
  }
  hydrateMarkdownImages(el, eager);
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

/**
 * Unwraps streaming `.rs-token-fade` wrappers and strips fade classes in place so finalizing a
 * paragraph/list/cell never tears down live child `<img>` or media nodes.
 */
export function unwrapTokenFadeSpansInPlace(el: Element): boolean {
  if (
    !el.childNodes || el.childNodes.length === 0 || typeof document.createTextNode !== 'function'
  ) {
    return false;
  }
  const children = Array.from(el.childNodes);
  for (const child of children) {
    if (child.nodeType !== 1) continue;
    const childEl = child as PatchedInlineElement;
    if (childEl.dataset?.rsFadeWrap === '1') {
      const prev = childEl.previousSibling;
      const text = childEl.textContent || '';
      if (prev && prev.nodeType === 3) {
        prev.nodeValue = `${prev.nodeValue || ''}${text}`;
        childEl.remove();
      } else if (typeof childEl.replaceWith === 'function') {
        childEl.replaceWith(document.createTextNode(text));
      } else {
        return false;
      }
    } else {
      childEl.classList?.remove('rs-token-fade');
      if (childEl.childNodes && childEl.childNodes.length > 0) {
        unwrapTokenFadeSpansInPlace(childEl);
      }
      childEl._rsHasTokenFades = false;
    }
  }
  return true;
}

function stripTokenFadeClass(className: string): string {
  return className
    .split(/\s+/)
    .filter((token) => token && token !== 'rs-token-fade')
    .join(' ');
}

function isPlainTextOrFadeWrap(node: Node | undefined): boolean {
  if (!node) return false;
  if (node.nodeType === 3) return true;
  if (node.nodeType === 1) {
    return (node as HTMLElement).dataset?.rsFadeWrap === '1';
  }
  return false;
}

export type ChildBlockPatcher = (
  curChild: PatchedInlineElement,
  nextChild: PatchedInlineElement,
) => boolean;

function canPatchInlineWrapperTail(a: Node | undefined, b: Node | undefined): boolean {
  if (!a || !b || a.nodeType !== 1 || b.nodeType !== 1) return false;
  const aEl = a as PatchedInlineElement;
  const bEl = b as HTMLElement;
  if (aEl.dataset?.rsFadeWrap === '1') return false;
  if (aEl.tagName !== bEl.tagName) return false;
  const aCls = stripTokenFadeClass(aEl.className || '');
  const bCls = stripTokenFadeClass(bEl.className || '');
  if (aCls !== bCls) return false;
  if (STREAM_INLINE_CONTAINER_TAGS.has(aEl.tagName)) return true;
  return aEl.tagName === 'SPAN' && aEl.classList?.contains('rs-task-text');
}

function morphInlineChildrenPreservingPrefix(
  cur: PatchedInlineElement,
  nextEl: PatchedInlineElement,
  patchChildBlock?: ChildBlockPatcher,
): boolean {
  if (!cur.childNodes || !nextEl.childNodes || typeof document.createTextNode !== 'function') {
    return false;
  }
  const curNodes = Array.from(cur.childNodes);
  const nextNodes = Array.from(nextEl.childNodes);

  // Walk curNodes and nextNodes in lockstep while treating contiguous Text + data-rs-fade-wrap
  // spans in cur as a single logical text run so newly arriving inline elements (<code>, <strong>,
  // <em>, <a>) never wipe or re-fade previously revealed words in the same paragraph.
  let curIdx = 0;
  let nextIdx = 0;
  let matchedAnything = false;
  let pendingTextDelta: string | null = null;

  while (curIdx < curNodes.length && nextIdx < nextNodes.length) {
    const nextNode = nextNodes[nextIdx];
    if (!nextNode) break;

    if (nextNode.nodeType === 3) {
      const targetText = nextNode.nodeValue || '';
      let runEnd = curIdx;
      let curText = '';
      while (runEnd < curNodes.length && isPlainTextOrFadeWrap(curNodes[runEnd])) {
        const n = curNodes[runEnd]!;
        curText += n.nodeType === 3 ? (n.nodeValue || '') : (n.textContent || '');
        runEnd += 1;
      }
      if (runEnd === curIdx) break;
      if (curText === targetText) {
        curIdx = runEnd;
        nextIdx += 1;
        matchedAnything = true;
        continue;
      }
      if (curText.length > 0 && targetText.startsWith(curText)) {
        curIdx = runEnd;
        nextIdx += 1;
        matchedAnything = true;
        pendingTextDelta = targetText.slice(curText.length);
        break;
      }
      break;
    }

    if (nextNode.nodeType === 1) {
      const curNode = curNodes[curIdx];
      if (!curNode || curNode.nodeType !== 1) break;
      const aEl = curNode as PatchedInlineElement;
      const bEl = nextNode as HTMLElement;
      if (aEl.dataset?.rsFadeWrap === '1') break;
      if ((aEl._rsHtml ?? aEl.outerHTML) === bEl.outerHTML) {
        curIdx += 1;
        nextIdx += 1;
        matchedAnything = true;
        continue;
      }
      if (patchChildBlock && patchChildBlock(aEl, bEl as PatchedInlineElement)) {
        curIdx += 1;
        nextIdx += 1;
        matchedAnything = true;
        continue;
      }
      if (canPatchInlineWrapperTail(curNode, nextNode)) {
        patchStreamingInlineElement(aEl, bEl as PatchedInlineElement, true, patchChildBlock);
        curIdx += 1;
        nextIdx += 1;
        matchedAnything = true;
        break;
      }
      break;
    }

    break;
  }

  if (!matchedAnything) return false;
  while (cur.childNodes.length > curIdx) {
    const tail = cur.lastChild;
    if (!tail) break;
    if (tail.nodeType === 1) teardownMediaElements(tail as HTMLElement);
    tail.remove();
  }
  if (pendingTextDelta) {
    cur.appendChild(createTokenFadeSpan(pendingTextDelta));
  }
  for (let i = nextIdx; i < nextNodes.length; i += 1) {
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
      hydrateMarkdownImages(clonedEl, true);
    } else {
      cur.appendChild(cloned);
    }
  }
  return true;
}

export function markStreamBlockIn(el: Element): void {
  el.classList.add('rs-stream-block-in');
  el.addEventListener('animationend', () => el.classList.remove('rs-stream-block-in'), {
    once: true,
  });
}

export function markStreamTableRowIn(el: Element): void {
  el.classList.add('rs-table-row-in');
  el.addEventListener('animationend', () => el.classList.remove('rs-table-row-in'), {
    once: true,
  });
}

export function patchCalloutInPlace(
  cur: PatchedInlineElement | null | undefined,
  nextEl: PatchedInlineElement | null | undefined,
  isStreaming: boolean,
): boolean {
  if (!cur || !nextEl || cur.className !== nextEl.className) return false;
  const curBody = cur.querySelector('.rs-callout-body') as PatchedInlineElement | null;
  const nextBody = nextEl.querySelector('.rs-callout-body') as PatchedInlineElement | null;
  if (curBody && nextBody) {
    patchStreamingInlineElement(curBody, nextBody, isStreaming);
  } else if (!curBody && nextBody) {
    nextBody._rsPlainHtml = nextBody.innerHTML;
    nextBody._rsHtml = nextBody.outerHTML;
    cur.appendChild(nextBody);
    hydrateWorkspaceMedia(nextBody);
    hydrateMarkdownImages(nextBody, isStreaming);
  } else if (curBody && !nextBody) {
    teardownMediaElements(curBody);
    curBody.remove();
  }
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = Boolean(curBody && curBody._rsHasTokenFades);
  return true;
}

export function patchStreamingInlineElement(
  cur: PatchedInlineElement,
  nextEl: PatchedInlineElement,
  isStreaming: boolean,
  patchChildBlock?: ChildBlockPatcher,
): void {
  const nextInner = nextEl.innerHTML;
  const prevInner = cur._rsPlainHtml != null ? cur._rsPlainHtml : cur.innerHTML;
  if (prevInner === nextInner) {
    if (!isStreaming && cur._rsHasTokenFades) {
      if (!unwrapTokenFadeSpansInPlace(cur)) {
        replaceInnerHtmlPreservingInlineMedia(cur, nextInner, false);
      }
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
    patchedInPlace = morphInlineChildrenPreservingPrefix(cur, nextEl, patchChildBlock);
  }
  if (patchedInPlace) {
    collapseOldTokenFadeSpans(cur);
    cur._rsPlainHtml = nextInner;
    cur._rsHtml = nextEl.outerHTML;
    cur._rsHasTokenFades = true;
    return;
  }
  const prevTextLen = (cur.textContent || '').length;
  replaceInnerHtmlPreservingInlineMedia(cur, nextInner, isStreaming);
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
