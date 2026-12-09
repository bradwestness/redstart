/** Streaming in-place DOM patching for rendered Markdown blocks, tables, lists, callouts, and cards. */
import { lucideSvg } from '@rs/dom';
import { hydrateCodeCards } from '@rs/highlight';
import { renderMarkdown } from '@rs/markdown';
import { hydrateSvgCards, patchSvgCardInPlace } from '@rs/svg_cards';
import {
  hydrateWorkspaceMedia,
  patchWorkspaceMediaCardInPlace,
  replaceInnerHtmlPreservingMedia,
  teardownMediaElements,
} from '@rs/workspace_media';

export interface PatchedHtmlElement extends HTMLElement {
  _rsPlainHtml?: string;
  _rsHtml?: string;
  _rsHasTokenFades?: boolean;
  _rsHlKey?: string;
  _rsHlReqKey?: string;
}

export function wireCopyCodeButtons(root: Element | null | undefined): void {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  root.querySelectorAll<HTMLElement>('.rs-copy-code').forEach((btn) => {
    btn.onclick = () => {
      let decoded = '';
      try {
        decoded = decodeURIComponent(btn.dataset.code || '');
      } catch {
        decoded = btn.dataset.code || '';
      }
      globalThis.navigator?.clipboard?.writeText(decoded).catch(() => {});
      btn.innerHTML = lucideSvg('check', 13);
      setTimeout(() => {
        btn.innerHTML = lucideSvg('copy', 13);
      }, 1200);
    };
  });
  const el = root as HTMLElement;
  hydrateSvgCards(el);
  hydrateCodeCards(el);
  hydrateWorkspaceMedia(el);
}

export function markStreamBlockIn(el: Element): void {
  el.classList.add('rs-stream-block-in');
  el.addEventListener('animationend', () => el.classList.remove('rs-stream-block-in'), {
    once: true,
  });
}

function setInlineHtmlSafe(el: Element, html: string): void {
  replaceInnerHtmlPreservingMedia(el as HTMLElement, html);
}

function replaceChildSafe(
  parent: Element,
  cur: Element | null | undefined,
  next: Element,
  hydrate = true,
): void {
  if (cur) {
    teardownMediaElements(cur as HTMLElement);
    cur.replaceWith(next);
  } else {
    parent.appendChild(next);
  }
  if (hydrate) hydrateWorkspaceMedia(next as HTMLElement);
}

function removeChildSafe(node: Element | null): void {
  if (!node) return;
  teardownMediaElements(node as HTMLElement);
  node.remove();
}

export function initMarkdownBlockPlainHtml(el: PatchedHtmlElement | null | undefined): void {
  if (!el || typeof el.querySelectorAll !== 'function') return;
  if (el.tagName === 'UL' || el.tagName === 'OL') {
    (Array.from(el.children || []) as PatchedHtmlElement[]).forEach((li) => {
      li._rsPlainHtml = li.innerHTML;
      li._rsHtml = li.outerHTML;
    });
    return;
  }
  if (el.classList && el.classList.contains('rs-table-wrap')) {
    const thead = el.querySelector('thead') as PatchedHtmlElement | null;
    if (thead) thead._rsPlainHtml = thead.innerHTML;
    const tbody = el.querySelector('tbody');
    if (tbody) {
      (Array.from(tbody.children || []) as PatchedHtmlElement[]).forEach((tr) => {
        tr._rsPlainHtml = tr.innerHTML;
        tr._rsHtml = tr.outerHTML;
        (Array.from(tr.children || []) as PatchedHtmlElement[]).forEach((cell) => {
          cell._rsPlainHtml = cell.innerHTML;
        });
      });
    }
    return;
  }
  if (el.classList && el.classList.contains('rs-callout')) {
    const bodyEl = el.querySelector('.rs-callout-body') as PatchedHtmlElement | null;
    if (bodyEl) {
      bodyEl._rsPlainHtml = bodyEl.innerHTML;
      bodyEl._rsHtml = bodyEl.outerHTML;
    }
  }
}

const MAX_ACTIVE_TOKEN_FADE_SPANS = 18;

function createTokenFadeSpan(value: string, asHtml = false): HTMLSpanElement {
  const span = document.createElement('span');
  span.className = 'rs-token-fade';
  span.dataset.rsFadeWrap = '1';
  if (asHtml) span.innerHTML = value;
  else span.textContent = value;
  return span;
}

function collapseOldTokenFadeSpans(el: Element): void {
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

function morphInlineChildrenPreservingPrefix(
  cur: PatchedHtmlElement,
  nextEl: PatchedHtmlElement,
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
      const aEl = a as PatchedHtmlElement;
      const bEl = b as HTMLElement;
      if (aEl.dataset?.rsFadeWrap === '1' || (aEl._rsHtml ?? aEl.outerHTML) !== bEl.outerHTML) {
        break;
      }
    } else {
      break;
    }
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
      const clonedEl = cloned as PatchedHtmlElement;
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
  cur: PatchedHtmlElement,
  nextEl: PatchedHtmlElement,
  isStreaming: boolean,
): void {
  const nextInner = nextEl.innerHTML;
  const prevInner = cur._rsPlainHtml != null ? cur._rsPlainHtml : cur.innerHTML;
  if (prevInner === nextInner) {
    if (!isStreaming && cur._rsHasTokenFades) {
      setInlineHtmlSafe(cur, nextInner);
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
  setInlineHtmlSafe(cur, nextInner);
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

export function patchTableRowInPlace(
  curTr: PatchedHtmlElement,
  nextTr: PatchedHtmlElement,
): void {
  const nextCells = Array.from(nextTr.children || []) as PatchedHtmlElement[];
  const curCells = Array.from(curTr.children || []) as PatchedHtmlElement[];
  if (curCells.length !== nextCells.length) {
    setInlineHtmlSafe(curTr, nextTr.innerHTML);
    (Array.from(curTr.children || []) as PatchedHtmlElement[]).forEach((cell, idx) => {
      const nextCell = nextCells[idx];
      if (nextCell) cell._rsPlainHtml = nextCell.innerHTML;
    });
    return;
  }
  nextCells.forEach((nextCell, idx) => {
    const curCell = curCells[idx];
    if (!curCell) return;
    if (curCell.tagName !== nextCell.tagName) {
      nextCell._rsPlainHtml = nextCell.innerHTML;
      replaceChildSafe(curTr, curCell, nextCell);
      return;
    }
    const nextStyle = nextCell.getAttribute?.('style') || '';
    const curStyle = curCell.getAttribute?.('style') || '';
    if (nextStyle !== curStyle && typeof curCell.setAttribute === 'function') {
      if (nextStyle) curCell.setAttribute('style', nextStyle);
      else if (typeof curCell.removeAttribute === 'function') curCell.removeAttribute('style');
    }
    const prevInner = curCell._rsPlainHtml != null ? curCell._rsPlainHtml : curCell.innerHTML;
    if (prevInner !== nextCell.innerHTML) {
      setInlineHtmlSafe(curCell, nextCell.innerHTML);
      curCell._rsPlainHtml = nextCell.innerHTML;
    }
  });
}

export function patchTableInPlace(
  curWrap: PatchedHtmlElement,
  nextWrap: PatchedHtmlElement,
  animateNew: boolean,
): boolean {
  const curThead = curWrap.querySelector('thead') as PatchedHtmlElement | null;
  const nextThead = nextWrap.querySelector('thead') as PatchedHtmlElement | null;
  const curTbody = curWrap.querySelector('tbody');
  const nextTbody = nextWrap.querySelector('tbody');
  if (!curThead || !nextThead || !curTbody || !nextTbody) return false;
  const prevThead = curThead._rsPlainHtml != null ? curThead._rsPlainHtml : curThead.innerHTML;
  if (prevThead !== nextThead.innerHTML) {
    setInlineHtmlSafe(curThead, nextThead.innerHTML);
    curThead._rsPlainHtml = nextThead.innerHTML;
  }
  const nextRows = Array.from(nextTbody.children) as PatchedHtmlElement[];
  const prevCount = curTbody.children.length;
  nextRows.forEach((nextTr, idx) => {
    const curTr = curTbody.children[idx] as PatchedHtmlElement | undefined;
    const nextHtml = nextTr.outerHTML;
    if (curTr && curTr.tagName === nextTr.tagName) {
      const prevInner = curTr._rsPlainHtml != null ? curTr._rsPlainHtml : curTr.innerHTML;
      if (prevInner !== nextTr.innerHTML) {
        patchTableRowInPlace(curTr, nextTr);
        curTr._rsPlainHtml = nextTr.innerHTML;
      }
      curTr._rsHtml = nextHtml;
      return;
    }
    nextTr._rsPlainHtml = nextTr.innerHTML;
    nextTr._rsHtml = nextHtml;
    (Array.from(nextTr.children || []) as PatchedHtmlElement[]).forEach((cell) => {
      cell._rsPlainHtml = cell.innerHTML;
    });
    if (animateNew && idx >= prevCount) markStreamBlockIn(nextTr);
    replaceChildSafe(curTbody, curTr, nextTr);
  });
  while (curTbody.children.length > nextRows.length) {
    const last = curTbody.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
  curWrap._rsHtml = nextWrap.outerHTML;
  return true;
}

export function patchCalloutInPlace(
  cur: PatchedHtmlElement | null | undefined,
  nextEl: PatchedHtmlElement | null | undefined,
  isStreaming: boolean,
): boolean {
  if (!cur || !nextEl || cur.className !== nextEl.className) return false;
  const curBody = cur.querySelector('.rs-callout-body') as PatchedHtmlElement | null;
  const nextBody = nextEl.querySelector('.rs-callout-body') as PatchedHtmlElement | null;
  if (curBody && nextBody) {
    patchStreamingInlineElement(curBody, nextBody, isStreaming);
  } else if (!curBody && nextBody) {
    nextBody._rsPlainHtml = nextBody.innerHTML;
    nextBody._rsHtml = nextBody.outerHTML;
    replaceChildSafe(cur, null, nextBody);
  } else if (curBody && !nextBody) {
    removeChildSafe(curBody);
  }
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = Boolean(curBody && curBody._rsHasTokenFades);
  return true;
}

export function patchListInPlace(
  cur: PatchedHtmlElement,
  nextEl: PatchedHtmlElement,
  isStreaming: boolean,
  animateNew: boolean,
): void {
  if (cur.className !== nextEl.className) cur.className = nextEl.className;
  if (nextEl.hasAttribute('start')) cur.setAttribute('start', nextEl.getAttribute('start') ?? '');
  else cur.removeAttribute('start');
  const nextItems = Array.from(nextEl.children) as PatchedHtmlElement[];
  const prevCount = cur.children.length;
  nextItems.forEach((nextLi, idx) => {
    const curLi = cur.children[idx] as PatchedHtmlElement | undefined;
    if (curLi && curLi.tagName === nextLi.tagName) {
      patchStreamingInlineElement(curLi, nextLi, isStreaming);
      return;
    }
    nextLi._rsPlainHtml = nextLi.innerHTML;
    nextLi._rsHtml = nextLi.outerHTML;
    if (animateNew && idx >= prevCount) markStreamBlockIn(nextLi);
    replaceChildSafe(cur, curLi, nextLi);
  });
  while (cur.children.length > nextItems.length) {
    const last = cur.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
  cur._rsHtml = nextEl.outerHTML;
}

export function patchCodeCardInPlace(
  curCard: PatchedHtmlElement,
  nextCard: PatchedHtmlElement,
): boolean {
  const curPre = curCard.querySelector('pre');
  const nextPre = nextCard.querySelector('pre');
  const curHdrSpan = curCard.querySelector('.rs-code-hdr > span');
  const nextHdrSpan = nextCard.querySelector('.rs-code-hdr > span');
  const curCopy = curCard.querySelector<HTMLElement>('.rs-copy-code');
  const nextCopy = nextCard.querySelector<HTMLElement>('.rs-copy-code');
  if (!curPre || !nextPre) return false;
  const prevEncoded = curCopy ? (curCopy.dataset.code || '') : '';
  const nextEncoded = nextCopy ? (nextCopy.dataset.code || '') : '';
  const codeChanged = prevEncoded !== nextEncoded ||
    curCard.dataset.hlLang !== nextCard.dataset.hlLang ||
    curCard.dataset.hlDiff !== nextCard.dataset.hlDiff;
  curCard.dataset.hlLang = nextCard.dataset.hlLang || '';
  curCard.dataset.hlDiff = nextCard.dataset.hlDiff || '0';
  curCard.dataset.hlComplete = nextCard.dataset.hlComplete || '1';
  if (curCopy && nextCopy) curCopy.dataset.code = nextEncoded;
  if (codeChanged || curCard.dataset.hlPending !== '0') {
    if (curHdrSpan && nextHdrSpan && curHdrSpan.textContent !== nextHdrSpan.textContent) {
      curHdrSpan.textContent = nextHdrSpan.textContent;
    }
    curCard.dataset.hlPending = nextCard.dataset.hlPending || '1';
    if (codeChanged) {
      delete curCard._rsHlKey;
      delete curCard._rsHlReqKey;
    }
    if (curPre.innerHTML !== nextPre.innerHTML) curPre.innerHTML = nextPre.innerHTML;
  }
  curCard._rsHtml = nextCard.outerHTML;
  hydrateCodeCards(curCard);
  return true;
}

export function patchMarkdownBlocksInPlace(
  body: Element,
  markdown: unknown,
  isStreaming = false,
  animateNewBlocks = false,
): void {
  const tpl = document.createElement('template');
  tpl.innerHTML = renderMarkdown(markdown, Boolean(isStreaming));
  const nextChildren = Array.from(tpl.content.children) as PatchedHtmlElement[];
  const prevCount = body.children.length;
  const shouldAnimate = Boolean(animateNewBlocks);

  nextChildren.forEach((nextEl, i) => {
    const nextHtml = nextEl.outerHTML;
    const cur = body.children[i] as PatchedHtmlElement | undefined;
    const isInlineBlock = nextEl.tagName === 'P' ||
      nextEl.tagName === 'BLOCKQUOTE' ||
      /^H[1-6]$/.test(nextEl.tagName);
    const isListBlock = nextEl.tagName === 'UL' || nextEl.tagName === 'OL';
    if (cur && cur._rsHtml === nextHtml && (!cur._rsHasTokenFades || isStreaming)) {
      if (!isStreaming && isListBlock) {
        (Array.from(cur.children) as PatchedHtmlElement[]).forEach((li) => {
          if (li._rsHasTokenFades && li._rsPlainHtml != null) {
            setInlineHtmlSafe(li, li._rsPlainHtml);
            li._rsHasTokenFades = false;
          }
        });
      }
      return;
    }
    if (cur && cur.tagName === nextEl.tagName && isInlineBlock) {
      patchStreamingInlineElement(cur, nextEl, isStreaming);
      return;
    }
    if (cur && cur.tagName === nextEl.tagName && isListBlock) {
      patchListInPlace(cur, nextEl, isStreaming, shouldAnimate);
      return;
    }
    if (
      cur && cur.classList.contains('rs-table-wrap') && nextEl.classList.contains('rs-table-wrap')
    ) {
      if (patchTableInPlace(cur, nextEl, shouldAnimate)) return;
    }
    if (cur && cur.classList.contains('rs-callout') && nextEl.classList.contains('rs-callout')) {
      if (patchCalloutInPlace(cur, nextEl, isStreaming)) return;
    }
    if (
      cur &&
      cur.classList.contains('rs-ws-media-card') &&
      nextEl.classList.contains('rs-ws-media-card')
    ) {
      if (patchWorkspaceMediaCardInPlace(cur, nextEl)) return;
    }
    if (cur && cur.classList.contains('rs-svg-card') && nextEl.classList.contains('rs-svg-card')) {
      if (patchSvgCardInPlace(cur, nextEl)) return;
    }
    if (
      cur &&
      cur.classList.contains('rs-code-card') &&
      nextEl.classList.contains('rs-code-card') &&
      !cur.classList.contains('rs-svg-card') &&
      !nextEl.classList.contains('rs-svg-card')
    ) {
      if (patchCodeCardInPlace(cur, nextEl)) return;
    }
    nextEl._rsPlainHtml = nextEl.innerHTML;
    nextEl._rsHtml = nextHtml;
    initMarkdownBlockPlainHtml(nextEl);
    if (shouldAnimate && (i >= prevCount || (prevCount === 0 && isStreaming))) {
      markStreamBlockIn(nextEl);
    }
    replaceChildSafe(body, cur, nextEl, false);
    wireCopyCodeButtons(nextEl);
  });
  while (body.children.length > nextChildren.length) {
    const last = body.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
}
