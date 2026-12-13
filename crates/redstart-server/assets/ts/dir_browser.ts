/** New Session directory browser, live path autocomplete, and recent-directory chips. */
import { $, escapeHtml, getBasePrefix, getShellEl, isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';

interface HtmxApi {
  ajax: (
    method: string,
    url: string,
    opts: { source?: string | Element; target: string; swap: string },
  ) => void;
  trigger?: (elt: Element | string, eventName: string) => boolean;
}

interface HtmxBeforeRequestEvent extends Event {
  detail?: {
    target?: { id?: string } | null;
    xhr?: object | null;
  };
}

interface HtmxBeforeSwapEvent extends Event {
  detail?: {
    target?: { id?: string } | null;
    serverResponse?: string;
    shouldSwap?: boolean;
    xhr?: object | null;
  };
}

interface HtmxAfterSwapEvent extends Event {
  detail?: {
    target?: { id?: string } | null;
    xhr?: object | null;
  };
}

interface ClosestCapable {
  closest: (selector: string) => HTMLElement | null;
}

function closestElement(target: EventTarget | null, selector: string): HTMLElement | null {
  if (!isRecord(target) || typeof target.closest !== 'function') return null;
  return (target as unknown as ClosestCapable).closest(selector);
}

let dirBrowserDelegated = false;
let dirControlsBound = false;
let activeDirHostId: string | null = null;
let dirInputTimer: ReturnType<typeof setTimeout> | null = null;
let dirRequestSeq = 0;
let dirRequestSeqByXhr = new WeakMap<object, number>();

function clearDirInputTimer(): void {
  if (dirInputTimer !== null) {
    clearTimeout(dirInputTimer);
    dirInputTimer = null;
  }
}

function abortInFlightDirRequests(
  listEl: HTMLElement | null,
  htmx?: HtmxApi,
  exclude?: EventTarget | null,
): void {
  if (!listEl || !htmx?.trigger) return;
  if (exclude !== listEl) htmx.trigger(listEl, 'htmx:abort');
  for (const row of listEl.querySelectorAll('.rs-dir-row')) {
    if (row !== exclude) htmx.trigger(row, 'htmx:abort');
  }
}

function resetDirBrowserView(
  currentPath: string,
  message: string,
  hostId: string | null,
): void {
  state.dirListing = null;
  const listEl = $('rs-dir-list');
  if (listEl) {
    listEl.innerHTML = `<div class="rs-muted" style="padding:0.55rem 0.65rem;font-size:0.78rem;">${
      escapeHtml(message)
    }</div>`;
  }
  const curEl = $('rs-dir-current');
  if (curEl) {
    curEl.textContent = currentPath.trim() || '/';
    curEl.title = curEl.textContent;
    curEl.dataset.parentDir = '';
    curEl.dataset.hostId = hostId || '';
  }
  const upBtn = $<HTMLButtonElement>('rs-dir-up-btn');
  if (upBtn) {
    upBtn.disabled = true;
    upBtn.onclick = null;
  }
}

export function resetDirBrowserForTest(): void {
  clearDirInputTimer();
  dirBrowserDelegated = false;
  dirControlsBound = false;
  activeDirHostId = null;
  dirRequestSeq = 0;
  dirRequestSeqByXhr = new WeakMap<object, number>();
}

export function bindNewSessionDirControls(
  getHostId: () => string | null,
  isHostOnline: () => boolean,
): void {
  if (dirControlsBound) return;
  dirControlsBound = true;
  const cwdInp = $<HTMLInputElement>('rs-new-cwd-input');
  $('rs-dir-home-btn')?.addEventListener('click', () => {
    if (!isHostOnline()) return;
    if (cwdInp) {
      cwdInp.value = '~';
      cwdInp.dispatchEvent(new Event('change'));
    }
    loadDirSuggestions('~', getHostId());
  });
  cwdInp?.addEventListener('input', () => {
    clearDirInputTimer();
    if (!isHostOnline()) return;
    dirInputTimer = setTimeout(() => {
      dirInputTimer = null;
      if (!isHostOnline()) return;
      loadDirSuggestions(cwdInp.value, getHostId());
    }, 120);
  });
  cwdInp?.addEventListener('keydown', (ev: KeyboardEvent) => {
    const top = state.dirListing?.entries?.[0];
    if (ev.key !== 'Tab' || !top || !isHostOnline()) return;
    ev.preventDefault();
    cwdInp.value = top.path;
    cwdInp.dispatchEvent(new Event('change'));
    loadDirSuggestions(top.path, getHostId());
  });
}

export function getActiveDirHostId(): string | null {
  return activeDirHostId;
}

export function extractResponseDirHostId(html: string): string | null {
  const m = html.match(/id="rs-dir-current"[^>]*data-host-id="([^"]*)"/);
  return m ? m[1] ?? '' : null;
}

export function ensureDirBrowserDelegation(): void {
  if (dirBrowserDelegated) return;
  const listEl = $('rs-dir-list');
  if (!listEl) return;
  dirBrowserDelegated = true;
  listEl.addEventListener('click', (ev: Event) => {
    const row = closestElement(ev.target, 'button.rs-dir-row[data-dir-path]');
    if (row && !(row as HTMLButtonElement).disabled) {
      const inp = $<HTMLInputElement>('rs-new-cwd-input');
      if (inp) {
        inp.value = row.dataset.dirPath || '';
        inp.dispatchEvent(new Event('change'));
      }
    }
  });
  listEl.addEventListener('dblclick', (ev: Event) => {
    const row = closestElement(ev.target, 'button.rs-dir-row[data-dir-path]');
    if (row && !(row as HTMLButtonElement).disabled) {
      const inp = $<HTMLInputElement>('rs-new-cwd-input');
      if (inp) {
        inp.value = row.dataset.dirPath || '';
        inp.dispatchEvent(new Event('change'));
      }
      $<HTMLFormElement>('rs-new-session-form')?.requestSubmit();
    }
  });
  if (typeof document !== 'undefined' && document.body) {
    document.body.addEventListener('htmx:beforeRequest', (ev: Event) => {
      const detail = (ev as HtmxBeforeRequestEvent).detail;
      if (!detail?.target || detail.target.id !== 'rs-dir-list') return;
      const htmx = (globalThis as { htmx?: HtmxApi }).htmx;
      if (ev.target !== listEl) {
        abortInFlightDirRequests(listEl, htmx, ev.target);
      }
      dirRequestSeq += 1;
      if (detail.xhr && typeof detail.xhr === 'object') {
        dirRequestSeqByXhr.set(detail.xhr, dirRequestSeq);
      }
    });
    document.body.addEventListener('htmx:beforeSwap', (ev: Event) => {
      const detail = (ev as HtmxBeforeSwapEvent).detail;
      if (!detail?.target || detail.target.id !== 'rs-dir-list') return;
      if (detail.xhr && typeof detail.xhr === 'object') {
        if (dirRequestSeqByXhr.get(detail.xhr) !== dirRequestSeq) {
          detail.shouldSwap = false;
          return;
        }
      }
      const respHost = extractResponseDirHostId(detail.serverResponse || '');
      if (respHost !== null && respHost !== (activeDirHostId || '')) {
        detail.shouldSwap = false;
      }
    });
    document.body.addEventListener('htmx:afterSwap', (ev: Event) => {
      const detail = (ev as HtmxAfterSwapEvent).detail;
      if (!detail?.target || detail.target.id !== 'rs-dir-list') return;
      if (detail.xhr && typeof detail.xhr === 'object') {
        if (dirRequestSeqByXhr.get(detail.xhr) !== dirRequestSeq) return;
      }
      const curEl = $('rs-dir-current');
      const curHost = curEl?.dataset.hostId || '';
      if (curHost !== (activeDirHostId || '')) return;
      const parentDir = curEl?.dataset.parentDir || '';
      const entries = Array.from(
        listEl.querySelectorAll<HTMLButtonElement>('button.rs-dir-row[data-dir-path]'),
      ).map((btn) => ({ path: btn.dataset.dirPath || '' }));
      state.dirListing = {
        current_dir: curEl?.textContent || '/',
        parent_dir: parentDir || null,
        entries,
      };
      const upBtn = $<HTMLButtonElement>('rs-dir-up-btn');
      if (upBtn) {
        upBtn.disabled = !parentDir;
        upBtn.onclick = () => {
          if (!parentDir) return;
          const inp = $<HTMLInputElement>('rs-new-cwd-input');
          if (inp) {
            inp.value = parentDir;
            inp.dispatchEvent(new Event('change'));
          }
          loadDirSuggestions(parentDir, activeDirHostId);
        };
      }
    });
  }
}

export function renderDirBrowserNotice(
  currentPath: string,
  message: string,
  hostId: string | null = null,
): void {
  clearDirInputTimer();
  activeDirHostId = hostId?.trim() || null;
  dirRequestSeq += 1;
  const listEl = $('rs-dir-list');
  const htmx = (globalThis as { htmx?: HtmxApi }).htmx;
  abortInFlightDirRequests(listEl, htmx);
  resetDirBrowserView(currentPath, message, activeDirHostId);
}

export function loadDirSuggestions(rawPath?: string, hostId?: string | null): void {
  clearDirInputTimer();
  ensureDirBrowserDelegation();
  const prevHostId = activeDirHostId;
  if (hostId !== undefined) activeDirHostId = hostId?.trim() || null;
  const hostChanged = activeDirHostId !== prevHostId;
  dirRequestSeq += 1;
  const htmx = (globalThis as { htmx?: HtmxApi }).htmx;
  const listEl = $('rs-dir-list');
  abortInFlightDirRequests(listEl, htmx);
  if (hostChanged) {
    resetDirBrowserView(rawPath || '', 'Loading folders…', activeDirHostId);
  }
  if (!htmx) return;
  const pathQ = encodeURIComponent(rawPath || '');
  const url = activeDirHostId
    ? `${getBasePrefix()}/partials/dirs?host_id=${
      encodeURIComponent(activeDirHostId)
    }&path=${pathQ}`
    : `${getBasePrefix()}/partials/dirs?cwd=${encodeURIComponent(state.cwd)}&path=${pathQ}`;
  htmx.ajax('GET', url, { source: '#rs-dir-list', target: '#rs-dir-list', swap: 'innerHTML' });
}

function normalizeRecentDirKey(raw: string): string {
  return raw
    .trim()
    .replace(/^\/private(?=\/(?:tmp|var|etc)(?:\/|$))/, '')
    .replace(/[\\/]+$/, '');
}

/** Deduplicates recent directory paths (ignoring trailing slashes and macOS /private aliases). */
export function dedupeRecentDirectories(
  rawPaths: readonly (string | null | undefined)[],
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of rawPaths) {
    const cleaned = (raw || '').trim();
    if (!cleaned) continue;
    const key = normalizeRecentDirKey(cleaned) || cleaned;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(cleaned);
  }
  return out;
}

export function renderRecentDirectories(
  rawPaths: readonly (string | null | undefined)[],
  activePath: string,
  hostId: string | null = null,
  allowBrowse = true,
): void {
  const candidates = dedupeRecentDirectories(rawPaths);
  const chips = $('rs-recent-cwds');
  const inp = $<HTMLInputElement>('rs-new-cwd-input');
  if (chips) {
    chips.innerHTML = '';
    for (const dir of candidates.slice(0, 10)) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip rs-mono' + (dir === activePath ? ' active' : '');
      b.textContent = dir.split('/').filter(Boolean).slice(-2).join('/') || dir;
      b.title = dir;
      b.onclick = () => {
        if (inp) {
          inp.value = dir;
          inp.dispatchEvent(new Event('change'));
        }
        if (allowBrowse) loadDirSuggestions(dir, hostId);
      };
      chips.appendChild(b);
    }
  }
  const wrap = $('rs-recent-cwds-wrap');
  if (wrap) wrap.hidden = candidates.length === 0;
}

export function openNewSessionDialog(): void {
  const dlg = $<HTMLDialogElement>('rs-new-session-dialog');
  const inp = $<HTMLInputElement>('rs-new-cwd-input');
  if (!dlg || !inp) return;
  inp.value = state.cwd || '';
  const defaultCwd = getShellEl()?.dataset.defaultCwd;
  renderRecentDirectories(
    [state.cwd, defaultCwd, ...(state.sessions || []).map((s) => s.cwd)],
    state.cwd,
    null,
    true,
  );
  dlg.showModal();
  loadDirSuggestions(inp.value, null);
  document.body?.dispatchEvent(new CustomEvent('rs:new-session-open'));
}

appHooks.openNewSessionDialog = openNewSessionDialog;
