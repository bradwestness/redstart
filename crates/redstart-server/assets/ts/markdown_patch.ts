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
  if (isStreaming && nextInner.startsWith(prevInner) && nextInner.length > prevInner.length) {
    const tailHtml = nextInner.slice(prevInner.length);
    if (tailHtml && !/[<>]/.test(tailHtml) && !/&[^;\s]*$/.test(prevInner.slice(-16))) {
      const span = document.createElement('span');
      span.className = 'rs-token-fade';
      span.innerHTML = tailHtml;
      cur.appendChild(span);
      cur._rsPlainHtml = nextInner;
      cur._rsHtml = nextEl.outerHTML;
      cur._rsHasTokenFades = true;
      return;
    }
  }
  const prevTextLen = (cur.textContent || '').length;
  setInlineHtmlSafe(cur, nextInner);
  cur._rsPlainHtml = nextInner;
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = false;
  if (isStreaming) {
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
        const span = document.createElement('span');
        span.className = 'rs-token-fade';
        span.textContent = fresh;
        cur.appendChild(span);
        cur._rsHasTokenFades = true;
      }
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
    const nextStyle = typeof nextCell.getAttribute === 'function'
      ? (nextCell.getAttribute('style') || '')
      : '';
    const curStyle = typeof curCell.getAttribute === 'function'
      ? (curCell.getAttribute('style') || '')
      : '';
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
