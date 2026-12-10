import { assert, assertEquals } from 'jsr:@std/assert@1';
import { openInspectorTabFromCommand } from '@rs/commands';
import { openFileHistory } from '@rs/inspector';
import { hasBlockingWebOverlay } from '@rs/nudge_dom';
import {
  computePanelWidths,
  initPanelResizers,
  INSPECTOR_DEFAULT_W,
  INSPECTOR_MIN_W,
  MIN_MAIN_DESKTOP_PX,
  parseSavedWidth,
  SIDEBAR_DEFAULT_W,
  SIDEBAR_HIDDEN_STORAGE_KEY,
  SIDEBAR_MAX_W,
  SIDEBAR_MIN_W,
  SIDEBAR_STORAGE_KEY,
} from '@rs/panel_resizers';
import { bindShellControls } from '@rs/ui';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';

function attachCssPropSupport(el: { style: Record<string, string> }): Map<string, string> {
  const props = new Map<string, string>();
  Object.assign(el.style, {
    setProperty: (k: string, v: string) => props.set(k, v),
    getPropertyValue: (k: string) => props.get(k) ?? '',
  });
  return props;
}

Deno.test('panel_resizers: parseSavedWidth rejects empty, NaN, and out-of-range values', () => {
  assertEquals(parseSavedWidth(null, 220, 520, 280), 280);
  assertEquals(parseSavedWidth('', 220, 520, 280), 280);
  assertEquals(parseSavedWidth('  ', 220, 520, 280), 280);
  assertEquals(parseSavedWidth('abc', 220, 520, 280), 280);
  assertEquals(parseSavedWidth('150', 220, 520, 280), 280);
  assertEquals(parseSavedWidth('600', 220, 520, 280), 280);
  assertEquals(parseSavedWidth('360.4', 220, 520, 280), 360);
});

Deno.test('panel_resizers: computePanelWidths enforces min/max and protects center chat pane', () => {
  const wide = computePanelWidths(1600, false, 400, 480);
  assertEquals(wide.sidebar, 400);
  assertEquals(wide.inspector, 480);
  assert(wide.sidebar + wide.inspector <= 1600 - MIN_MAIN_DESKTOP_PX);

  const tight = computePanelWidths(1120, false, 500, 620);
  assert(tight.sidebar >= SIDEBAR_MIN_W);
  assert(tight.inspector >= INSPECTOR_MIN_W);
  assert(tight.sidebar + tight.inspector <= 1120 - MIN_MAIN_DESKTOP_PX);

  const hidden = computePanelWidths(1400, true, 520, 600);
  assertEquals(hidden.sidebar, SIDEBAR_MAX_W);

  const tablet = computePanelWidths(900, false, 520, 340);
  assertEquals(tablet.sidebar, Math.floor(900 * 0.45));
});

Deno.test('panel_resizers: pointer drag, cancel, dblclick, keyboard, mobile guard, and sync', async () => {
  const doc = makeMockDocument();
  const shell = makeMockEl('div', 'rs-shell');
  const cssProps = attachCssPropSupport(shell);
  const sidebarHandle = makeMockEl('div', 'rs-sidebar-resizer');
  const inspectorHandle = makeMockEl('div', 'rs-inspector-resizer');
  doc.body.append(shell, sidebarHandle, inspectorHandle);

  const store = new Map<string, string>();
  const mockStorage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => {
      store.set(k, v);
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
  };

  await withBrowserEnv({ document: doc, localStorage: mockStorage, innerWidth: 1400 }, () => {
    const ctrl = initPanelResizers(shell as unknown as HTMLElement);
    assertEquals(cssProps.get('--rs-sidebar-width'), `${SIDEBAR_DEFAULT_W}px`);
    assertEquals(cssProps.get('--rs-inspector-width'), `${INSPECTOR_DEFAULT_W}px`);

    // 1. Pointer drag on sidebar widens and persists on pointerup.
    sidebarHandle.dispatchEvent({
      type: 'pointerdown',
      button: 0,
      pointerId: 1,
      clientX: 350,
      preventDefault: () => {},
    });
    assert(shell.classList.contains('is-resizing'));
    assert(sidebarHandle.classList.contains('is-dragging'));
    sidebarHandle.dispatchEvent({ type: 'pointermove', pointerId: 1, clientX: 410 });
    assertEquals(cssProps.get('--rs-sidebar-width'), '410px');
    sidebarHandle.dispatchEvent({ type: 'pointerup', pointerId: 1 });
    assertEquals(shell.classList.contains('is-resizing'), false);
    assertEquals(store.get(SIDEBAR_STORAGE_KEY), '410');

    // 2. Pointer cancel reverts to last persisted width without saving.
    sidebarHandle.dispatchEvent({
      type: 'pointerdown',
      button: 0,
      pointerId: 2,
      clientX: 240,
      preventDefault: () => {},
    });
    assertEquals(cssProps.get('--rs-sidebar-width'), '240px');
    sidebarHandle.dispatchEvent({ type: 'pointercancel', pointerId: 2 });
    assertEquals(cssProps.get('--rs-sidebar-width'), '410px');
    assertEquals(store.get(SIDEBAR_STORAGE_KEY), '410');

    // 3. Keyboard ArrowRight widens (+20), Shift+ArrowLeft narrows (-40), Home resets.
    sidebarHandle.dispatchEvent({
      type: 'keydown',
      key: 'ArrowRight',
      shiftKey: false,
      preventDefault: () => {},
    });
    assertEquals(cssProps.get('--rs-sidebar-width'), '430px');
    sidebarHandle.dispatchEvent({
      type: 'keydown',
      key: 'ArrowLeft',
      shiftKey: true,
      preventDefault: () => {},
    });
    assertEquals(cssProps.get('--rs-sidebar-width'), '390px');
    sidebarHandle.dispatchEvent({
      type: 'keydown',
      key: 'Home',
      shiftKey: false,
      preventDefault: () => {},
    });
    assertEquals(cssProps.get('--rs-sidebar-width'), `${SIDEBAR_DEFAULT_W}px`);

    // 4. Double-click resets after keyboard widen.
    sidebarHandle.dispatchEvent({
      type: 'keydown',
      key: 'ArrowRight',
      shiftKey: true,
      preventDefault: () => {},
    });
    assertEquals(cssProps.get('--rs-sidebar-width'), '320px');
    sidebarHandle.dispatchEvent({ type: 'dblclick' });
    assertEquals(cssProps.get('--rs-sidebar-width'), `${SIDEBAR_DEFAULT_W}px`);

    // 5. Hiding inspector unlocks full sidebar range and sync() re-clamps when re-shown.
    shell.classList.add('hide-inspector');
    ctrl.sync();
    sidebarHandle.dispatchEvent({
      type: 'pointerdown',
      button: 0,
      pointerId: 3,
      clientX: 520,
      preventDefault: () => {},
    });
    sidebarHandle.dispatchEvent({ type: 'pointerup', pointerId: 3 });
    assertEquals(cssProps.get('--rs-sidebar-width'), '520px');

    Object.defineProperty(globalThis, 'innerWidth', {
      value: 1120,
      configurable: true,
      writable: true,
    });
    shell.classList.remove('hide-inspector');
    ctrl.sync();
    const curSide = Number(sidebarHandle.getAttribute('aria-valuenow'));
    const curInsp = Number(inspectorHandle.getAttribute('aria-valuenow'));
    assert(curSide + curInsp <= 1120 - MIN_MAIN_DESKTOP_PX);

    // 6. Mobile viewport (<= 768) ignores sidebar drag.
    Object.defineProperty(globalThis, 'innerWidth', {
      value: 700,
      configurable: true,
      writable: true,
    });
    sidebarHandle.dispatchEvent({
      type: 'pointerdown',
      button: 0,
      pointerId: 4,
      clientX: 300,
      preventDefault: () => {},
    });
    assertEquals(shell.classList.contains('is-resizing'), false);

    ctrl.dispose();
  });
});

Deno.test('panel_resizers + ui: programmatic inspector open handles 981-1024px tablets and re-clamps desktop panels', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shell = makeMockEl('div');
  shell.className = 'rs-shell';
  const cssProps = attachCssPropSupport(shell);
  const sidebarHandle = makeMockEl('div', 'rs-sidebar-resizer');
  const inspectorHandle = makeMockEl('div', 'rs-inspector-resizer');
  const wsToggleBtn = makeMockEl('button', 'rs-ws-toggle-btn');
  const inspectorBody = makeMockEl('div', 'rs-inspector-body');
  const doc = makeMockDocument(
    {
      'rs-sidebar-resizer': sidebarHandle,
      'rs-inspector-resizer': inspectorHandle,
      'rs-ws-toggle-btn': wsToggleBtn,
      'rs-inspector-body': inspectorBody,
    },
    shell,
  );

  const store = new Map<string, string>();
  const mockStorage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => {
      store.set(k, v);
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
  };

  try {
    await withBrowserEnv({ document: doc, localStorage: mockStorage, innerWidth: 1024 }, () => {
      const cleanup = bindShellControls(shell as unknown as HTMLElement);
      try {
        // 1. At 1024px tablet width, command & file history open the fixed inspector drawer
        // and clear any open sidebar drawer rather than treating <= 980px as the breakpoint.
        shell.classList.add('show-mobile-sidebar');
        openInspectorTabFromCommand('changes');
        assertEquals(shell.classList.contains('show-mobile-inspector'), true);
        assertEquals(shell.classList.contains('show-mobile-sidebar'), false);
        assertEquals(wsToggleBtn.title, 'Hide workspace panel');

        shell.classList.remove('show-mobile-inspector');
        Object.defineProperty(globalThis, 'innerWidth', {
          value: 990,
          configurable: true,
          writable: true,
        });
        openFileHistory('src/lib.rs');
        assertEquals(shell.classList.contains('show-mobile-inspector'), true);
        assertEquals(wsToggleBtn.title, 'Hide workspace panel');

        // 2. On desktop (1120px), hiding inspector lets sidebar widen to 520px; programmatic
        // reopen via command or file history must re-clamp sidebar + inspector <= budget and sync button.
        Object.defineProperty(globalThis, 'innerWidth', {
          value: 1120,
          configurable: true,
          writable: true,
        });
        globalThis.dispatchEvent(new Event('resize'));
        assertEquals(shell.classList.contains('show-mobile-inspector'), false);

        wsToggleBtn.click();
        assertEquals(shell.classList.contains('hide-inspector'), true);
        assertEquals(wsToggleBtn.title, 'Show workspace panel');

        sidebarHandle.dispatchEvent({
          type: 'pointerdown',
          button: 0,
          pointerId: 10,
          clientX: 520,
          preventDefault: () => {},
        });
        sidebarHandle.dispatchEvent({ type: 'pointerup', pointerId: 10 });
        assertEquals(cssProps.get('--rs-sidebar-width'), '470px');

        openInspectorTabFromCommand('changes');
        assertEquals(shell.classList.contains('hide-inspector'), false);
        assertEquals(wsToggleBtn.title, 'Hide workspace panel');
        const sideAfterCmd = Number(sidebarHandle.getAttribute('aria-valuenow'));
        const inspAfterCmd = Number(inspectorHandle.getAttribute('aria-valuenow'));
        assert(
          sideAfterCmd + inspAfterCmd <= 1120 - MIN_MAIN_DESKTOP_PX,
          `expected desktop panels re-clamped, got ${sideAfterCmd} + ${inspAfterCmd}`,
        );

        // Repeat with openFileHistory after hiding again.
        wsToggleBtn.click();
        assertEquals(shell.classList.contains('hide-inspector'), true);
        openFileHistory('src/main.rs');
        assertEquals(shell.classList.contains('hide-inspector'), false);
        assertEquals(wsToggleBtn.title, 'Hide workspace panel');
        const sideAfterHist = Number(sidebarHandle.getAttribute('aria-valuenow'));
        const inspAfterHist = Number(inspectorHandle.getAttribute('aria-valuenow'));
        assert(sideAfterHist + inspAfterHist <= 1120 - MIN_MAIN_DESKTOP_PX);
      } finally {
        cleanup();
      }
    });
  } finally {
    resetAllClientState();
  }
});

Deno.test('panel_resizers + ui: viewport resize clears stale mobile and tablet drawer classes', async () => {
  resetAllClientState({ basePrefix: '', defaultCwd: '/repo' });
  const shell = makeMockEl('div');
  shell.className = 'rs-shell';
  attachCssPropSupport(shell);
  const sidebarHandle = makeMockEl('div', 'rs-sidebar-resizer');
  const inspectorHandle = makeMockEl('div', 'rs-inspector-resizer');
  const menuBtn = makeMockEl('button', 'rs-menu-btn');
  const wsToggleBtn = makeMockEl('button', 'rs-ws-toggle-btn');
  const doc = makeMockDocument(
    {
      'rs-sidebar-resizer': sidebarHandle,
      'rs-inspector-resizer': inspectorHandle,
      'rs-menu-btn': menuBtn,
      'rs-ws-toggle-btn': wsToggleBtn,
    },
    shell,
  );

  try {
    await withBrowserEnv({ document: doc, innerWidth: 700 }, () => {
      const cleanup = bindShellControls(shell as unknown as HTMLElement);
      try {
        // Open mobile sidebar drawer at <= 768px -> blocks nudges.
        menuBtn.click();
        assertEquals(shell.classList.contains('show-mobile-sidebar'), true);
        assertEquals(hasBlockingWebOverlay(), true);

        // Resize past 768px into tablet -> sidebar drawer class clears and overlay unblocks.
        Object.defineProperty(globalThis, 'innerWidth', {
          value: 820,
          configurable: true,
          writable: true,
        });
        globalThis.dispatchEvent(new Event('resize'));
        assertEquals(shell.classList.contains('show-mobile-sidebar'), false);
        assertEquals(hasBlockingWebOverlay(), false);

        // Open tablet inspector drawer at <= 1024px -> blocks nudges.
        wsToggleBtn.click();
        assertEquals(shell.classList.contains('show-mobile-inspector'), true);
        assertEquals(hasBlockingWebOverlay(), true);

        // Resize past 1024px into desktop -> inspector drawer class clears and overlay unblocks.
        Object.defineProperty(globalThis, 'innerWidth', {
          value: 1280,
          configurable: true,
          writable: true,
        });
        globalThis.dispatchEvent(new Event('resize'));
        assertEquals(shell.classList.contains('show-mobile-inspector'), false);
        assertEquals(hasBlockingWebOverlay(), false);
        assertEquals(wsToggleBtn.title, 'Hide workspace panel');
      } finally {
        cleanup();
      }
    });
  } finally {
    resetAllClientState();
  }
});

Deno.test('panel_resizers: coalesces pointermove via rAF and avoids forced reflows during drag', async () => {
  const doc = makeMockDocument();
  const shell = makeMockEl('div', 'rs-shell');
  let cssWrites = 0;
  const cssProps = new Map<string, string>();
  Object.assign(shell.style, {
    setProperty: (k: string, v: string) => {
      cssWrites += 1;
      cssProps.set(k, v);
    },
    getPropertyValue: (k: string) => cssProps.get(k) ?? '',
  });
  let rectReads = 0;
  Object.assign(shell, {
    getBoundingClientRect: () => {
      rectReads += 1;
      return { left: 0, right: 1400, width: 1400, top: 0, bottom: 800, height: 800 };
    },
  });
  const sidebarHandle = makeMockEl('div', 'rs-sidebar-resizer');
  const inspectorHandle = makeMockEl('div', 'rs-inspector-resizer');
  doc.body.append(shell, sidebarHandle, inspectorHandle);

  const rafQueue = new Map<number, () => void>();
  let nextRafId = 1;
  const mockRaf = (cb: () => void): number => {
    const id = nextRafId++;
    rafQueue.set(id, cb);
    return id;
  };
  const mockCancelRaf = (id: number): void => {
    rafQueue.delete(id);
  };

  await withBrowserEnv({
    document: doc,
    innerWidth: 1400,
    requestAnimationFrame: mockRaf,
    cancelAnimationFrame: mockCancelRaf,
  }, () => {
    const ctrl = initPanelResizers(shell as unknown as HTMLElement);
    cssWrites = 0;
    rectReads = 0;

    sidebarHandle.dispatchEvent({
      type: 'pointerdown',
      button: 0,
      pointerId: 7,
      clientX: 300,
      preventDefault: () => {},
    });
    assertEquals(rectReads, 1);
    assertEquals(cssWrites, 1);

    // 4 rapid pointermove events before the next frame -> 0 DOM reads, 0 writes, 1 queued rAF.
    for (const x of [310, 325, 340, 360]) {
      sidebarHandle.dispatchEvent({ type: 'pointermove', pointerId: 7, clientX: x });
    }
    assertEquals(rectReads, 1);
    assertEquals(cssWrites, 1);
    assertEquals(rafQueue.size, 1);

    // Flush single rAF -> writes only the latest width (360px).
    const first = [...rafQueue.entries()][0];
    assert(first !== undefined);
    rafQueue.delete(first[0]);
    first[1]();
    assertEquals(cssWrites, 2);
    assertEquals(cssProps.get('--rs-sidebar-width'), '360px');

    // Pending move flushed cleanly on pointerup and queued rAF cancelled.
    sidebarHandle.dispatchEvent({ type: 'pointermove', pointerId: 7, clientX: 390 });
    assertEquals(rafQueue.size, 1);
    sidebarHandle.dispatchEvent({ type: 'pointerup', pointerId: 7 });
    assertEquals(rafQueue.size, 0);
    assertEquals(cssProps.get('--rs-sidebar-width'), '390px');
    assertEquals(rectReads, 1);
    ctrl.dispose();
  });
});

Deno.test('panel_resizers: logo toggles collapsible desktop sidebar, persists state, and expands inspector budget', async () => {
  const expanded = computePanelWidths(1200, false, 300, 600, null, true);
  assertEquals(expanded.inspector, 600);
  assertEquals(expanded.inspectorMax, 600);

  const doc = makeMockDocument();
  const shell = makeMockEl('div');
  shell.className = 'rs-shell';
  attachCssPropSupport(shell);
  const sidebarHandle = makeMockEl('div', 'rs-sidebar-resizer');
  const inspectorHandle = makeMockEl('div', 'rs-inspector-resizer');
  const collapseBtn = makeMockEl('button', 'rs-sidebar-collapse-btn');
  const expandBtn = makeMockEl('button', 'rs-sidebar-expand-btn');
  doc.body.append(shell, sidebarHandle, inspectorHandle, collapseBtn, expandBtn);

  await withBrowserEnv({ document: doc, innerWidth: 1200 }, () => {
    const ctrl = initPanelResizers(shell as unknown as HTMLElement);
    assertEquals(shell.classList.contains('hide-sidebar'), false);
    assertEquals(collapseBtn.getAttribute('aria-expanded'), 'true');
    assertEquals(expandBtn.getAttribute('aria-expanded'), 'true');

    collapseBtn.dispatchEvent({ type: 'click' });
    assertEquals(shell.classList.contains('hide-sidebar'), true);
    assertEquals(globalThis.localStorage.getItem(SIDEBAR_HIDDEN_STORAGE_KEY), '1');
    assertEquals(collapseBtn.getAttribute('aria-expanded'), 'false');
    assertEquals(expandBtn.getAttribute('aria-expanded'), 'false');
    assertEquals(inspectorHandle.getAttribute('aria-valuemax'), '600');

    // Re-init restores persisted collapsed state.
    ctrl.dispose();
    shell.classList.remove('hide-sidebar');
    const restored = initPanelResizers(shell as unknown as HTMLElement);
    assertEquals(shell.classList.contains('hide-sidebar'), true);

    expandBtn.dispatchEvent({ type: 'click' });
    assertEquals(shell.classList.contains('hide-sidebar'), false);
    assertEquals(globalThis.localStorage.getItem(SIDEBAR_HIDDEN_STORAGE_KEY), '0');
    assertEquals(collapseBtn.getAttribute('aria-expanded'), 'true');
    restored.dispose();
  });

  // On mobile viewports, clicking the logo closes the slide-over drawer without hiding desktop sidebar.
  await withBrowserEnv({ document: doc, innerWidth: 640 }, () => {
    shell.classList.remove('hide-sidebar');
    shell.classList.add('show-mobile-sidebar');
    const ctrl = initPanelResizers(shell as unknown as HTMLElement);
    collapseBtn.dispatchEvent({ type: 'click' });
    assertEquals(shell.classList.contains('show-mobile-sidebar'), false);
    assertEquals(shell.classList.contains('hide-sidebar'), false);
    ctrl.dispose();
  });
});
