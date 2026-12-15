/** Streaming in-place DOM patching for rendered Markdown blocks, tables, lists, callouts, and cards. */
import { lucideSvg } from '@rs/dom';
import { hydrateCodeCards } from '@rs/highlight';
import { renderMarkdown } from '@rs/markdown';
import {
  collapseOldTokenFadeSpans,
  createTokenFadeSpan,
  hydrateMarkdownImages,
  markStreamBlockIn,
  markStreamTableRowIn,
  patchCalloutInPlace,
  patchStreamingInlineElement,
  replaceInnerHtmlPreservingInlineMedia,
  unwrapTokenFadeSpansInPlace,
} from '@rs/markdown_inline_patch';
import { splitFrozenMarkdownPrefix } from '@rs/markdown_stream_heal';
import { hydrateSvgCards, patchSvgCardInPlace } from '@rs/svg_cards';
import {
  hydrateWorkspaceMedia,
  patchWorkspaceMediaCardInPlace,
  teardownMediaElements,
} from '@rs/workspace_media';

export { markStreamBlockIn, patchCalloutInPlace, patchStreamingInlineElement };

export interface PatchedHtmlElement extends HTMLElement {
  _rsPlainHtml?: string;
  _rsHtml?: string;
  _rsHasTokenFades?: boolean;
  _rsHlKey?: string;
  _rsHlReqKey?: string;
  _rsFrozenPrefix?: string;
  _rsFrozenCount?: number;
}

export function wireCopyCodeButtons(
  root: Element | null | undefined,
  isStreaming = false,
): void {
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
  hydrateMarkdownImages(el, isStreaming);
}

function setInlineHtmlSafe(el: Element, html: string, eager = false): void {
  replaceInnerHtmlPreservingInlineMedia(el as HTMLElement, html, eager);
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
      (Array.from(li.children || []) as PatchedHtmlElement[]).forEach((sub) => {
        if (sub.tagName === 'UL' || sub.tagName === 'OL') initMarkdownBlockPlainHtml(sub);
      });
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

export function patchTableRowInPlace(
  curTr: PatchedHtmlElement,
  nextTr: PatchedHtmlElement,
  isStreaming = false,
): void {
  const nextCells = Array.from(nextTr.children || []) as PatchedHtmlElement[];
  const curCells = Array.from(curTr.children || []) as PatchedHtmlElement[];
  if (curCells.length !== nextCells.length) {
    setInlineHtmlSafe(curTr, nextTr.innerHTML, isStreaming);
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
      hydrateMarkdownImages(nextCell, isStreaming);
      return;
    }
    const nextStyle = nextCell.getAttribute?.('style') || '';
    const curStyle = curCell.getAttribute?.('style') || '';
    if (nextStyle !== curStyle && typeof curCell.setAttribute === 'function') {
      if (nextStyle) curCell.setAttribute('style', nextStyle);
      else if (typeof curCell.removeAttribute === 'function') curCell.removeAttribute('style');
    }
    patchStreamingInlineElement(curCell, nextCell, isStreaming);
  });
}

export function patchTableInPlace(
  curWrap: PatchedHtmlElement,
  nextWrap: PatchedHtmlElement,
  animateNew: boolean,
  isStreaming = false,
): boolean {
  const curThead = curWrap.querySelector('thead') as PatchedHtmlElement | null;
  const nextThead = nextWrap.querySelector('thead') as PatchedHtmlElement | null;
  const curTbody = curWrap.querySelector('tbody');
  const nextTbody = nextWrap.querySelector('tbody');
  if (!curThead || !nextThead || !curTbody || !nextTbody) return false;
  const prevThead = curThead._rsPlainHtml != null ? curThead._rsPlainHtml : curThead.innerHTML;
  if (prevThead !== nextThead.innerHTML) {
    setInlineHtmlSafe(curThead, nextThead.innerHTML, isStreaming);
    curThead._rsPlainHtml = nextThead.innerHTML;
  }
  const nextRows = Array.from(nextTbody.children) as PatchedHtmlElement[];
  const prevCount = curTbody.children.length;
  let anyRowHasFades = false;
  nextRows.forEach((nextTr, idx) => {
    const curTr = curTbody.children[idx] as PatchedHtmlElement | undefined;
    const nextHtml = nextTr.outerHTML;
    if (curTr && curTr.tagName === nextTr.tagName) {
      const prevInner = curTr._rsPlainHtml != null ? curTr._rsPlainHtml : curTr.innerHTML;
      if (prevInner !== nextTr.innerHTML || (!isStreaming && curTr._rsHasTokenFades)) {
        patchTableRowInPlace(curTr, nextTr, isStreaming);
        curTr._rsPlainHtml = nextTr.innerHTML;
        curTr._rsHasTokenFades = isStreaming;
      }
      if (curTr._rsHasTokenFades) anyRowHasFades = true;
      curTr._rsHtml = nextHtml;
      return;
    }
    nextTr._rsPlainHtml = nextTr.innerHTML;
    nextTr._rsHtml = nextHtml;
    (Array.from(nextTr.children || []) as PatchedHtmlElement[]).forEach((cell) => {
      cell._rsPlainHtml = cell.innerHTML;
    });
    if (animateNew && idx >= prevCount) markStreamTableRowIn(nextTr);
    replaceChildSafe(curTbody, curTr, nextTr);
    hydrateMarkdownImages(nextTr, isStreaming);
  });
  while (curTbody.children.length > nextRows.length) {
    const last = curTbody.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
  curWrap._rsHtml = nextWrap.outerHTML;
  curWrap._rsHasTokenFades = anyRowHasFades;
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
  const patchNestedList = (
    curChild: PatchedHtmlElement,
    nextChild: PatchedHtmlElement,
  ): boolean => {
    const isList = curChild.tagName === 'UL' || curChild.tagName === 'OL';
    if (!isList || curChild.tagName !== nextChild.tagName) return false;
    patchListInPlace(curChild, nextChild, isStreaming, animateNew);
    return true;
  };
  const nextItems = Array.from(nextEl.children) as PatchedHtmlElement[];
  const prevCount = cur.children.length;
  nextItems.forEach((nextLi, idx) => {
    const curLi = cur.children[idx] as PatchedHtmlElement | undefined;
    if (curLi && curLi.tagName === nextLi.tagName) {
      patchStreamingInlineElement(curLi, nextLi, isStreaming, patchNestedList);
      return;
    }
    nextLi._rsPlainHtml = nextLi.innerHTML;
    nextLi._rsHtml = nextLi.outerHTML;
    initMarkdownBlockPlainHtml(nextLi);
    if (animateNew && idx >= prevCount) markStreamBlockIn(nextLi);
    replaceChildSafe(cur, curLi, nextLi);
    hydrateMarkdownImages(nextLi, isStreaming);
  });
  while (cur.children.length > nextItems.length) {
    const last = cur.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
  cur._rsHtml = nextEl.outerHTML;
}

function patchStreamingCodePreInPlace(
  curPre: HTMLElement,
  nextPre: HTMLElement,
  isStreamingPlainCode: boolean,
): boolean {
  if (!isStreamingPlainCode) return false;
  const curCode = curPre.querySelector('code') as PatchedHtmlElement | null;
  const nextCode = nextPre.querySelector('code') as PatchedHtmlElement | null;
  if (!curCode || !nextCode) return false;
  const prevText = curCode._rsPlainHtml != null
    ? curCode._rsPlainHtml
    : (curCode.textContent || '');
  const nextText = nextCode.textContent || '';
  if (prevText === nextText) return true;
  if (!nextText.startsWith(prevText)) return false;
  const delta = nextText.slice(prevText.length);
  if (!delta) return true;
  curCode.appendChild(createTokenFadeSpan(delta, false));
  collapseOldTokenFadeSpans(curCode);
  curCode._rsPlainHtml = nextText;
  curCode._rsHasTokenFades = true;
  return true;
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
  const isStreamingPlainCode = curCard.dataset.hlComplete === '0' &&
    curCard.dataset.hlDiff === '0' &&
    curCard.dataset.hlPending !== '0' &&
    (nextCard.dataset.hlPending || '1') === '1';
  if (codeChanged || curCard.dataset.hlPending !== '0') {
    if (curHdrSpan && nextHdrSpan && curHdrSpan.textContent !== nextHdrSpan.textContent) {
      curHdrSpan.textContent = nextHdrSpan.textContent;
    }
    curCard.dataset.hlPending = nextCard.dataset.hlPending || '1';
    if (codeChanged) {
      delete curCard._rsHlKey;
      delete curCard._rsHlReqKey;
    }
    if (
      !patchStreamingCodePreInPlace(curPre, nextPre, isStreamingPlainCode) &&
      curPre.innerHTML !== nextPre.innerHTML
    ) {
      curPre.innerHTML = nextPre.innerHTML;
    }
  }
  curCard._rsHtml = nextCard.outerHTML;
  hydrateCodeCards(curCard);
  return true;
}

function renderHtmlChildren(html: string): PatchedHtmlElement[] {
  const tpl = document.createElement('template');
  tpl.innerHTML = html;
  return Array.from(tpl.content.children) as PatchedHtmlElement[];
}

function patchMarkdownBlockSlice(
  body: Element,
  startIdx: number,
  nextChildren: PatchedHtmlElement[],
  isStreaming: boolean,
  shouldAnimate: boolean,
  prevCount: number,
): void {
  nextChildren.forEach((nextEl, offset) => {
    const i = startIdx + offset;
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
            if (!unwrapTokenFadeSpansInPlace(li)) setInlineHtmlSafe(li, li._rsPlainHtml);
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
      if (patchTableInPlace(cur, nextEl, shouldAnimate, isStreaming)) return;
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
    wireCopyCodeButtons(nextEl, isStreaming);
  });
}

export function patchMarkdownBlocksInPlace(
  body: Element,
  markdown: unknown,
  isStreaming = false,
  animateNewBlocks = false,
): void {
  const raw = String(markdown ?? '');
  const bodyEl = body as PatchedHtmlElement;
  const prevCount = body.children.length;
  const shouldAnimate = Boolean(animateNewBlocks);
  const streaming = Boolean(isStreaming);

  if (streaming) {
    const { prefix, tail } = splitFrozenMarkdownPrefix(raw);
    if (prefix.length > 0) {
      const prevPrefix = bodyEl._rsFrozenPrefix ?? '';
      const prevFrozenCount = bodyEl._rsFrozenCount ?? 0;
      let frozenCount = 0;

      if (prevPrefix === prefix && prevFrozenCount <= body.children.length) {
        // O(1) fast path: frozen prefix blocks are already finalized in the DOM.
        frozenCount = prevFrozenCount;
      } else if (
        prevPrefix.length > 0 &&
        prefix.startsWith(prevPrefix) &&
        prevFrozenCount <= body.children.length
      ) {
        // Incremental freeze: only finalize newly closed blocks since the previous freeze point.
        const deltaPrefix = prefix.slice(prevPrefix.length);
        const deltaNodes = renderHtmlChildren(renderMarkdown(deltaPrefix, false));
        patchMarkdownBlockSlice(body, prevFrozenCount, deltaNodes, false, shouldAnimate, prevCount);
        frozenCount = prevFrozenCount + deltaNodes.length;
        bodyEl._rsFrozenPrefix = prefix;
        bodyEl._rsFrozenCount = frozenCount;
      } else {
        const prefixNodes = renderHtmlChildren(renderMarkdown(prefix, false));
        patchMarkdownBlockSlice(body, 0, prefixNodes, false, shouldAnimate, prevCount);
        frozenCount = prefixNodes.length;
        bodyEl._rsFrozenPrefix = prefix;
        bodyEl._rsFrozenCount = frozenCount;
      }

      const tailNodes = renderHtmlChildren(renderMarkdown(tail, true));
      patchMarkdownBlockSlice(body, frozenCount, tailNodes, true, shouldAnimate, prevCount);
      const totalExpected = frozenCount + tailNodes.length;
      while (body.children.length > totalExpected) {
        const last = body.lastElementChild;
        if (!last) break;
        removeChildSafe(last);
      }
      return;
    }
    bodyEl._rsFrozenPrefix = undefined;
    bodyEl._rsFrozenCount = undefined;
  } else if (
    bodyEl._rsFrozenPrefix &&
    bodyEl._rsFrozenCount !== undefined &&
    bodyEl._rsFrozenCount <= body.children.length &&
    raw.startsWith(bodyEl._rsFrozenPrefix)
  ) {
    // Finalization fast path: prefix blocks were already finalized with isStreaming=false.
    const frozenCount = bodyEl._rsFrozenCount;
    const tail = raw.slice(bodyEl._rsFrozenPrefix.length);
    const tailNodes = renderHtmlChildren(renderMarkdown(tail, false));
    patchMarkdownBlockSlice(body, frozenCount, tailNodes, false, shouldAnimate, prevCount);
    const totalExpected = frozenCount + tailNodes.length;
    while (body.children.length > totalExpected) {
      const last = body.lastElementChild;
      if (!last) break;
      removeChildSafe(last);
    }
    bodyEl._rsFrozenPrefix = undefined;
    bodyEl._rsFrozenCount = undefined;
    return;
  } else {
    bodyEl._rsFrozenPrefix = undefined;
    bodyEl._rsFrozenCount = undefined;
  }

  const nextChildren = renderHtmlChildren(renderMarkdown(raw, streaming));
  patchMarkdownBlockSlice(body, 0, nextChildren, streaming, shouldAnimate, prevCount);
  while (body.children.length > nextChildren.length) {
    const last = body.lastElementChild;
    if (!last) break;
    removeChildSafe(last);
  }
}
