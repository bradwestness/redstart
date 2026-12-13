/** Lazy vendored `xterm.js` + `addon-fit` asset loader and Redstart Dark/Light terminal themes. */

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

export function ensureXtermLoaded(dlg: HTMLDialogElement): Promise<void> {
  if (xtermLoadPromise) return xtermLoadPromise;
  const cssUrl = dlg.dataset.xtermCss || '';
  const jsUrl = dlg.dataset.xtermJs || '';
  const fitUrl = dlg.dataset.xtermFitJs || '';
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
