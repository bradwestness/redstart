/** Keyed in-place DOM reconciliation for the unified session list. */
import { lucideSvg } from '@rs/dom';
import {
  buildUnifiedRowParts,
  type FleetSessionHostError,
  renderUnifiedErrorsHtml,
  renderUnifiedErrorsInnerHtml,
  type UnifiedRowParts,
  type UnifiedRowRenderOptions,
  type UnifiedSessionRecord,
} from '@rs/unified_menu_logic';

interface UnifiedRowSnapshot {
  isActive: boolean;
  hostId: string;
  sessionId: string;
  agentId: string;
  isSelf: string;
  pinned: string;
  archived: string;
  hostUrl: string;
  cwd: string;
  parts: UnifiedRowParts;
}

export type UnifiedListEntry =
  | { readonly kind: 'header'; readonly group: 'live' | 'recent'; readonly label: string }
  | {
    readonly kind: 'row';
    readonly item: UnifiedSessionRecord;
    readonly opts: UnifiedRowRenderOptions;
  };

const rowSnapshots = new WeakMap<HTMLElement, UnifiedRowSnapshot>();
const errorSnapshots = new WeakMap<HTMLElement, string>();
const emptySnapshots = new WeakMap<HTMLElement, string>();
const pointerBoundLists = new WeakSet<HTMLElement>();
const pointerPressedLists = new WeakSet<HTMLElement>();
const deferredFlushCallbacks = new WeakMap<HTMLElement, () => void>();

const RELEASE_CAPTURE_OPTS: EventListenerOptions = { capture: true };
const RELEASE_CAPTURE_EVENTS = ['pointerup', 'pointercancel', 'contextmenu'] as const;

function ensurePointerGuard(list: HTMLElement): void {
  if (pointerBoundLists.has(list) || typeof list.addEventListener !== 'function') return;
  pointerBoundLists.add(list);
  list.addEventListener('pointerdown', (ev: PointerEvent) => {
    const pe: Partial<PointerEvent> | undefined = ev;
    if ((typeof pe?.button === 'number' && pe.button !== 0) || pe?.isPrimary === false) return;
    if (pointerPressedLists.has(list) || typeof globalThis.addEventListener !== 'function') return;
    pointerPressedLists.add(list);
    let released = false;
    const release = () => {
      if (released) return;
      released = true;
      if (typeof globalThis.removeEventListener === 'function') {
        for (const type of RELEASE_CAPTURE_EVENTS) {
          globalThis.removeEventListener(type, release, RELEASE_CAPTURE_OPTS);
        }
        globalThis.removeEventListener('blur', release);
      }
      setTimeout(() => {
        pointerPressedLists.delete(list);
        const flush = deferredFlushCallbacks.get(list);
        if (flush) {
          deferredFlushCallbacks.delete(list);
          flush();
        }
      }, 0);
    };
    for (const type of RELEASE_CAPTURE_EVENTS) {
      globalThis.addEventListener(type, release, RELEASE_CAPTURE_OPTS);
    }
    // `blur` does not bubble; keep bubble/target phase so descendant focus shifts
    // (e.g. `#rs-search-input` losing focus on pointerdown) cannot release the guard early.
    globalThis.addEventListener('blur', release);
  });
}

function makeSnapshot(
  item: UnifiedSessionRecord,
  opts: UnifiedRowRenderOptions,
): UnifiedRowSnapshot {
  return {
    isActive: opts.isActive,
    hostId: item.host_id,
    sessionId: item.session_id,
    agentId: item.agent_id,
    isSelf: item.is_self ? '1' : '0',
    pinned: item.pinned ? '1' : '0',
    archived: item.archived ? '1' : '0',
    hostUrl: item.host_web_url,
    cwd: item.cwd ?? '',
    parts: buildUnifiedRowParts(item, opts),
  };
}

function applyRowDataset(
  row: HTMLElement,
  prev: UnifiedRowSnapshot | undefined,
  next: UnifiedRowSnapshot,
): void {
  if (!prev || prev.isActive !== next.isActive) row.classList.toggle('active', next.isActive);
  if (!prev || prev.hostId !== next.hostId) row.dataset.hostId = next.hostId;
  if (!prev || prev.sessionId !== next.sessionId) row.dataset.sessionId = next.sessionId;
  if (!prev || prev.agentId !== next.agentId) row.dataset.agentId = next.agentId;
  if (!prev || prev.isSelf !== next.isSelf) row.dataset.isSelf = next.isSelf;
  if (!prev || prev.pinned !== next.pinned) row.dataset.pinned = next.pinned;
  if (!prev || prev.archived !== next.archived) row.dataset.archived = next.archived;
  if (!prev || prev.hostUrl !== next.hostUrl) row.dataset.hostUrl = next.hostUrl;
  if (!prev || prev.cwd !== next.cwd) row.dataset.cwd = next.cwd;
}

function patchTitleChildren(
  titleEl: HTMLElement,
  titleTextEl: HTMLElement,
  prev: UnifiedRowParts,
  next: UnifiedRowParts,
  pinned: boolean,
): void {
  if (prev.liveRank !== next.liveRank || prev.liveTitle !== next.liveTitle) {
    let dot = titleEl.querySelector<HTMLElement>('.rs-live-dot');
    if (next.liveRank > 0) {
      if (!dot) {
        dot = document.createElement('span');
        dot.className = 'rs-live-dot';
        titleEl.insertBefore(dot, titleEl.firstElementChild);
      }
      dot.classList.toggle('is-live-ok', next.liveRank === 1);
      if (dot.title !== next.liveTitle) dot.title = next.liveTitle;
    } else if (dot) {
      dot.remove();
    }
  }
  const existingPin = titleEl.querySelector<HTMLElement>('.rs-pin-mark');
  if (pinned && !existingPin) {
    const pin = document.createElement('span');
    pin.className = 'rs-pin-mark';
    pin.title = 'Pinned';
    pin.innerHTML = lucideSvg('pin', 12);
    titleEl.insertBefore(pin, titleTextEl);
  } else if (!pinned && existingPin) {
    existingPin.remove();
  }
  if (prev.titleText !== next.titleText) titleTextEl.textContent = next.titleText;
}

function patchRowContents(
  row: HTMLElement,
  prev: UnifiedRowSnapshot,
  next: UnifiedRowSnapshot,
): boolean {
  const p = prev.parts;
  const n = next.parts;
  const titleChanged = p.liveRank !== n.liveRank || p.liveTitle !== n.liveTitle ||
    prev.pinned !== next.pinned || p.titleText !== n.titleText;
  const submetaChanged = p.submetaHtml !== n.submetaHtml;
  const snippetChanged = p.snippet !== n.snippet;
  const actionsChanged = p.actionsHtml !== n.actionsHtml;
  if (!titleChanged && !submetaChanged && !snippetChanged && !actionsChanged) return false;

  const metaEl = row.querySelector<HTMLElement>('.rs-session-meta');
  const titleEl = row.querySelector<HTMLElement>('.rs-session-title');
  const titleTextEl = row.querySelector<HTMLElement>('.rs-session-title-text');
  const submetaEl = row.querySelector<HTMLElement>('.rs-session-submeta');
  const actionsEl = row.querySelector<HTMLElement>('.rs-row-actions');
  if (!metaEl || !titleEl || !titleTextEl || !submetaEl || !actionsEl) {
    // Minimal non-parsing DOM fallback (e.g. unit-test mock elements): update only when changed.
    if (p.innerHtml !== n.innerHtml) {
      row.innerHTML = n.innerHtml;
      return true;
    }
    return false;
  }
  if (titleChanged) patchTitleChildren(titleEl, titleTextEl, p, n, next.pinned === '1');
  if (submetaChanged) submetaEl.innerHTML = n.submetaHtml;
  if (snippetChanged) {
    let snipEl = metaEl.querySelector<HTMLElement>('.rs-session-snippet');
    if (n.snippet) {
      if (!snipEl) {
        snipEl = document.createElement('div');
        snipEl.className = 'rs-session-snippet';
        metaEl.appendChild(snipEl);
      }
      snipEl.textContent = n.snippet;
    } else if (snipEl) {
      snipEl.remove();
    }
  }
  if (actionsChanged) actionsEl.innerHTML = n.actionsHtml;
  return actionsChanged;
}

function createUnifiedRow(snap: UnifiedRowSnapshot): HTMLElement {
  const row = document.createElement('div');
  row.className = 'rs-session-row';
  row.setAttribute('tabindex', '0');
  row.dataset.unified = '1';
  applyRowDataset(row, undefined, snap);
  row.innerHTML = snap.parts.innerHtml;
  rowSnapshots.set(row, snap);
  return row;
}

/** Reconciles `list` children in place without tearing down unchanged rows or restarting animations. */
export function reconcileUnifiedList(
  list: HTMLElement,
  errors: readonly FleetSessionHostError[],
  entries: readonly UnifiedListEntry[],
  emptyCopy: string,
  onWorktreePatch: (row: HTMLElement, item: UnifiedSessionRecord) => void,
  onDeferredFlush?: () => void,
): void {
  ensurePointerGuard(list);
  if (!entries.length) {
    if (pointerPressedLists.has(list) && list.children.length > 0) {
      if (onDeferredFlush) deferredFlushCallbacks.set(list, onDeferredFlush);
      return;
    }
    const emptyHtml = `${
      renderUnifiedErrorsHtml(errors)
    }<div class="rs-muted" style="padding:0.5rem 0.4rem;">${emptyCopy}</div>`;
    if (emptySnapshots.get(list) !== emptyHtml || list.children.length > 0) {
      for (const ch of Array.from(list.children)) ch.remove();
      list.innerHTML = emptyHtml;
      emptySnapshots.set(list, emptyHtml);
    }
    return;
  }
  emptySnapshots.delete(list);

  let existingErrors: HTMLElement | null = null;
  const existingHeaders = new Map<string, HTMLElement>();
  const existingRows = new Map<string, HTMLElement>();
  for (const child of Array.from(list.children)) {
    const el = child as HTMLElement;
    if (el.classList.contains('rs-unified-errors')) {
      existingErrors = el;
    } else if (el.classList.contains('rs-session-group-hdr') && el.dataset.group) {
      existingHeaders.set(el.dataset.group, el);
    } else if (el.classList.contains('rs-session-row') && el.dataset.unified === '1') {
      const key = `${el.dataset.hostId ?? ''}\0${el.dataset.agentId ?? ''}\0${
        el.dataset.sessionId ?? ''
      }`;
      existingRows.set(key, el);
    } else {
      el.remove();
    }
  }

  const deferStructural = pointerPressedLists.has(list);
  let deferred = false;
  const desiredNodes: HTMLElement[] = [];
  if (errors.length > 0) {
    const errInner = renderUnifiedErrorsInnerHtml(errors);
    let errEl = existingErrors;
    if (!errEl) {
      errEl = document.createElement('div');
      errEl.className = 'rs-unified-errors';
      errEl.setAttribute('role', 'status');
    }
    if (errorSnapshots.get(errEl) !== errInner) {
      errEl.innerHTML = errInner;
      errorSnapshots.set(errEl, errInner);
    }
    desiredNodes.push(errEl);
  } else if (existingErrors) {
    if (deferStructural) deferred = true;
    else existingErrors.remove();
  }

  const usedHeaders = new Set<string>();
  const usedRows = new Set<string>();
  for (const entry of entries) {
    if (entry.kind === 'header') {
      usedHeaders.add(entry.group);
      let hdr = existingHeaders.get(entry.group);
      if (!hdr) {
        hdr = document.createElement('div');
        hdr.className = 'rs-session-group-hdr';
        hdr.setAttribute('role', 'presentation');
        hdr.dataset.group = entry.group;
      }
      if (hdr.textContent !== entry.label) hdr.textContent = entry.label;
      desiredNodes.push(hdr);
      continue;
    }
    const snap = makeSnapshot(entry.item, entry.opts);
    usedRows.add(snap.parts.key);
    let row = existingRows.get(snap.parts.key);
    if (!row) {
      row = createUnifiedRow(snap);
    } else {
      const prev = rowSnapshots.get(row);
      applyRowDataset(row, prev, snap);
      if (prev) patchRowContents(row, prev, snap);
      else row.innerHTML = snap.parts.innerHtml;
      rowSnapshots.set(row, snap);
    }
    if (entry.item.is_self) onWorktreePatch(row, entry.item);
    desiredNodes.push(row);
  }

  for (const [group, hdr] of existingHeaders) {
    if (!usedHeaders.has(group)) {
      if (deferStructural) deferred = true;
      else hdr.remove();
    }
  }
  for (const [key, row] of existingRows) {
    if (!usedRows.has(key)) {
      if (deferStructural) deferred = true;
      else row.remove();
    }
  }

  let cursor: Element | null = list.firstElementChild;
  for (const node of desiredNodes) {
    if (node === cursor) {
      cursor = cursor.nextElementSibling;
    } else if (deferStructural) {
      // Avoid inserting or moving rows mid-press so the browser still synthesizes `click`.
      deferred = true;
    } else {
      list.insertBefore(node, cursor);
    }
  }
  if (deferred && onDeferredFlush) deferredFlushCallbacks.set(list, onDeferredFlush);
}
