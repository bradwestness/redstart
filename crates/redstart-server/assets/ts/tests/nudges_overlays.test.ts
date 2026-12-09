/// <reference lib="deno.ns" />
import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';
import { state } from '@rs/state';
import {
  applySyncedNudgePrefs,
  evaluateNudgesNow,
  getActiveNudgeId,
  getNudgeState,
  initNudges,
} from '@rs/nudges';
import { closeSvgExportMenu, openSvgExportMenu } from '@rs/svg_export';

function setVisibleRect(el: MockElement, left: number, top: number, w = 80, h = 28): void {
  el.getBoundingClientRect = () => ({
    left,
    top,
    right: left + w,
    bottom: top + h,
    width: w,
    height: h,
  });
}

Deno.test('nudges: hides active nudge immediately when non-dialog popovers or SVG export menu open', async () => {
  resetAllClientState();
  const shell = makeMockEl('div');
  shell.className = 'rs-shell';
  const promptInput = makeMockEl('textarea', 'rs-prompt-input');
  const svgCard = makeMockEl('div');
  svgCard.className = 'rs-svg-card';
  svgCard.setAttribute('data-svg-ready', '1');
  const svgExportBtn = makeMockEl('button');
  svgExportBtn.className = 'rs-mini-icon-btn rs-svg-dl';
  svgCard.appendChild(svgExportBtn);
  setVisibleRect(svgCard, 40, 220, 320, 180);
  setVisibleRect(svgExportBtn, 280, 226, 64, 24);

  const usagePopover = makeMockEl('div', 'rs-usage-popover');
  const attentionPopover = makeMockEl('div', 'rs-attention-popover');
  const configPopover = makeMockEl('div', 'rs-config-popover');
  const slashPopup = makeMockEl('div', 'rs-slash-popup');
  const dropOverlay = makeMockEl('div', 'rs-drop-overlay');
  const overlays = [usagePopover, attentionPopover, configPopover, slashPopup, dropOverlay];
  for (const el of overlays) el.hidden = true;

  const doc = makeMockDocument({
    'rs-prompt-input': promptInput,
    'rs-usage-popover': usagePopover,
    'rs-attention-popover': attentionPopover,
    'rs-config-popover': configPopover,
    'rs-slash-popup': slashPopup,
    'rs-drop-overlay': dropOverlay,
  }, shell);

  let exportMenuMounted = false;
  const origQuery = doc.querySelector.bind(doc);
  const origQueryAll = doc.querySelectorAll.bind(doc);
  doc.querySelectorAll = (sel: string) => {
    if (sel.includes('.rs-svg-dl')) return [svgExportBtn];
    if (sel.startsWith('.rs-svg-card[data-svg-ready="1"]')) return [svgCard];
    return origQueryAll(sel);
  };
  doc.querySelector = (sel: string) => {
    if (sel === '.rs-shell') return shell;
    if (sel === '.rs-svg-card[data-svg-ready="1"]') return svgCard;
    if (sel.includes('.rs-svg-dl')) return svgExportBtn;
    if (sel === '.rs-svg-export-menu') return exportMenuMounted ? makeMockEl('div') : null;
    if (
      sel === 'dialog[open]' || sel.includes('.rs-perm-card') || sel.includes('.rs-elicit-card')
    ) {
      return null;
    }
    return origQuery(sel);
  };

  const observed: Array<{
    target: unknown;
    options: MutationObserverInit;
    cb: MutationCallback;
    disconnected: boolean;
  }> = [];

  class FakeMutationObserver {
    cb: MutationCallback;
    constructor(cb: MutationCallback) {
      this.cb = cb;
    }
    observe(target: Node, options: MutationObserverInit = {}): void {
      observed.push({ target, options, cb: this.cb, disconnected: false });
    }
    disconnect(): void {
      for (const entry of observed) {
        if (entry.cb === this.cb) entry.disconnected = true;
      }
    }
    takeRecords(): MutationRecord[] {
      return [];
    }
  }

  const storage = new Map<string, string>();
  const localStorageMock = {
    getItem: (k: string) => storage.get(k) ?? null,
    setItem: (k: string, v: string) => {
      storage.set(k, v);
    },
    removeItem: (k: string) => {
      storage.delete(k);
    },
  };

  await withBrowserEnv(
    {
      document: doc,
      localStorage: localStorageMock,
      window: { innerWidth: 1024, innerHeight: 768 },
      WebSocket: { OPEN: 1 },
      MutationObserver: FakeMutationObserver,
    },
    () => {
      try {
        state.ws = { readyState: 1 } as unknown as WebSocket;
        initNudges();
        applySyncedNudgePrefs({});

        // Opening any non-dialog blocking popover hides active nudge without dismissing it.
        for (const overlay of overlays) {
          assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
          const entry = observed.find(
            (o) => o.target === overlay && o.options.attributeFilter?.includes('hidden'),
          );
          assert(entry !== undefined, `expected hidden observer on #${overlay.id}`);
          overlay.hidden = false;
          entry.cb([], {} as MutationObserver);
          assertStrictEqual(getActiveNudgeId(), null);
          assertStrictEqual(getNudgeState('diagram_export'), 'active');
          assert(!svgExportBtn.classList.contains('rs-nudge-anchor-ring'));
          overlay.hidden = true;
        }

        // Unrelated document.body childList mutation must NOT hide active nudge.
        assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
        const bodyChildEntry = observed.find(
          (o) => o.target === doc.body && o.options.childList === true,
        );
        assert(bodyChildEntry !== undefined, 'expected childList observer on document.body');
        const unrelated = makeMockEl('div');
        unrelated.className = 'rs-toast';
        bodyChildEntry.cb(
          [{ addedNodes: [unrelated], removedNodes: [] } as unknown as MutationRecord],
          {} as MutationObserver,
        );
        assertStrictEqual(getActiveNudgeId(), 'diagram_export');

        // Appending .rs-svg-export-menu hides active nudge immediately without dismissing.
        const exportMenuNode = makeMockEl('div');
        exportMenuNode.className = 'rs-svg-export-menu';
        exportMenuMounted = true;
        bodyChildEntry.cb(
          [{ addedNodes: [exportMenuNode], removedNodes: [] } as unknown as MutationRecord],
          {} as MutationObserver,
        );
        assertStrictEqual(getActiveNudgeId(), null);
        assertStrictEqual(getNudgeState('diagram_export'), 'active');
        exportMenuMounted = false;

        // Calling openSvgExportMenu directly also hides active nudge synchronously.
        assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
        openSvgExportMenu(
          svgCard as unknown as HTMLElement,
          svgExportBtn as unknown as HTMLButtonElement,
        );
        assertStrictEqual(getActiveNudgeId(), null);
        assertStrictEqual(getNudgeState('diagram_export'), 'active');
        closeSvgExportMenu(false);
      } finally {
        resetAllClientState();
      }
      assert(observed.every((o) => o.disconnected), 'expected all observers disconnected on reset');
    },
  );
});
