/** Coordinated desktop/tablet panel resizers for the left sidebar and right workspace inspector. */
import { $ } from '@rs/dom';

function storage(key: string, value?: string): string | null {
  try {
    if (value === undefined) return localStorage.getItem(key);
    localStorage.setItem(key, value);
    return value;
  } catch {
    return null;
  }
}

export const SIDEBAR_DEFAULT_W = 280;
export const SIDEBAR_MIN_W = 220;
export const SIDEBAR_MAX_W = 520;
export const SIDEBAR_STORAGE_KEY = 'rs_sidebar_width';
export const SIDEBAR_HIDDEN_STORAGE_KEY = 'rs_sidebar_hidden';

export const INSPECTOR_DEFAULT_W = 340;
export const INSPECTOR_MIN_W = 260;
export const INSPECTOR_MAX_W = 680;
export const INSPECTOR_STORAGE_KEY = 'rs_inspector_width';

export const MOBILE_BREAKPOINT_PX = 768;
export const TABLET_BREAKPOINT_PX = 1024;
export const MIN_MAIN_DESKTOP_PX = 420;
export const MIN_MAIN_TABLET_PX = 360;

export function isMobileViewport(): boolean {
  return typeof globalThis.innerWidth === 'number' &&
    globalThis.innerWidth > 0 &&
    globalThis.innerWidth <= MOBILE_BREAKPOINT_PX;
}

export function isTabletOrMobileViewport(): boolean {
  return typeof globalThis.innerWidth === 'number' &&
    globalThis.innerWidth > 0 &&
    globalThis.innerWidth <= TABLET_BREAKPOINT_PX;
}

/** Removes mobile/tablet off-screen drawer classes once the viewport grows past their breakpoints. */
export function clearStaleDrawerClasses(shell: HTMLElement | null): void {
  if (!shell || typeof globalThis.innerWidth !== 'number' || globalThis.innerWidth <= 0) return;
  if (globalThis.innerWidth > MOBILE_BREAKPOINT_PX) {
    shell.classList.remove('show-mobile-sidebar');
  }
  if (globalThis.innerWidth > TABLET_BREAKPOINT_PX) {
    shell.classList.remove('show-mobile-inspector');
  }
}

/**
 * Updates `.rs-shell` classes to reveal the workspace inspector (fixed drawer at `<= 1024px`,
 * docked desktop pane at `> 1024px`). Returns `true` when opening the docked desktop pane.
 */
export function applyOpenWorkspaceInspectorClasses(shell: HTMLElement): boolean {
  if (isTabletOrMobileViewport()) {
    shell.classList.remove('show-mobile-sidebar');
    shell.classList.add('show-mobile-inspector');
    return false;
  }
  shell.classList.remove('hide-inspector', 'show-mobile-inspector');
  return true;
}

export type ResizerSide = 'sidebar' | 'inspector';

export interface PanelWidthResult {
  sidebar: number;
  sidebarMax: number;
  inspector: number;
  inspectorMax: number;
}

export function parseSavedWidth(
  raw: string | null,
  min: number,
  max: number,
  fallback: number,
): number {
  if (raw === null || raw.trim() === '') return fallback;
  const n = Number(raw);
  return Number.isFinite(n) && n >= min && n <= max ? Math.round(n) : fallback;
}

function clampInt(val: number, min: number, max: number): number {
  const hi = Math.max(min, max);
  return Math.max(min, Math.min(hi, Math.round(val)));
}

/**
 * Computes clamped widths and dynamic `aria-valuemax` bounds for both the left sidebar and right
 * workspace inspector while guaranteeing the center conversation pane stays comfortably usable.
 */
export function computePanelWidths(
  viewportWidth: number,
  inspectorHidden: boolean,
  preferredSidebar: number,
  preferredInspector: number,
  activeDrag: ResizerSide | null = null,
  sidebarHidden = false,
): PanelWidthResult {
  const vw = Number.isFinite(viewportWidth) && viewportWidth > 0 ? Math.round(viewportWidth) : 1280;
  const isDesktop = vw > TABLET_BREAKPOINT_PX;
  const inspectorDocked = isDesktop && !inspectorHidden;
  const sidebarDocked = !sidebarHidden;

  const sideRatioCap = Math.floor(vw * (isDesktop ? 0.42 : 0.45));
  const sideBaseMax = Math.max(
    SIDEBAR_MIN_W,
    Math.min(
      SIDEBAR_MAX_W,
      sideRatioCap,
      vw - (isDesktop ? MIN_MAIN_DESKTOP_PX : MIN_MAIN_TABLET_PX),
    ),
  );
  const inspReserveSide = sidebarDocked ? SIDEBAR_MIN_W : 0;
  const inspBaseMax = Math.max(
    INSPECTOR_MIN_W,
    Math.min(INSPECTOR_MAX_W, Math.floor(vw * 0.5), vw - inspReserveSide - MIN_MAIN_DESKTOP_PX),
  );

  if (!inspectorDocked || !sidebarDocked) {
    const sidebar = clampInt(preferredSidebar, SIDEBAR_MIN_W, sideBaseMax);
    const inspector = clampInt(preferredInspector, INSPECTOR_MIN_W, inspBaseMax);
    return {
      sidebar,
      sidebarMax: sideBaseMax,
      inspector,
      inspectorMax: inspBaseMax,
    };
  }

  const budget = Math.max(SIDEBAR_MIN_W + INSPECTOR_MIN_W, vw - MIN_MAIN_DESKTOP_PX);
  let sidebar = clampInt(preferredSidebar, SIDEBAR_MIN_W, sideBaseMax);
  let inspector = clampInt(preferredInspector, INSPECTOR_MIN_W, inspBaseMax);

  if (activeDrag === 'sidebar') {
    const maxForDrag = Math.max(SIDEBAR_MIN_W, Math.min(sideBaseMax, budget - inspector));
    sidebar = clampInt(preferredSidebar, SIDEBAR_MIN_W, maxForDrag);
  } else if (activeDrag === 'inspector') {
    const maxForDrag = Math.max(INSPECTOR_MIN_W, Math.min(inspBaseMax, budget - sidebar));
    inspector = clampInt(preferredInspector, INSPECTOR_MIN_W, maxForDrag);
  } else if (sidebar + inspector > budget) {
    const excess = sidebar + inspector - budget;
    const sideSlack = sidebar - SIDEBAR_MIN_W;
    const inspSlack = inspector - INSPECTOR_MIN_W;
    const totalSlack = sideSlack + inspSlack;
    if (totalSlack > 0) {
      const sideCut = Math.min(sideSlack, Math.round((excess * sideSlack) / totalSlack));
      const inspCut = Math.min(inspSlack, excess - sideCut);
      sidebar -= sideCut;
      inspector -= inspCut;
      const rem = sidebar + inspector - budget;
      if (rem > 0) {
        const extraSide = Math.min(sidebar - SIDEBAR_MIN_W, rem);
        sidebar -= extraSide;
        inspector = Math.max(INSPECTOR_MIN_W, inspector - (rem - extraSide));
      }
    }
  }

  const sidebarMax = Math.max(SIDEBAR_MIN_W, Math.min(sideBaseMax, budget - inspector));
  const inspectorMax = Math.max(INSPECTOR_MIN_W, Math.min(inspBaseMax, budget - sidebar));
  return { sidebar, sidebarMax, inspector, inspectorMax };
}

export interface PanelResizersController {
  sync(): void;
  dispose(): void;
}

export function initPanelResizers(shell: HTMLElement): PanelResizersController {
  const sidebarEl = $('rs-sidebar-resizer');
  const inspectorEl = $('rs-inspector-resizer');
  const collapseBtn = $('rs-sidebar-collapse-btn');
  const expandBtn = $('rs-sidebar-expand-btn');
  if (!sidebarEl && !inspectorEl && !collapseBtn && !expandBtn) {
    return { sync: () => {}, dispose: () => {} };
  }

  if (storage(SIDEBAR_HIDDEN_STORAGE_KEY) === '1') {
    shell.classList.add('hide-sidebar');
  }

  let preferredSidebar = parseSavedWidth(
    storage(SIDEBAR_STORAGE_KEY),
    SIDEBAR_MIN_W,
    SIDEBAR_MAX_W,
    SIDEBAR_DEFAULT_W,
  );
  let preferredInspector = parseSavedWidth(
    storage(INSPECTOR_STORAGE_KEY),
    INSPECTOR_MIN_W,
    INSPECTOR_MAX_W,
    INSPECTOR_DEFAULT_W,
  );
  let appliedSidebar = -1;
  let appliedInspector = -1;

  let activeSide: ResizerSide | null = null;
  let dragPointerId: number | null = null;
  let dragLastWidth = 0;
  let dragShellLeft = 0;
  let dragShellRight = 0;
  let dragHasRect = false;
  let dragViewportWidth = 1280;
  let dragInspectorHidden = false;
  let dragSidebarHidden = false;
  let pendingDragClientX: number | null = null;
  let dragRafId: number | null = null;

  const setAria = (el: HTMLElement | null, min: number, max: number, now: number): void => {
    if (!el) return;
    el.setAttribute('aria-valuemin', String(min));
    el.setAttribute('aria-valuemax', String(max));
    el.setAttribute('aria-valuenow', String(now));
  };

  const syncSidebarAria = (): void => {
    const expanded = String(!shell.classList.contains('hide-sidebar'));
    collapseBtn?.setAttribute('aria-expanded', expanded);
    expandBtn?.setAttribute('aria-expanded', expanded);
  };

  const applyAll = (
    overrideSide: ResizerSide | null = null,
    overridePx = 0,
    persist = false,
    updateAria = true,
    cachedVw?: number,
    cachedHidden?: boolean,
    cachedSidebarHidden?: boolean,
  ): PanelWidthResult => {
    const vw = cachedVw ?? (globalThis.innerWidth || 1280);
    const inspectorHidden = cachedHidden ?? shell.classList.contains('hide-inspector');
    const sidebarHidden = cachedSidebarHidden ?? shell.classList.contains('hide-sidebar');
    const reqSidebar = overrideSide === 'sidebar'
      ? overridePx
      : overrideSide === 'inspector'
      ? (appliedSidebar > 0 ? appliedSidebar : preferredSidebar)
      : preferredSidebar;
    const reqInspector = overrideSide === 'inspector'
      ? overridePx
      : overrideSide === 'sidebar'
      ? (appliedInspector > 0 ? appliedInspector : preferredInspector)
      : preferredInspector;
    const res = computePanelWidths(
      vw,
      inspectorHidden,
      reqSidebar,
      reqInspector,
      overrideSide,
      sidebarHidden,
    );
    if (res.sidebar !== appliedSidebar) {
      appliedSidebar = res.sidebar;
      shell.style.setProperty?.('--rs-sidebar-width', `${res.sidebar}px`);
    }
    if (res.inspector !== appliedInspector) {
      appliedInspector = res.inspector;
      shell.style.setProperty?.('--rs-inspector-width', `${res.inspector}px`);
    }
    if (updateAria) {
      setAria(sidebarEl, SIDEBAR_MIN_W, res.sidebarMax, res.sidebar);
      setAria(inspectorEl, INSPECTOR_MIN_W, res.inspectorMax, res.inspector);
    }
    if (persist) {
      if (overrideSide === 'sidebar') {
        preferredSidebar = res.sidebar;
        storage(SIDEBAR_STORAGE_KEY, String(res.sidebar));
      } else if (overrideSide === 'inspector') {
        preferredInspector = res.inspector;
        storage(INSPECTOR_STORAGE_KEY, String(res.inspector));
      }
    }
    return res;
  };

  const isSideActiveForViewport = (side: ResizerSide): boolean => {
    const vw = globalThis.innerWidth || 1280;
    if (side === 'sidebar') {
      return vw > MOBILE_BREAKPOINT_PX && !shell.classList.contains('hide-sidebar');
    }
    return vw > TABLET_BREAKPOINT_PX && !shell.classList.contains('hide-inspector');
  };

  const rawWidthFromCachedRect = (side: ResizerSide, clientX: number): number => {
    if (side === 'sidebar') {
      return dragHasRect ? clientX - dragShellLeft : clientX;
    }
    return dragHasRect ? dragShellRight - clientX : dragViewportWidth - clientX;
  };

  const cancelDragRaf = (): void => {
    if (dragRafId !== null) {
      globalThis.cancelAnimationFrame?.(dragRafId);
      dragRafId = null;
    }
  };

  const flushDragFrame = (): void => {
    dragRafId = null;
    const side = activeSide;
    const cx = pendingDragClientX;
    pendingDragClientX = null;
    if (!side || cx === null) return;
    const res = applyAll(
      side,
      rawWidthFromCachedRect(side, cx),
      false,
      false,
      dragViewportWidth,
      dragInspectorHidden,
      dragSidebarHidden,
    );
    dragLastWidth = side === 'sidebar' ? res.sidebar : res.inspector;
  };

  const endDrag = (commit: boolean): void => {
    cancelDragRaf();
    if (commit && activeSide && pendingDragClientX !== null) {
      flushDragFrame();
    } else {
      pendingDragClientX = null;
    }
    const side = activeSide;
    const pid = dragPointerId;
    const el = side === 'sidebar' ? sidebarEl : side === 'inspector' ? inspectorEl : null;
    activeSide = null;
    dragPointerId = null;
    if (el && pid !== null) {
      try {
        el.releasePointerCapture?.(pid);
      } catch { /* ignore */ }
    }
    shell.classList.remove('is-resizing');
    sidebarEl?.classList.remove('is-dragging');
    inspectorEl?.classList.remove('is-dragging');
    if (side) {
      if (commit) applyAll(side, dragLastWidth, true, true);
      else applyAll(null, 0, false, true);
    }
  };

  const cleanups: Array<() => void> = [];

  const bindHandle = (side: ResizerSide, el: HTMLElement | null): void => {
    if (!el) return;
    const defaultW = side === 'sidebar' ? SIDEBAR_DEFAULT_W : INSPECTOR_DEFAULT_W;

    const onPointerDown = (ev: PointerEvent): void => {
      if (!isSideActiveForViewport(side) || ev.button !== 0 || activeSide !== null) return;
      ev.preventDefault();
      activeSide = side;
      dragPointerId = ev.pointerId;
      dragViewportWidth = globalThis.innerWidth || 1280;
      dragInspectorHidden = shell.classList.contains('hide-inspector');
      dragSidebarHidden = shell.classList.contains('hide-sidebar');
      const rect = shell.getBoundingClientRect?.();
      dragHasRect = Boolean(rect && rect.width > 0);
      dragShellLeft = rect?.left ?? 0;
      dragShellRight = rect?.right ?? dragViewportWidth;
      el.setPointerCapture?.(ev.pointerId);
      shell.classList.add('is-resizing');
      el.classList.add('is-dragging');
      const res = applyAll(
        side,
        rawWidthFromCachedRect(side, ev.clientX),
        false,
        true,
        dragViewportWidth,
        dragInspectorHidden,
        dragSidebarHidden,
      );
      dragLastWidth = side === 'sidebar' ? res.sidebar : res.inspector;
    };

    const onPointerMove = (ev: PointerEvent): void => {
      if (activeSide !== side || ev.pointerId !== dragPointerId) return;
      pendingDragClientX = ev.clientX;
      if (typeof globalThis.requestAnimationFrame === 'function') {
        if (dragRafId === null) {
          dragRafId = globalThis.requestAnimationFrame(flushDragFrame);
        }
      } else {
        flushDragFrame();
      }
    };

    const onPointerUp = (ev: PointerEvent): void => {
      if (activeSide === side && ev.pointerId === dragPointerId) endDrag(true);
    };

    const onPointerCancel = (ev: PointerEvent): void => {
      if (activeSide === side && ev.pointerId === dragPointerId) endDrag(false);
    };
    const onLostCapture = (ev: PointerEvent): void => {
      if (activeSide === side && ev.pointerId === dragPointerId) endDrag(true);
    };

    const onDblClick = (): void => {
      if (isSideActiveForViewport(side)) applyAll(side, defaultW, true);
    };

    const onKeyDown = (ev: KeyboardEvent): void => {
      if (!isSideActiveForViewport(side)) return;
      const step = ev.shiftKey ? 40 : 20;
      const cur = Number(el.getAttribute('aria-valuenow')) ||
        (side === 'sidebar' ? preferredSidebar : preferredInspector);
      const widenKey = side === 'sidebar' ? 'ArrowRight' : 'ArrowLeft';
      const narrowKey = side === 'sidebar' ? 'ArrowLeft' : 'ArrowRight';
      const delta = ev.key === widenKey ? step : ev.key === narrowKey ? -step : 0;
      const next = delta
        ? cur + delta
        : (ev.key === 'Home' || ev.key === 'Enter' ? defaultW : null);
      if (next !== null) {
        ev.preventDefault();
        applyAll(side, next, true);
      }
    };

    el.addEventListener('pointerdown', onPointerDown);
    el.addEventListener('pointermove', onPointerMove);
    el.addEventListener('pointerup', onPointerUp);
    el.addEventListener('pointercancel', onPointerCancel);
    el.addEventListener('lostpointercapture', onLostCapture);
    el.addEventListener('dblclick', onDblClick);
    el.addEventListener('keydown', onKeyDown);
    cleanups.push(() => {
      el.removeEventListener('pointerdown', onPointerDown);
      el.removeEventListener('pointermove', onPointerMove);
      el.removeEventListener('pointerup', onPointerUp);
      el.removeEventListener('pointercancel', onPointerCancel);
      el.removeEventListener('lostpointercapture', onLostCapture);
      el.removeEventListener('dblclick', onDblClick);
      el.removeEventListener('keydown', onKeyDown);
    });
  };

  const setSidebarHidden = (hidden: boolean, moveFocus: boolean): void => {
    if (isMobileViewport()) {
      shell.classList.remove('show-mobile-sidebar');
      return;
    }
    if (hidden && activeSide === 'sidebar') endDrag(false);
    shell.classList.toggle('hide-sidebar', hidden);
    storage(SIDEBAR_HIDDEN_STORAGE_KEY, hidden ? '1' : '0');
    syncSidebarAria();
    applyAll(null, 0, false);
    if (moveFocus) (hidden ? expandBtn : collapseBtn)?.focus?.();
  };
  const onCollapseClick = (): void =>
    setSidebarHidden(true, document?.activeElement === collapseBtn);
  const onExpandClick = (): void => setSidebarHidden(false, document?.activeElement === expandBtn);
  collapseBtn?.addEventListener('click', onCollapseClick);
  expandBtn?.addEventListener('click', onExpandClick);
  cleanups.push(() => {
    collapseBtn?.removeEventListener('click', onCollapseClick);
    expandBtn?.removeEventListener('click', onExpandClick);
  });

  bindHandle('sidebar', sidebarEl);
  bindHandle('inspector', inspectorEl);
  syncSidebarAria();
  applyAll(null, 0, false);

  const onWindowResize = (): void => {
    if (activeSide && !isSideActiveForViewport(activeSide)) {
      endDrag(false);
    } else if ((globalThis.innerWidth || 1280) > MOBILE_BREAKPOINT_PX) {
      applyAll(null, 0, false);
    }
  };
  globalThis.addEventListener('resize', onWindowResize);
  cleanups.push(() => globalThis.removeEventListener('resize', onWindowResize));

  return {
    sync: () => void applyAll(null, 0, false),
    dispose: () => {
      endDrag(false);
      cleanups.splice(0).forEach((fn) => fn());
    },
  };
}
