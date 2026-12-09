/** DOM anchor lookup, viewport visibility, overlay detection, and coach-mark popover rendering. */
import { $, escapeHtml, lucideSvg } from '@rs/dom';

export const POPOVER_ID = 'rs-nudge-popover';
export const ANCHOR_RING_CLASS = 'rs-nudge-anchor-ring';

export const BLOCKING_OVERLAY_IDS: readonly string[] = [
  'rs-usage-popover',
  'rs-attention-popover',
  'rs-config-popover',
  'rs-slash-popup',
  'rs-drop-overlay',
];

export interface NudgePopoverContent {
  id: string;
  title: string;
  body: string;
}

export interface NudgePopoverCallbacks {
  onDismiss: () => void;
  onDisable: () => void;
}

export function isElementVisibleForAnchor(el: HTMLElement | null): el is HTMLElement {
  if (!el || el.hidden || !el.isConnected) return false;
  if (typeof el.getBoundingClientRect !== 'function') return true;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1280;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 800;
  return rect.right > 0 && rect.left < vw && rect.bottom > 0 && rect.top < vh;
}

export function findAnchorElement(selector: string): HTMLElement | null {
  if (typeof document === 'undefined') return null;
  for (const part of selector.split(',')) {
    const sel = part.trim();
    if (!sel) continue;
    const list = typeof document.querySelectorAll === 'function'
      ? Array.from(document.querySelectorAll<HTMLElement>(sel))
      : [];
    for (const candidate of list) {
      if (isElementVisibleForAnchor(candidate)) return candidate;
    }
    if (list.length === 0) {
      const single = document.querySelector<HTMLElement>(sel);
      if (isElementVisibleForAnchor(single)) return single;
    }
  }
  return null;
}

export function hasBlockingWebOverlay(): boolean {
  if (typeof document === 'undefined') return true;
  if (document.querySelector('dialog[open]')) return true;
  const shell = document.querySelector<HTMLElement>('.rs-shell');
  if (
    shell &&
    (shell.classList.contains('show-mobile-sidebar') ||
      shell.classList.contains('show-mobile-inspector'))
  ) {
    return true;
  }
  for (const id of BLOCKING_OVERLAY_IDS) {
    const el = $(id);
    if (el && !el.hidden) return true;
  }
  if (document.querySelector('.rs-svg-export-menu')) return true;
  return false;
}

function isSvgExportMenuNode(node: Node): boolean {
  const cls = (node as { classList?: { contains?: (c: string) => boolean } })?.classList;
  return Boolean(cls && typeof cls.contains === 'function' && cls.contains('rs-svg-export-menu'));
}

function hasSvgExportMenuMutation(records: MutationRecord[]): boolean {
  for (const rec of records) {
    for (const n of Array.from(rec.addedNodes || [])) {
      if (isSvgExportMenuNode(n)) return true;
    }
    for (const n of Array.from(rec.removedNodes || [])) {
      if (isSvgExportMenuNode(n)) return true;
    }
  }
  return false;
}

/**
 * Watches modals, mobile drawers, non-dialog popovers, drop overlay, and SVG export menus so an
 * active nudge hides immediately when any blocking surface opens and re-evaluates when cleared.
 */
export function observeWebBlockingOverlays(
  onBlocked: () => void,
  onCleared: () => void,
): (() => void) | null {
  if (typeof MutationObserver !== 'function' || typeof document === 'undefined') return null;
  const observers: MutationObserver[] = [];
  const handleOverlayChange = (): void => {
    if (hasBlockingWebOverlay()) onBlocked();
    else onCleared();
  };
  if (document.body) {
    const dialogObs = new MutationObserver(handleOverlayChange);
    dialogObs.observe(document.body, {
      attributes: true,
      attributeFilter: ['open'],
      subtree: true,
    });
    observers.push(dialogObs);

    const bodyChildObs = new MutationObserver((records: MutationRecord[]) => {
      if (hasSvgExportMenuMutation(records)) handleOverlayChange();
    });
    bodyChildObs.observe(document.body, { childList: true });
    observers.push(bodyChildObs);
  }
  const shell = document.querySelector('.rs-shell');
  if (shell) {
    const shellObs = new MutationObserver(handleOverlayChange);
    shellObs.observe(shell, { attributes: true, attributeFilter: ['class'] });
    observers.push(shellObs);
  }
  const overlayEls = BLOCKING_OVERLAY_IDS.map((id) => $(id)).filter(
    (el): el is HTMLElement => el !== null,
  );
  if (overlayEls.length > 0) {
    const hiddenObs = new MutationObserver(handleOverlayChange);
    for (const el of overlayEls) {
      hiddenObs.observe(el, { attributes: true, attributeFilter: ['hidden'] });
    }
    observers.push(hiddenObs);
  }
  if (observers.length === 0) return null;
  return () => {
    for (const obs of observers) obs.disconnect();
  };
}

export function positionNudgePopover(pop: HTMLElement, anchor: HTMLElement): void {
  if (typeof anchor.getBoundingClientRect !== 'function') return;
  const rect = anchor.getBoundingClientRect();
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1280;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 800;
  const popWidth = Math.min(300, Math.max(220, vw - 24));
  const estHeight = pop.offsetHeight || 128;
  const margin = 12;
  const gap = 10;

  const placeAbove = rect.bottom + gap + estHeight > vh - margin &&
    rect.top - gap - estHeight >= margin;
  const top = placeAbove
    ? Math.max(margin, rect.top - estHeight - gap)
    : Math.min(vh - estHeight - margin, rect.bottom + gap);
  const anchorCenterX = rect.left + rect.width / 2;
  const left = Math.max(margin, Math.min(vw - popWidth - margin, anchorCenterX - popWidth / 2));
  const arrowLeft = Math.max(18, Math.min(popWidth - 18, anchorCenterX - left));

  pop.dataset.placement = placeAbove ? 'top' : 'bottom';
  pop.style.width = `${popWidth}px`;
  pop.style.left = `${Math.round(left)}px`;
  pop.style.top = `${Math.round(top)}px`;
  if (typeof pop.style.setProperty === 'function') {
    pop.style.setProperty('--rs-nudge-arrow-x', `${Math.round(arrowLeft)}px`);
  }
}

export function buildNudgePopoverElement(
  spec: NudgePopoverContent,
  callbacks: NudgePopoverCallbacks,
): HTMLDivElement {
  const pop = document.createElement('div');
  pop.id = POPOVER_ID;
  pop.className = 'rs-nudge-popover';
  pop.setAttribute('role', 'status');
  pop.setAttribute('aria-live', 'polite');
  pop.dataset.nudgeId = spec.id;
  pop.innerHTML = `<div class="rs-nudge-arrow" aria-hidden="true"></div>` +
    `<div class="rs-nudge-hdr">` +
    `<span class="rs-nudge-title">${lucideSvg('sparkles', 14)}<span>${
      escapeHtml(spec.title)
    }</span></span>` +
    `<button type="button" class="rs-mini-icon-btn" data-nudge-dismiss aria-label="Dismiss tip">${
      lucideSvg('x', 13)
    }</button>` +
    `</div>` +
    `<p class="rs-nudge-body">${escapeHtml(spec.body)}</p>` +
    `<div class="rs-nudge-actions">` +
    `<button type="button" class="rs-nudge-mute" data-nudge-disable>Don't show tips</button>` +
    `<button type="button" class="rs-sm-btn rs-btn-accent" data-nudge-got-it>Got it</button>` +
    `</div>`;

  pop.querySelector('[data-nudge-dismiss]')?.addEventListener('click', callbacks.onDismiss);
  pop.querySelector('[data-nudge-got-it]')?.addEventListener('click', callbacks.onDismiss);
  pop.querySelector('[data-nudge-disable]')?.addEventListener('click', callbacks.onDisable);
  return pop;
}
