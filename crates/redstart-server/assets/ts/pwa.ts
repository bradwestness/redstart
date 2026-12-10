/** PWA service worker registration, install prompt handling, and dynamic theme-color sync. */
import { $, getBasePrefix } from '@rs/dom';

interface BeforeInstallPromptEvent extends Event {
  prompt(): Promise<void>;
  readonly userChoice: Promise<{ outcome: 'accepted' | 'dismissed'; platform: string }>;
}

const THEME_COLOR_DARK = '#14171d';
const THEME_COLOR_LIGHT = '#f8f9fb';

let deferredInstallPrompt: BeforeInstallPromptEvent | null = null;
let pwaInitialized = false;
let themeObserver: MutationObserver | null = null;

function isStandaloneMode(): boolean {
  if (typeof globalThis.matchMedia === 'function') {
    if (globalThis.matchMedia('(display-mode: standalone)').matches) return true;
  }
  const nav = globalThis.navigator as (Navigator & { standalone?: boolean }) | undefined;
  return Boolean(nav?.standalone);
}

export function syncThemeColorMeta(): void {
  if (typeof document === 'undefined') return;
  const meta = $<HTMLMetaElement>('rs-theme-color');
  if (!meta) return;
  const eff = document.documentElement?.getAttribute('data-theme');
  meta.setAttribute('content', eff === 'light' ? THEME_COLOR_LIGHT : THEME_COLOR_DARK);
}

function updateInstallButtonUi(): void {
  const row = $('rs-pref-pwa-row');
  const btn = $<HTMLButtonElement>('rs-pref-pwa-install');
  const badge = $('rs-pref-pwa-badge');
  if (!row || !btn) return;
  if (isStandaloneMode()) {
    row.hidden = false;
    btn.hidden = true;
    if (badge) badge.textContent = 'Installed';
    return;
  }
  if (deferredInstallPrompt) {
    row.hidden = false;
    btn.hidden = false;
    if (badge) badge.textContent = 'Ready';
  } else {
    row.hidden = true;
    btn.hidden = true;
  }
}

export async function triggerPwaInstall(): Promise<'accepted' | 'dismissed' | 'unavailable'> {
  const promptEv = deferredInstallPrompt;
  if (!promptEv) return 'unavailable';
  const btn = $<HTMLButtonElement>('rs-pref-pwa-install');
  if (btn) btn.disabled = true;
  try {
    await promptEv.prompt();
    const choice = await promptEv.userChoice;
    deferredInstallPrompt = null;
    updateInstallButtonUi();
    return choice.outcome;
  } catch {
    deferredInstallPrompt = null;
    updateInstallButtonUi();
    return 'dismissed';
  } finally {
    if (btn) btn.disabled = false;
  }
}

export function registerPwaServiceWorker(): void {
  const nav = globalThis.navigator;
  if (!nav || !('serviceWorker' in nav) || !nav.serviceWorker?.register) return;
  const basePrefix = getBasePrefix();
  const swUrl = `${basePrefix}/sw.js`;
  const scope = basePrefix ? `${basePrefix}/` : '/';
  nav.serviceWorker.register(swUrl, { scope }).catch(() => {
    // Ignore registration errors on non-HTTPS origins or restricted browsers.
  });
}

export function initPwa(): void {
  syncThemeColorMeta();
  if (pwaInitialized) {
    updateInstallButtonUi();
    return;
  }
  pwaInitialized = true;

  registerPwaServiceWorker();

  if (
    typeof MutationObserver !== 'undefined' && typeof document !== 'undefined' &&
    document.documentElement
  ) {
    themeObserver = new MutationObserver(() => syncThemeColorMeta());
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });
  }

  if (typeof globalThis.addEventListener === 'function') {
    globalThis.addEventListener('beforeinstallprompt', (ev: Event) => {
      ev.preventDefault();
      deferredInstallPrompt = ev as BeforeInstallPromptEvent;
      updateInstallButtonUi();
    });
    globalThis.addEventListener('appinstalled', () => {
      deferredInstallPrompt = null;
      const badge = $('rs-pref-pwa-badge');
      if (badge) badge.textContent = 'Installed';
      const btn = $<HTMLButtonElement>('rs-pref-pwa-install');
      if (btn) btn.hidden = true;
    });
  }

  const installBtn = $<HTMLButtonElement>('rs-pref-pwa-install');
  if (installBtn) {
    installBtn.addEventListener('click', () => {
      void triggerPwaInstall();
    });
  }

  updateInstallButtonUi();
}

export function resetPwaStateForTests(): void {
  deferredInstallPrompt = null;
  pwaInitialized = false;
  themeObserver?.disconnect();
  themeObserver = null;
}
