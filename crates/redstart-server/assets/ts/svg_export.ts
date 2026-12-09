/** Anchored SVG/diagram export popover menu, keyboard navigation, and multi-format download. */
import { authHeaders } from '@rs/api';
import { getBasePrefix, isRecord, type LucideIconName, lucideSvg } from '@rs/dom';
import { appHooks } from '@rs/state';

export const MAX_SVG_RESPONSE_BYTES = 256 * 1024;
export const MAX_RASTER_EXPORT_BYTES = 8 * 1024 * 1024;
export const MAX_SVG_SOURCE_CHARS = 32 * 1024;

export type SvgKind = 'mermaid' | 'math' | 'svg';
export type SvgTheme = 'dark' | 'light';
export type SvgExportFormatId = 'webp' | 'png' | 'jpg' | 'svg';

export interface SvgExportFormatSpec {
  readonly format: SvgExportFormatId;
  readonly ext: string;
  readonly mime: string;
  readonly label: string;
  readonly transparentHint: string;
  readonly solidHint: string;
  readonly icon: LucideIconName;
  readonly supportsAlpha: boolean;
}

export const SVG_EXPORT_FORMATS: readonly SvgExportFormatSpec[] = [
  {
    format: 'webp',
    ext: 'webp',
    mime: 'image/webp',
    label: 'WebP',
    transparentHint: 'Lossless · Transparent',
    solidHint: 'Lossless · Solid backdrop',
    icon: 'image',
    supportsAlpha: true,
  },
  {
    format: 'png',
    ext: 'png',
    mime: 'image/png',
    label: 'PNG',
    transparentHint: 'Universal · Transparent',
    solidHint: 'Universal · Solid backdrop',
    icon: 'image',
    supportsAlpha: true,
  },
  {
    format: 'jpg',
    ext: 'jpg',
    mime: 'image/jpeg',
    label: 'JPG',
    transparentHint: 'Compact · Theme backdrop',
    solidHint: 'Compact · Theme backdrop',
    icon: 'image',
    supportsAlpha: false,
  },
  {
    format: 'svg',
    ext: 'svg',
    mime: 'image/svg+xml',
    label: 'SVG',
    transparentHint: 'Vector · Transparent',
    solidHint: 'Vector · Solid backdrop',
    icon: 'fileCode',
    supportsAlpha: true,
  },
];

interface ActiveSvgExportMenu {
  el: HTMLElement;
  btn: HTMLButtonElement;
  card: HTMLElement;
  hostDialog: HTMLDialogElement | null;
  onDialogClose: () => void;
  onDocPointer: (ev: Event) => void;
  onDocKey: (ev: KeyboardEvent) => void;
  onViewportChange: (ev: Event) => void;
}

interface SvgExportPayload {
  kind: SvgKind;
  source: string;
  theme: SvgTheme;
  format: SvgExportFormatId;
  background: 'theme' | 'transparent';
  scale: number;
  padding: number;
  max_width?: number;
}

let activeSvgExportMenu: ActiveSvgExportMenu | null = null;
let svgExportSolidBackdrop = false;

export function currentSvgTheme(): SvgTheme {
  if (typeof document === 'undefined' || !document.documentElement) return 'dark';
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

export function currentSvgMaxWidth(): number {
  if (typeof globalThis.innerWidth !== 'number') return 900;
  const tl = typeof document !== 'undefined' ? document.getElementById('rs-timeline') : null;
  const w = tl && tl.clientWidth > 120 ? tl.clientWidth - 48 : globalThis.innerWidth - 48;
  return Math.max(280, Math.min(1200, Math.round(w / 80) * 80));
}

export function normalizeSvgKind(kind: string | null | undefined): SvgKind {
  if (kind === 'math') return 'math';
  if (kind === 'svg') return 'svg';
  return 'mermaid';
}

function isContainableNode(target: unknown): target is Node {
  if (typeof Node !== 'undefined') return target instanceof Node;
  return typeof target === 'object' && target !== null;
}

function isClosestCapable(target: unknown): target is Element {
  return isRecord(target) && typeof target.closest === 'function';
}

function triggerSvgBlobDownload(blob: Blob, filename: string): void {
  const objUrl = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = objUrl;
  a.download = filename;
  a.rel = 'noopener noreferrer';
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => {
    a.remove();
    try {
      URL.revokeObjectURL(objUrl);
    } catch {
      /* ignore revoke error */
    }
  }, 5000);
}

export function closeSvgExportMenu(restoreFocus = false): void {
  const cur = activeSvgExportMenu;
  if (!cur) return;
  activeSvgExportMenu = null;
  if (cur.btn) {
    cur.btn.setAttribute('aria-expanded', 'false');
    if (restoreFocus && cur.btn.isConnected !== false && typeof cur.btn.focus === 'function') {
      try {
        cur.btn.focus();
      } catch {
        /* ignore focus error */
      }
    }
  }
  if (cur.hostDialog && typeof cur.hostDialog.removeEventListener === 'function') {
    cur.hostDialog.removeEventListener('close', cur.onDialogClose);
  }
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', cur.onDocPointer, true);
    document.removeEventListener('keydown', cur.onDocKey, true);
    document.removeEventListener('scroll', cur.onViewportChange, true);
  }
  if (typeof globalThis.removeEventListener === 'function') {
    globalThis.removeEventListener('resize', cur.onViewportChange);
  }
  if (cur.el && typeof cur.el.remove === 'function') cur.el.remove();
}

export function closeSvgExportMenuForCard(card: HTMLElement | null | undefined): void {
  if (activeSvgExportMenu && activeSvgExportMenu.card === card) {
    closeSvgExportMenu(false);
  }
}

export async function exportSvgCardFromHost(
  card: HTMLElement | null | undefined,
  format: string,
  solidBackdrop = false,
): Promise<boolean> {
  const spec = SVG_EXPORT_FORMATS.find((f) => f.format === format);
  if (!spec || !card) return false;
  appHooks.markNudgeUsed('diagram_export');
  const kind = normalizeSvgKind(card.dataset.svgKind);
  let source = '';
  try {
    source = decodeURIComponent(card.dataset.svgSource || '');
  } catch {
    source = '';
  }
  if (!source.trim() || source.length > MAX_SVG_SOURCE_CHARS) return false;
  const theme = currentSvgTheme();
  const maxWidth = kind === 'mermaid' ? currentSvgMaxWidth() : 0;
  const background = !spec.supportsAlpha || solidBackdrop ? 'theme' : 'transparent';
  const payload: SvgExportPayload = {
    kind,
    source,
    theme,
    format: spec.format,
    background,
    scale: 2,
    padding: 16,
  };
  if (maxWidth > 0) payload.max_width = maxWidth;
  try {
    const res = await fetch(`${getBasePrefix()}/api/render/svg`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(payload),
    });
    if (!res.ok) return false;
    const ct = (res.headers.get('Content-Type') || '').toLowerCase();
    if (!ct.startsWith(spec.mime)) return false;
    const blob = await res.blob();
    const maxBytes = spec.format === 'svg' ? MAX_SVG_RESPONSE_BYTES : MAX_RASTER_EXPORT_BYTES;
    if (!blob || blob.size === 0 || blob.size > maxBytes) return false;
    const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
    triggerSvgBlobDownload(blob, `redstart-${kind}-${stamp}.${spec.ext}`);
    return true;
  } catch {
    return false;
  }
}

function renderSvgExportMenuMarkup(solidBackdrop: boolean): string {
  const rows = SVG_EXPORT_FORMATS.map((spec) => {
    const icon = lucideSvg(spec.icon, 14);
    const hint = solidBackdrop ? spec.solidHint : spec.transparentHint;
    return `<button type="button" class="rs-svg-export-item" role="menuitem" data-export-format="${spec.format}">` +
      `<span class="rs-svg-export-ic">${icon}</span>` +
      `<span class="rs-svg-export-txt"><span class="rs-svg-export-lbl">${spec.label}</span>` +
      `<span class="rs-svg-export-hint">${hint}</span></span></button>`;
  }).join('');
  const checkIcon = lucideSvg(solidBackdrop ? 'check' : 'square', 13);
  return `<div class="rs-svg-export-list">${rows}</div>` +
    `<div class="rs-svg-export-sep" role="separator"></div>` +
    `<button type="button" class="rs-svg-export-bg" role="menuitemcheckbox" aria-checked="${
      solidBackdrop ? 'true' : 'false'
    }">` +
    `<span class="rs-svg-export-ic">${checkIcon}</span>` +
    `<span class="rs-svg-export-lbl">Solid theme backdrop</span></button>`;
}

function getSvgExportMenuItems(menu: HTMLElement): HTMLElement[] {
  if (!menu || typeof menu.querySelectorAll !== 'function') return [];
  return Array.from(
    menu.querySelectorAll<HTMLElement>('[role="menuitem"], [role="menuitemcheckbox"]'),
  );
}

function positionSvgExportMenu(menu: HTMLElement, anchorBtn: HTMLElement): void {
  if (!menu || !anchorBtn || typeof anchorBtn.getBoundingClientRect !== 'function') return;
  const rect = anchorBtn.getBoundingClientRect();
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1024;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 768;
  const mw = menu.offsetWidth || 216;
  const mh = Math.min(menu.offsetHeight || 228, Math.max(64, vh - 16));
  const left = Math.max(8, Math.min(vw - mw - 8, rect.right - mw));
  const belowTop = rect.bottom + 6;
  const top = belowTop + mh <= vh - 8 ? belowTop : Math.max(8, rect.top - mh - 6);
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(top)}px`;
}

export function openSvgExportMenu(
  card: HTMLElement | null | undefined,
  dlBtn: HTMLButtonElement | null | undefined,
): void {
  if (activeSvgExportMenu && activeSvgExportMenu.btn === dlBtn) {
    closeSvgExportMenu(false);
    return;
  }
  closeSvgExportMenu(false);
  if (!card || !dlBtn || card.isConnected === false || dlBtn.isConnected === false) return;
  if (typeof document === 'undefined' || !document.body) return;
  const menu = document.createElement('div');
  menu.className = 'rs-svg-export-menu';
  menu.setAttribute('role', 'menu');
  menu.setAttribute('aria-label', 'Export diagram format');
  menu.innerHTML = renderSvgExportMenuMarkup(svgExportSolidBackdrop);
  const hostDialog = typeof dlBtn.closest === 'function'
    ? dlBtn.closest<HTMLDialogElement>('dialog[open]')
    : null;
  const host = hostDialog || document.body;
  appHooks.hideActiveNudge();
  host.appendChild(menu);
  positionSvgExportMenu(menu, dlBtn);
  dlBtn.setAttribute('aria-expanded', 'true');
  const firstItem = getSvgExportMenuItems(menu)[0];
  if (firstItem && typeof firstItem.focus === 'function') {
    try {
      firstItem.focus();
    } catch {
      /* ignore focus error */
    }
  }

  const onDocPointer = (ev: Event): void => {
    const t = ev?.target;
    if (isContainableNode(t) && (menu.contains(t) || dlBtn.contains(t))) return;
    closeSvgExportMenu(false);
  };
  const onDocKey = (ev: KeyboardEvent): void => {
    if (!ev) return;
    if (ev.key === 'Escape') {
      ev.preventDefault();
      closeSvgExportMenu(true);
      return;
    }
    if (ev.key === 'Tab') {
      closeSvgExportMenu(false);
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(ev.key)) return;
    const items = getSvgExportMenuItems(menu);
    if (!items.length) return;
    ev.preventDefault();
    const active = document.activeElement;
    const curIdx = active ? items.findIndex((item) => item === active) : -1;
    let nextIdx = 0;
    if (ev.key === 'ArrowDown') nextIdx = curIdx >= 0 ? (curIdx + 1) % items.length : 0;
    else if (ev.key === 'ArrowUp') {
      nextIdx = curIdx >= 0 ? (curIdx - 1 + items.length) % items.length : items.length - 1;
    } else if (ev.key === 'End') nextIdx = items.length - 1;
    const nextItem = items[nextIdx];
    if (nextItem && typeof nextItem.focus === 'function') {
      try {
        nextItem.focus();
      } catch {
        /* ignore focus error */
      }
    }
  };
  const onViewportChange = (ev: Event): void => {
    if (
      ev &&
      ev.type === 'scroll' &&
      isContainableNode(ev.target) &&
      typeof menu.contains === 'function' &&
      menu.contains(ev.target)
    ) {
      return;
    }
    closeSvgExportMenu(false);
  };
  const onDialogClose = (): void => closeSvgExportMenu(false);

  menu.onclick = async (ev: MouseEvent): Promise<void> => {
    const target = ev?.target;
    if (!isClosestCapable(target)) return;
    const bgBtn = target.closest('.rs-svg-export-bg');
    if (bgBtn) {
      svgExportSolidBackdrop = !svgExportSolidBackdrop;
      menu.innerHTML = renderSvgExportMenuMarkup(svgExportSolidBackdrop);
      positionSvgExportMenu(menu, dlBtn);
      const nextBg = typeof menu.querySelector === 'function'
        ? menu.querySelector<HTMLElement>('.rs-svg-export-bg')
        : null;
      if (nextBg && typeof nextBg.focus === 'function') {
        try {
          nextBg.focus();
        } catch {
          /* ignore focus error */
        }
      }
      return;
    }
    const itemBtn = target.closest<HTMLElement>('.rs-svg-export-item');
    if (!itemBtn) return;
    const format = itemBtn.dataset.exportFormat;
    const activeEl = document.activeElement;
    const shouldRestoreFocus = (ev && ev.detail === 0) ||
      Boolean(
        isContainableNode(activeEl) &&
          typeof menu.contains === 'function' &&
          menu.contains(activeEl),
      );
    closeSvgExportMenu(false);
    if (!format || dlBtn.disabled || card.isConnected === false) {
      if (shouldRestoreFocus && dlBtn.isConnected !== false && typeof dlBtn.focus === 'function') {
        try {
          dlBtn.focus();
        } catch {
          /* ignore focus error */
        }
      }
      return;
    }
    dlBtn.disabled = true;
    let ok = false;
    try {
      ok = await exportSvgCardFromHost(card, format, svgExportSolidBackdrop);
    } finally {
      dlBtn.disabled = false;
      if (shouldRestoreFocus && dlBtn.isConnected !== false && typeof dlBtn.focus === 'function') {
        try {
          dlBtn.focus();
        } catch {
          /* ignore focus error */
        }
      }
    }
    if (dlBtn.isConnected !== false) {
      dlBtn.innerHTML = lucideSvg(ok ? 'check' : 'alertTriangle', 13);
      setTimeout(() => {
        if (dlBtn.isConnected) dlBtn.innerHTML = lucideSvg('imageDown', 13);
      }, 1400);
    }
  };

  activeSvgExportMenu = {
    el: menu,
    btn: dlBtn,
    card,
    hostDialog,
    onDialogClose,
    onDocPointer,
    onDocKey,
    onViewportChange,
  };
  if (hostDialog && typeof hostDialog.addEventListener === 'function') {
    hostDialog.addEventListener('close', onDialogClose);
  }
  document.addEventListener('pointerdown', onDocPointer, true);
  document.addEventListener('keydown', onDocKey, true);
  document.addEventListener('scroll', onViewportChange, true);
  if (typeof globalThis.addEventListener === 'function') {
    globalThis.addEventListener('resize', onViewportChange);
  }
}

export function resetSvgExportStateForTest(): void {
  closeSvgExportMenu(false);
  svgExportSolidBackdrop = false;
}
