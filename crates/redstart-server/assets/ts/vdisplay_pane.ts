/**
 * Bottom-docked / full-screen pane shell, resizer, maximize/restore, live activity dot,
 * proportional canvas fitting, and control binding for Redstart's Virtual Browser pane.
 */
import { $ } from '@rs/dom';

const VDISPLAY_PANE_HEIGHT_KEY = 'rs_vdisplay_pane_height';
const VDISPLAY_MIN_HEIGHT_PX = 220;

let hideVirtualBrowserHook: (() => void) | null = null;
let stageResizeObserver: ResizeObserver | null = null;
let docEscapeHandler: ((ev: KeyboardEvent) => void) | null = null;
let docShortcutHandler: ((ev: KeyboardEvent) => void) | null = null;

export function dismissMobileShellDrawers(): void {
  document.querySelector('.rs-shell')?.classList.remove(
    'show-mobile-inspector',
    'show-mobile-sidebar',
  );
}

export function registerHideVirtualBrowser(fn: () => void): void {
  hideVirtualBrowserHook = fn;
}

export function requestHideVirtualBrowser(): void {
  if (hideVirtualBrowserHook) hideVirtualBrowserHook();
  else hideVdisplayPaneElement();
}

export function paneEl(): HTMLElement | null {
  return $('rs-vdisplay-pane');
}

export function isVdisplayPaneVisible(): boolean {
  const pane = paneEl();
  return Boolean(pane && !pane.hidden);
}

export function isVdisplayMaximized(): boolean {
  return Boolean(paneEl()?.classList.contains('is-maximized'));
}

export function fitVdisplayCanvasToStage(): void {
  const stage = $('rs-vdisplay-stage');
  const canvas = $<HTMLCanvasElement>('rs-vdisplay-canvas');
  if (!stage || !canvas) return;
  const rect = stage.getBoundingClientRect();
  const stageW = rect.width;
  const stageH = rect.height;
  const srcW = canvas.width;
  const srcH = canvas.height;
  if (stageW <= 0 || stageH <= 0 || srcW <= 0 || srcH <= 0) return;
  const scale = Math.min(stageW / srcW, stageH / srcH);
  if (!Number.isFinite(scale) || scale <= 0) return;
  canvas.style.width = `${Math.max(1, Math.floor(srcW * scale))}px`;
  canvas.style.height = `${Math.max(1, Math.floor(srcH * scale))}px`;
}

function maxDockedHeightPx(pane: HTMLElement): number {
  const parentH = pane.parentElement?.clientHeight || globalThis.innerHeight || 720;
  return Math.max(VDISPLAY_MIN_HEIGHT_PX + 40, parentH - 44);
}

export function applySavedVdisplayPaneHeight(pane: HTMLElement): void {
  try {
    const raw = globalThis.localStorage?.getItem(VDISPLAY_PANE_HEIGHT_KEY);
    if (!raw) return;
    const parsed = Number.parseInt(raw, 10);
    if (Number.isFinite(parsed) && parsed >= VDISPLAY_MIN_HEIGHT_PX) {
      const clamped = Math.min(parsed, maxDockedHeightPx(pane));
      pane.style.setProperty('--rs-vdisplay-pane-h', `${clamped}px`);
    }
  } catch { /* ignore storage errors */ }
}

export function setVdisplayPaneMaximized(pane: HTMLElement, maximized: boolean): void {
  pane.classList.toggle('is-maximized', maximized);
  pane.closest('.rs-main')?.classList.toggle('is-vdisplay-maximized', maximized);
  const btn = $('rs-vdisplay-max-btn');
  if (btn) {
    btn.setAttribute('aria-pressed', maximized ? 'true' : 'false');
    btn.title = maximized ? 'Restore bottom pane' : 'Maximize to full screen';
    btn.setAttribute(
      'aria-label',
      maximized ? 'Restore Virtual Browser to bottom pane' : 'Maximize Virtual Browser',
    );
    const maxIcon = btn.querySelector<HTMLElement>('.rs-vdisplay-icon-max');
    const minIcon = btn.querySelector<HTMLElement>('.rs-vdisplay-icon-min');
    if (maxIcon) maxIcon.hidden = maximized;
    if (minIcon) minIcon.hidden = !maximized;
  }
  fitVdisplayCanvasToStage();
}

export function hideVdisplayPaneElement(): void {
  const pane = paneEl();
  if (!pane) return;
  setVdisplayPaneMaximized(pane, false);
  pane.hidden = true;
}

export function syncVdisplayLiveButton(live: boolean): void {
  $('rs-vdisplay-btn')?.classList.toggle('is-vdisplay-live', live);
}

export function bindVdisplayPaneResizer(pane: HTMLElement, resizer: HTMLElement): void {
  const applyHeight = (px: number, persist: boolean): void => {
    const clamped = Math.max(
      VDISPLAY_MIN_HEIGHT_PX,
      Math.min(Math.round(px), maxDockedHeightPx(pane)),
    );
    pane.style.setProperty('--rs-vdisplay-pane-h', `${clamped}px`);
    resizer.setAttribute('aria-valuenow', String(clamped));
    if (persist) {
      try {
        globalThis.localStorage?.setItem(VDISPLAY_PANE_HEIGHT_KEY, String(clamped));
      } catch { /* ignore storage errors */ }
    }
    fitVdisplayCanvasToStage();
  };

  resizer.addEventListener('dblclick', () => {
    pane.style.removeProperty('--rs-vdisplay-pane-h');
    try {
      globalThis.localStorage?.removeItem(VDISPLAY_PANE_HEIGHT_KEY);
    } catch { /* ignore storage errors */ }
    fitVdisplayCanvasToStage();
  });

  resizer.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key !== 'ArrowUp' && ev.key !== 'ArrowDown') return;
    ev.preventDefault();
    const cur = pane.getBoundingClientRect().height || 420;
    applyHeight(cur + (ev.key === 'ArrowUp' ? 32 : -32), true);
  });

  resizer.addEventListener('pointerdown', (ev: PointerEvent) => {
    if (ev.button !== 0 || pane.classList.contains('is-maximized')) return;
    ev.preventDefault();
    const startY = ev.clientY;
    const startH = pane.getBoundingClientRect().height || 420;
    resizer.classList.add('is-dragging');
    resizer.setPointerCapture?.(ev.pointerId);
    let lastH = startH;

    const onMove = (moveEv: PointerEvent): void => {
      lastH = startH + (startY - moveEv.clientY);
      applyHeight(lastH, false);
    };
    const finish = (): void => {
      resizer.classList.remove('is-dragging');
      globalThis.removeEventListener('pointermove', onMove);
      globalThis.removeEventListener('pointerup', finish);
      globalThis.removeEventListener('pointercancel', finish);
      applyHeight(lastH, true);
    };
    globalThis.addEventListener('pointermove', onMove);
    globalThis.addEventListener('pointerup', finish);
    globalThis.addEventListener('pointercancel', finish);
  });
}

export interface VdisplayControlHooks {
  onOpen: () => void;
  onHide: () => void;
  onClose: () => void;
  onNew: () => void;
  onSelect: (displayId: string) => void;
  onControl: (mode: 'human_control' | 'paused' | 'agent_autonomous') => void;
  onKill: () => void;
  onHistory: (direction: 'back' | 'forward' | 'reload') => void;
  onSubmitUrl: (rawUrl: string) => void;
}

export function resetVdisplayPaneForTest(): void {
  stageResizeObserver?.disconnect();
  stageResizeObserver = null;
  if (docEscapeHandler) {
    if (typeof document !== 'undefined') document.removeEventListener('keydown', docEscapeHandler);
    docEscapeHandler = null;
  }
  if (docShortcutHandler) {
    if (typeof document !== 'undefined') {
      document.removeEventListener('keydown', docShortcutHandler);
    }
    docShortcutHandler = null;
  }
  hideVirtualBrowserHook = null;
}

export function bindVdisplayShortcut(onToggle: () => void): void {
  if (docShortcutHandler) document.removeEventListener('keydown', docShortcutHandler);
  docShortcutHandler = (ev: KeyboardEvent) => {
    if (
      ev.defaultPrevented || ev.isComposing || !ev.altKey || ev.shiftKey || ev.ctrlKey ||
      ev.metaKey || ev.key.toLowerCase() !== 'b'
    ) {
      return;
    }
    const target = ev.target as HTMLElement | null;
    if (target?.closest?.('#rs-pty-pane')) return;
    ev.preventDefault();
    onToggle();
  };
  document.addEventListener('keydown', docShortcutHandler);
}

export function bindVdisplayControls(pane: HTMLElement | null, hooks: VdisplayControlHooks): void {
  const btn = $('rs-vdisplay-btn');
  if (btn) btn.onclick = hooks.onOpen;
  const resizer = $('rs-vdisplay-resizer');
  if (pane && resizer) bindVdisplayPaneResizer(pane, resizer);
  const hideBtn = $('rs-vdisplay-hide-btn');
  if (hideBtn) hideBtn.onclick = hooks.onHide;
  const maxBtn = $('rs-vdisplay-max-btn');
  if (maxBtn && pane) {
    maxBtn.onclick = () => setVdisplayPaneMaximized(pane, !isVdisplayMaximized());
  }
  const closeBtn = $('rs-vdisplay-close-btn');
  if (closeBtn) closeBtn.onclick = hooks.onClose;
  if (docEscapeHandler) document.removeEventListener('keydown', docEscapeHandler);
  docEscapeHandler = (ev: KeyboardEvent) => {
    if (
      ev.key === 'Escape' && pane && isVdisplayMaximized() &&
      !document.querySelector('dialog[open]')
    ) {
      ev.preventDefault();
      setVdisplayPaneMaximized(pane, false);
    }
  };
  document.addEventListener('keydown', docEscapeHandler);
  const stage = $('rs-vdisplay-stage');
  stageResizeObserver?.disconnect();
  if (stage && typeof ResizeObserver === 'function') {
    stageResizeObserver = new ResizeObserver(() => fitVdisplayCanvasToStage());
    stageResizeObserver.observe(stage);
  }
  const newBtn = $('rs-vdisplay-new-btn');
  if (newBtn) newBtn.onclick = hooks.onNew;
  const launchCta = $('rs-vdisplay-launch-cta');
  if (launchCta) launchCta.onclick = hooks.onNew;
  const sel = $<HTMLSelectElement>('rs-vdisplay-select');
  if (sel) sel.onchange = () => sel.value && hooks.onSelect(sel.value);
  const takeBtn = $('rs-vdisplay-take-btn');
  if (takeBtn) takeBtn.onclick = () => hooks.onControl('human_control');
  const pauseBtn = $('rs-vdisplay-pause-btn');
  if (pauseBtn) pauseBtn.onclick = () => hooks.onControl('paused');
  const handbackBtn = $('rs-vdisplay-handback-btn');
  if (handbackBtn) handbackBtn.onclick = () => hooks.onControl('agent_autonomous');
  const killBtn = $('rs-vdisplay-kill-btn');
  if (killBtn) killBtn.onclick = hooks.onKill;
  for (
    const [id, direction] of [
      ['rs-vdisplay-back', 'back'],
      ['rs-vdisplay-fwd', 'forward'],
      ['rs-vdisplay-reload', 'reload'],
    ] as const
  ) {
    const el = $(id);
    if (el) el.onclick = () => hooks.onHistory(direction);
  }
  const urlForm = $<HTMLFormElement>('rs-vdisplay-url-form');
  if (urlForm) {
    urlForm.onsubmit = (ev: SubmitEvent) => {
      ev.preventDefault();
      hooks.onSubmitUrl($<HTMLInputElement>('rs-vdisplay-url')?.value.trim() ?? '');
    };
  }
}
