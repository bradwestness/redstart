/** Lazy vendored `xterm.js` + `addon-fit` asset loader and Redstart Dark/Light terminal themes. */

import { $ } from '@rs/dom';

export const MAX_SUGGESTED_COMMAND_CHARS = 2048;

function isUnsafeTerminalCodePoint(cp: number): boolean {
  return (
    cp <= 0x1f || cp === 0x7f || (cp >= 0x80 && cp <= 0x9f) ||
    cp === 0x00ad || cp === 0x034f || cp === 0x061c ||
    (cp >= 0x200b && cp <= 0x200f) || cp === 0x2028 || cp === 0x2029 ||
    (cp >= 0x202a && cp <= 0x202e) || (cp >= 0x2060 && cp <= 0x2064) ||
    (cp >= 0x2066 && cp <= 0x2069) || cp === 0xfeff || (cp >= 0xe0000 && cp <= 0xe007f)
  );
}

/** Strips C0/DEL/C1/line-separator/bidi controls so suggested commands can never auto-execute. */
export function sanitizeSuggestedCommand(raw: string): string | null {
  let out = '';
  let count = 0;
  for (const ch of raw) {
    const cp = ch.codePointAt(0);
    if (cp === undefined || isUnsafeTerminalCodePoint(cp)) continue;
    out += ch;
    count += 1;
    if (count >= MAX_SUGGESTED_COMMAND_CHARS) break;
  }
  const trimmed = out.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export interface XtermDisposable {
  dispose(): void;
}

export interface XtermParser {
  registerOscHandler(
    ident: number,
    callback: (data: string) => boolean | Promise<boolean>,
  ): XtermDisposable;
}

export interface XtermInstance {
  cols: number;
  rows: number;
  options: Record<string, unknown>;
  parser: XtermParser;
  loadAddon(addon: XtermFitAddon): void;
  open(parent: HTMLElement): void;
  focus(): void;
  clear(): void;
  reset(): void;
  write(data: string | Uint8Array): void;
  onData(cb: (data: string) => void): XtermDisposable;
  dispose(): void;
}

export interface XtermFitAddon {
  fit(): void;
  dispose(): void;
}

export interface XtermWindow extends Window {
  Terminal?: new (opts?: Record<string, unknown>) => XtermInstance;
  FitAddon?: { FitAddon?: new () => XtermFitAddon };
}

export const PTY_DARK_THEME: Record<string, string> = {
  background: '#0d1016',
  foreground: '#e6edf3',
  cursor: '#f97316',
  cursorAccent: '#0d1016',
  selectionBackground: 'rgba(249, 115, 22, 0.28)',
  black: '#1c212b',
  red: '#f87171',
  green: '#34d399',
  yellow: '#fbbf24',
  blue: '#60a5fa',
  magenta: '#c084fc',
  cyan: '#22d3ee',
  white: '#e6edf3',
  brightBlack: '#6b7280',
  brightRed: '#fca5a5',
  brightGreen: '#6ee7b7',
  brightYellow: '#fde68a',
  brightBlue: '#93c5fd',
  brightMagenta: '#d8b4fe',
  brightCyan: '#67e8f9',
  brightWhite: '#ffffff',
};

export const PTY_LIGHT_THEME: Record<string, string> = {
  background: '#f8f9fb',
  foreground: '#181c24',
  cursor: '#ea580c',
  cursorAccent: '#f8f9fb',
  selectionBackground: 'rgba(234, 88, 12, 0.22)',
  black: '#1f2937',
  red: '#dc2626',
  green: '#059669',
  yellow: '#b45309',
  blue: '#2563eb',
  magenta: '#7c3aed',
  cyan: '#0891b2',
  white: '#f3f4f6',
  brightBlack: '#6b7280',
  brightRed: '#ef4444',
  brightGreen: '#10b981',
  brightYellow: '#d97706',
  brightBlue: '#3b82f6',
  brightMagenta: '#8b5cf6',
  brightCyan: '#06b6d4',
  brightWhite: '#ffffff',
};

let xtermLoadPromise: Promise<void> | null = null;

function loadStylesheetOnce(href: string): Promise<void> {
  if (!href || document.querySelector(`link[data-rs-xterm-css="1"]`)) {
    return Promise.resolve();
  }
  const { promise, resolve, reject } = Promise.withResolvers<void>();
  const link = document.createElement('link');
  link.rel = 'stylesheet';
  link.href = href;
  link.dataset.rsXtermCss = '1';
  link.onload = () => resolve();
  link.onerror = () => {
    link.remove();
    reject(new Error('Failed to load xterm stylesheet'));
  };
  document.head.appendChild(link);
  return promise;
}

function loadScriptOnce(src: string, marker: string): Promise<void> {
  if (!src || document.querySelector(`script[${marker}="1"]`)) {
    return Promise.resolve();
  }
  const { promise, resolve, reject } = Promise.withResolvers<void>();
  const script = document.createElement('script');
  script.src = src;
  script.async = false;
  script.setAttribute(marker, '1');
  script.onload = () => resolve();
  script.onerror = () => {
    script.remove();
    reject(new Error(`Failed to load ${src}`));
  };
  document.head.appendChild(script);
  return promise;
}

export function ensureXtermLoaded(host: HTMLElement): Promise<void> {
  if (xtermLoadPromise) return xtermLoadPromise;
  const cssUrl = host.dataset.xtermCss || '';
  const jsUrl = host.dataset.xtermJs || '';
  const fitUrl = host.dataset.xtermFitJs || '';
  xtermLoadPromise = Promise.all([
    loadStylesheetOnce(cssUrl),
    loadScriptOnce(jsUrl, 'data-rs-xterm-js').then(() =>
      loadScriptOnce(fitUrl, 'data-rs-xterm-fit')
    ),
  ]).then(() => {
    const win = globalThis as unknown as XtermWindow;
    if (!win.Terminal || !win.FitAddon?.FitAddon) {
      document.querySelector('script[data-rs-xterm-js="1"]')?.remove();
      document.querySelector('script[data-rs-xterm-fit="1"]')?.remove();
      xtermLoadPromise = null;
      throw new Error('xterm.js failed to initialize');
    }
  }).catch((err) => {
    xtermLoadPromise = null;
    throw err;
  });
  return xtermLoadPromise;
}

const PTY_PANE_HEIGHT_KEY = 'rs_pty_pane_height';
const PTY_MIN_HEIGHT_PX = 180;

function maxDockedHeightPx(pane: HTMLElement): number {
  const parentH = pane.parentElement?.clientHeight || globalThis.innerHeight || 720;
  return Math.max(PTY_MIN_HEIGHT_PX + 40, parentH - 44);
}

export function applySavedPtyPaneHeight(pane: HTMLElement): void {
  try {
    const raw = localStorage.getItem(PTY_PANE_HEIGHT_KEY);
    if (!raw) return;
    const parsed = Number.parseInt(raw, 10);
    if (Number.isFinite(parsed) && parsed >= PTY_MIN_HEIGHT_PX) {
      const clamped = Math.min(parsed, maxDockedHeightPx(pane));
      pane.style.setProperty('--rs-pty-pane-h', `${clamped}px`);
    }
  } catch {
    // ignore storage errors
  }
}

export function setPtyPaneMaximized(
  pane: HTMLElement,
  maximized: boolean,
  onLayoutChanged?: () => void,
): void {
  pane.classList.toggle('is-maximized', maximized);
  pane.closest('.rs-main')?.classList.toggle('is-pty-maximized', maximized);
  const btn = document.getElementById('rs-pty-max-btn');
  if (btn) {
    btn.setAttribute('aria-pressed', maximized ? 'true' : 'false');
    btn.title = maximized ? 'Restore bottom pane' : 'Maximize to full screen';
    btn.setAttribute(
      'aria-label',
      maximized ? 'Restore Private Shell to bottom pane' : 'Maximize Private Shell',
    );
    const maxIcon = btn.querySelector<HTMLElement>('.rs-pty-icon-max');
    const minIcon = btn.querySelector<HTMLElement>('.rs-pty-icon-min');
    if (maxIcon) maxIcon.hidden = maximized;
    if (minIcon) minIcon.hidden = !maximized;
  }
  onLayoutChanged?.();
}

export interface MountedXterm {
  term: XtermInstance;
  fitAddon: XtermFitAddon;
  dispose: () => void;
}

export function mountXtermInstance(
  stage: HTMLElement,
  onData: (data: string) => void,
  onResize: (cols: number, rows: number) => void,
): MountedXterm {
  const win = globalThis as unknown as XtermWindow;
  if (!win.Terminal || !win.FitAddon?.FitAddon) {
    throw new Error('xterm.js not loaded');
  }
  const theme = document.documentElement.dataset.theme === 'light'
    ? PTY_LIGHT_THEME
    : PTY_DARK_THEME;
  const term = new win.Terminal({
    cursorBlink: true,
    convertEol: false,
    fontFamily:
      '"Redstart Monaspace Neon", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace',
    fontSize: 13.5,
    lineHeight: 1.25,
    scrollback: 2000,
    theme,
  });
  const fitAddon = new win.FitAddon.FitAddon();
  term.loadAddon(fitAddon);
  // Defense-in-depth: swallow OSC 52 clipboard read queries (`?`) on the browser side too.
  const osc52 = term.parser.registerOscHandler(52, (data: string) => {
    const parts = data.split(';');
    return (parts[1] ?? '').trim() === '?';
  });
  stage.innerHTML = '';
  term.open(stage);
  fitAddon.fit();
  const dataSub = term.onData(onData);
  const observer = new ResizeObserver(() => {
    fitAddon.fit();
    onResize(term.cols, term.rows);
  });
  observer.observe(stage);
  return {
    term,
    fitAddon,
    dispose: () => {
      observer.disconnect();
      dataSub.dispose();
      osc52.dispose();
      fitAddon.dispose();
      term.dispose();
      stage.innerHTML = '';
    },
  };
}

export function setPtyStatus(
  label: string,
  kind: 'idle' | 'connecting' | 'connected' | 'error',
): void {
  const el = document.getElementById('rs-pty-status');
  if (!el) return;
  el.textContent = label;
  el.dataset.state = kind;
}

export function setPtyDimsLabel(cols: number, rows: number): void {
  const el = document.getElementById('rs-pty-dims');
  if (el) el.textContent = `${cols}×${rows}`;
}

export function hidePtyCloseConfirm(): void {
  const bar = document.getElementById('rs-pty-close-confirm');
  if (bar) bar.hidden = true;
}

export function showPtyCloseConfirm(procName: string): boolean {
  const bar = document.getElementById('rs-pty-close-confirm');
  const msg = document.getElementById('rs-pty-close-confirm-msg');
  if (!bar || !msg) return false;
  msg.textContent = `Running process (${procName}) will be terminated if you close Private Shell.`;
  bar.hidden = false;
  (document.getElementById('rs-pty-close-force-btn') as HTMLButtonElement | null)?.focus();
  return true;
}

export function syncPtySuggestionButtons(connected: boolean): void {
  const insertBtn = document.getElementById('rs-pty-suggest-insert-btn') as
    | HTMLButtonElement
    | null;
  const runBtn = document.getElementById('rs-pty-suggest-run-btn') as HTMLButtonElement | null;
  if (insertBtn) insertBtn.disabled = !connected;
  if (runBtn) runBtn.disabled = !connected;
}

export function renderPtySuggestionBar(
  cleanCmd: string | null,
  cleanReason: string | null,
  connected: boolean,
): void {
  const bar = document.getElementById('rs-pty-suggest-bar');
  const cmdEl = document.getElementById('rs-pty-suggest-cmd');
  const reasonEl = document.getElementById('rs-pty-suggest-reason');
  if (!bar || !cmdEl) return;
  if (!cleanCmd) {
    bar.hidden = true;
    return;
  }
  cmdEl.textContent = cleanCmd;
  if (reasonEl) {
    reasonEl.textContent = cleanReason || '';
    reasonEl.hidden = !cleanReason;
  }
  syncPtySuggestionButtons(connected);
  bar.hidden = false;
}

export function bindPtyPaneResizer(
  pane: HTMLElement,
  resizer: HTMLElement,
  onLayoutChanged?: () => void,
): void {
  const applyHeight = (px: number, persist: boolean): void => {
    const clamped = Math.max(PTY_MIN_HEIGHT_PX, Math.min(Math.round(px), maxDockedHeightPx(pane)));
    pane.style.setProperty('--rs-pty-pane-h', `${clamped}px`);
    resizer.setAttribute('aria-valuenow', String(clamped));
    if (persist) {
      try {
        localStorage.setItem(PTY_PANE_HEIGHT_KEY, String(clamped));
      } catch {
        // ignore storage errors
      }
    }
    onLayoutChanged?.();
  };

  resizer.addEventListener('dblclick', () => {
    pane.style.removeProperty('--rs-pty-pane-h');
    try {
      localStorage.removeItem(PTY_PANE_HEIGHT_KEY);
    } catch {
      // ignore storage errors
    }
    onLayoutChanged?.();
  });

  resizer.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key !== 'ArrowUp' && ev.key !== 'ArrowDown') return;
    ev.preventDefault();
    const cur = pane.getBoundingClientRect().height || 300;
    applyHeight(cur + (ev.key === 'ArrowUp' ? 32 : -32), true);
  });

  resizer.addEventListener('pointerdown', (ev: PointerEvent) => {
    if (ev.button !== 0 || pane.classList.contains('is-maximized')) return;
    ev.preventDefault();
    const startY = ev.clientY;
    const startH = pane.getBoundingClientRect().height || 300;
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

export function ensureMountedXterm(
  existing: MountedXterm | null,
  stage: HTMLElement,
  onData: (data: string) => void,
  onResize: (cols: number, rows: number) => void,
): MountedXterm {
  if (existing) {
    existing.term.options.theme = document.documentElement.dataset.theme === 'light'
      ? PTY_LIGHT_THEME
      : PTY_DARK_THEME;
    existing.fitAddon.fit();
    return existing;
  }
  const created = mountXtermInstance(stage, onData, onResize);
  setPtyDimsLabel(created.term.cols, created.term.rows);
  return created;
}

export interface PrivateShellControlHooks {
  onOpen: () => void;
  onHide: () => void;
  onRequestClose: () => void;
  onForceClose: () => void;
  onClear: () => void;
  onReconnect: () => void;
  onSendSuggested: (suffix: string) => void;
  onDismissSuggested: () => void;
  onLayoutChanged: () => void;
  onFocusTerminal: () => void;
  onWakeReconnect: () => void;
  hasRunningForegroundJob: () => boolean;
}

export function bindPrivateShellControls(pane: HTMLElement, hooks: PrivateShellControlHooks): void {
  syncPtySuggestionButtons(false);
  const resizer = $('rs-pty-resizer');
  if (resizer) bindPtyPaneResizer(pane, resizer, hooks.onLayoutChanged);
  pane.addEventListener('keydown', (ev) => {
    if (ev.ctrlKey && ev.shiftKey && ev.key.toLowerCase() === 'q') {
      ev.preventDefault();
      hooks.onRequestClose();
    } else if (ev.key === 'Escape') {
      const confirmBar = $('rs-pty-close-confirm');
      if (confirmBar && !confirmBar.hidden) {
        ev.preventDefault();
        hidePtyCloseConfirm();
        hooks.onFocusTerminal();
      }
    }
  });
  globalThis.addEventListener('beforeunload', (ev: BeforeUnloadEvent) => {
    if (hooks.hasRunningForegroundJob()) ev.preventDefault();
  });
  globalThis.addEventListener('online', () => hooks.onWakeReconnect());
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') hooks.onWakeReconnect();
  });
  $('rs-pty-btn')?.addEventListener('click', () => hooks.onOpen());
  $('rs-pty-hide-btn')?.addEventListener('click', () => hooks.onHide());
  $('rs-pty-close-btn')?.addEventListener('click', () => hooks.onRequestClose());
  $('rs-pty-close-keep-btn')?.addEventListener('click', () => {
    hidePtyCloseConfirm();
    hooks.onFocusTerminal();
  });
  $('rs-pty-close-force-btn')?.addEventListener('click', () => hooks.onForceClose());
  $('rs-pty-max-btn')?.addEventListener('click', () => {
    const next = !pane.classList.contains('is-maximized');
    setPtyPaneMaximized(pane, next, () => {
      hooks.onLayoutChanged();
      hooks.onFocusTerminal();
    });
  });
  $('rs-pty-clear-btn')?.addEventListener('click', () => {
    hooks.onClear();
    hooks.onFocusTerminal();
  });
  $('rs-pty-reconnect-btn')?.addEventListener('click', () => hooks.onReconnect());
  $('rs-pty-suggest-insert-btn')?.addEventListener('click', () => hooks.onSendSuggested(''));
  $('rs-pty-suggest-run-btn')?.addEventListener('click', () => hooks.onSendSuggested('\r'));
  $('rs-pty-suggest-dismiss-btn')?.addEventListener('click', () => {
    hooks.onDismissSuggested();
    hooks.onFocusTerminal();
  });
}

export function hidePtyPaneElement(): void {
  const pane = $('rs-pty-pane');
  if (!pane) return;
  setPtyPaneMaximized(pane, false);
  pane.hidden = true;
}
