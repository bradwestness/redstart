/// <reference lib="deno.ns" />
import { $ } from '@rs/dom';
import { applySvgCardView, openSvgExportMenu, renderSvgCardHtml } from '@rs/svg_cards';
import { assertCompat as assert } from './assert.ts';
import { resetAllClientState, withBrowserEnv } from './test_env.ts';

interface MenuItemStub {
  name: string;
  focused: boolean;
  focus: () => void;
}

interface PopoverClickEvent {
  detail?: number;
  target: { closest: (sel: string) => { dataset?: { exportFormat?: string } } | null };
}

interface PopoverNode {
  tagName: string;
  className: string;
  innerHTML: string;
  href: string;
  download: string;
  rel: string;
  style: Record<string, string>;
  dataset: Record<string, string>;
  classList: { contains: (c: string) => boolean };
  offsetWidth: number;
  offsetHeight: number;
  isConnected: boolean;
  disabled: boolean;
  focused: boolean;
  _items: MenuItemStub[];
  setAttribute: (k: string, v: unknown) => void;
  getAttribute: (k: string) => string | undefined;
  focus: () => void;
  contains: (other: unknown) => boolean;
  remove: () => void;
  click: () => void;
  closest?: (sel: string) => unknown;
  querySelector?: (sel: string) => MenuItemStub | null | undefined;
  querySelectorAll?: () => MenuItemStub[];
  onclick?: (ev: PopoverClickEvent) => Promise<void> | void;
  getBoundingClientRect: () => { left: number; right: number; top: number; bottom: number };
}

Deno.test(
  'svg_cards: export popover, modal dialog mount, keyboard navigation, and multi-format download',
  async () => {
    resetAllClientState({ basePrefix: '/acp', token: 'tok-1' });

    const docListeners = new Map<string, (ev?: Record<string, unknown>) => void>();
    const winListeners = new Map<string, (ev?: Record<string, unknown>) => void>();
    const bodyChildren: PopoverNode[] = [];
    const downloads: Array<{ href: string; download: string }> = [];
    const fetchCalls: Array<{ url: string; auth: string; body: Record<string, unknown> }> = [];
    let revokedUrls = 0;

    function makeNode(tag: string, classes: string[] = []): PopoverNode {
      const attrs: Record<string, string> = {};
      const clsSet = new Set(classes);
      const node: PopoverNode = {
        tagName: tag.toUpperCase(),
        className: classes.join(' '),
        innerHTML: '',
        href: '',
        download: '',
        rel: '',
        style: {},
        dataset: {},
        classList: { contains: (c: string) => clsSet.has(c) },
        offsetWidth: 214,
        offsetHeight: 228,
        isConnected: true,
        disabled: false,
        focused: false,
        _items: [],
        setAttribute(k, v) {
          attrs[k] = String(v);
        },
        getAttribute(k) {
          return attrs[k];
        },
        focus() {
          node.focused = true;
        },
        contains(other) {
          return other === node;
        },
        remove() {
          const idx = bodyChildren.indexOf(node);
          if (idx >= 0) bodyChildren.splice(idx, 1);
        },
        click() {
          downloads.push({ href: node.href, download: node.download });
        },
        getBoundingClientRect() {
          return { left: 200, right: 320, top: 100, bottom: 128 };
        },
      };
      return node;
    }

    const dlBtn = makeNode('button');
    const card = makeNode('div', ['rs-svg-card']);
    card.dataset.svgKind = 'mermaid';
    card.dataset.svgSource = encodeURIComponent('flowchart LR\nA-->B');

    const dialogChildren: PopoverNode[] = [];
    const dialogListeners = new Map<string, () => void>();
    const modalDialog = {
      tagName: 'DIALOG',
      appendChild(el: PopoverNode) {
        dialogChildren.push(el);
        return el;
      },
      addEventListener(k: string, fn: () => void) {
        dialogListeners.set(k, fn);
      },
      removeEventListener(k: string, fn: () => void) {
        if (dialogListeners.get(k) === fn) dialogListeners.delete(k);
      },
    };

    let activeEl: unknown = null;
    const dlgBtn = makeNode('button');
    dlgBtn.focus = () => {
      dlgBtn.focused = true;
      activeEl = dlgBtn;
    };
    dlgBtn.closest = (sel: string) => (sel === 'dialog[open]' ? modalDialog : null);

    const dlgCard = makeNode('div', ['rs-svg-card']);
    dlgCard.dataset.svgKind = 'mermaid';
    dlgCard.dataset.svgSource = encodeURIComponent('flowchart LR\nA-->B');
    dlgCard.dataset.svgReady = '1';
    dlgCard.querySelector = () => null;

    const elementsById: Record<string, PopoverNode> = {
      'test-card': card,
      'test-dl-btn': dlBtn,
      'test-dlg-card': dlgCard,
      'test-dlg-btn': dlgBtn,
    };

    let useDialogItems = false;
    const createNode = (tag: string): PopoverNode => {
      const el = makeNode(tag);
      if (!useDialogItems) return el;
      el._items = [];
      el.remove = () => {
        const bi = bodyChildren.indexOf(el);
        if (bi >= 0) bodyChildren.splice(bi, 1);
        const di = dialogChildren.indexOf(el);
        if (di >= 0) dialogChildren.splice(di, 1);
      };
      const makeItem = (name: string): MenuItemStub => {
        const it: MenuItemStub = {
          name,
          focused: false,
          focus() {
            it.focused = true;
            activeEl = it;
          },
        };
        return it;
      };
      const rebuildItems = () => {
        el._items = [
          makeItem('webp'),
          makeItem('png'),
          makeItem('jpg'),
          makeItem('svg'),
          makeItem('bg'),
        ];
      };
      let htmlBuf = '';
      Object.defineProperty(el, 'innerHTML', {
        get: () => htmlBuf,
        set: (v: string) => {
          htmlBuf = v;
          rebuildItems();
        },
        configurable: true,
      });
      el.querySelectorAll = () => el._items;
      el.querySelector = (
        sel: string,
      ) => (sel === '.rs-svg-export-bg' ? el._items[4] : el._items[0]);
      el.contains = (other: unknown) => other === el || el._items.some((item) => item === other);
      return el;
    };

    const mockDoc = {
      documentElement: { getAttribute: () => 'dark' },
      body: {
        appendChild(el: PopoverNode) {
          bodyChildren.push(el);
          return el;
        },
      },
      get activeElement() {
        return activeEl;
      },
      createElement: createNode,
      getElementById: (id: string) => elementsById[id] ?? null,
      querySelectorAll: () => [],
      addEventListener(k: string, fn: (ev?: Record<string, unknown>) => void) {
        docListeners.set(k, fn);
      },
      removeEventListener(k: string, fn: (ev?: Record<string, unknown>) => void) {
        if (docListeners.get(k) === fn) docListeners.delete(k);
      },
    };

    const mockFetch = (
      url: string,
      init: { body: string; headers: { Authorization: string } },
    ) => {
      const body = JSON.parse(init.body) as Record<string, unknown>;
      fetchCalls.push({ url, auth: init.headers.Authorization, body });
      const mimeMap: Record<string, string> = {
        webp: 'image/webp',
        png: 'image/png',
        jpg: 'image/jpeg',
        svg: 'image/svg+xml; charset=utf-8',
      };
      const mime = mimeMap[String(body.format)] ?? 'application/octet-stream';
      return Promise.resolve({
        ok: true,
        status: 200,
        headers: { get: (k: string) => (k.toLowerCase() === 'content-type' ? mime : null) },
        blob: () => Promise.resolve(new Blob(['fake-image-bytes'], { type: mime })),
      });
    };

    try {
      await withBrowserEnv(
        {
          URL: {
            createObjectURL: () => 'blob:mock-1',
            revokeObjectURL: () => {
              revokedUrls += 1;
            },
          },
          setTimeout: (fn: () => void) => {
            fn();
            return 1;
          },
          innerWidth: 1024,
          innerHeight: 768,
          addEventListener(k: string, fn: (ev?: Record<string, unknown>) => void) {
            winListeners.set(k, fn);
          },
          removeEventListener(k: string, fn: (ev?: Record<string, unknown>) => void) {
            if (winListeners.get(k) === fn) winListeners.delete(k);
          },
          document: mockDoc,
          fetch: mockFetch,
        },
        async () => {
          const cardEl = $('test-card')!;
          const dlBtnEl = $<HTMLButtonElement>('test-dl-btn')!;
          const dlgCardEl = $('test-dlg-card')!;
          const dlgBtnEl = $<HTMLButtonElement>('test-dlg-btn')!;

          // 1. Rendered card markup exposes Export diagram menu button (no legacy Shift+click hint).
          const html = renderSvgCardHtml('mermaid', 'flowchart LR\nA-->B', true);
          assert.ok(html.includes('aria-haspopup="menu"'));
          assert.ok(!html.includes('Shift+click'));

          // 2. Open anchored popover, toggle solid backdrop (stays open), then export WebP.
          openSvgExportMenu(cardEl, dlBtnEl);
          assert.strictEqual(bodyChildren.length, 1);
          assert.strictEqual(dlBtn.getAttribute('aria-expanded'), 'true');
          const menu = bodyChildren[0]!;
          assert.ok(menu.innerHTML.includes('data-export-format="webp"'));
          assert.ok(menu.innerHTML.includes('data-export-format="png"'));
          assert.ok(menu.innerHTML.includes('data-export-format="jpg"'));
          assert.ok(menu.innerHTML.includes('data-export-format="svg"'));
          assert.ok(menu.innerHTML.includes('aria-checked="false"'));

          await menu.onclick?.({
            target: { closest: (sel: string) => (sel === '.rs-svg-export-bg' ? {} : null) },
          });
          assert.strictEqual(bodyChildren.length, 1, 'toggling backdrop must keep menu open');
          assert.ok(menu.innerHTML.includes('aria-checked="true"'));

          await menu.onclick?.({
            target: {
              closest: (sel: string) =>
                sel === '.rs-svg-export-item' ? { dataset: { exportFormat: 'webp' } } : null,
            },
          });
          assert.strictEqual(bodyChildren.length, 0, 'selecting format must close menu');
          assert.strictEqual(dlBtn.getAttribute('aria-expanded'), 'false');
          assert.strictEqual(docListeners.size, 0, 'closing menu must clean up document listeners');
          assert.strictEqual(
            winListeners.size,
            0,
            'closing menu must clean up global resize listeners',
          );
          assert.strictEqual(fetchCalls.length, 1);
          assert.strictEqual(fetchCalls[0]!.url, '/acp/api/render/svg');
          assert.strictEqual(fetchCalls[0]!.auth, 'Bearer tok-1');
          assert.strictEqual(fetchCalls[0]!.body.format, 'webp');
          assert.strictEqual(fetchCalls[0]!.body.background, 'theme');
          assert.strictEqual(fetchCalls[0]!.body.scale, 2);
          assert.strictEqual(fetchCalls[0]!.body.padding, 16);
          assert.strictEqual(downloads.length, 1);
          assert.ok(downloads[0]!.download.endsWith('.webp'));
          assert.strictEqual(revokedUrls, 1);

          // 3. Re-open and press Escape -> closes menu and restores focus to trigger button.
          dlBtn.focused = false;
          openSvgExportMenu(cardEl, dlBtnEl);
          assert.strictEqual(bodyChildren.length, 1);
          docListeners.get('keydown')?.({ key: 'Escape', preventDefault() {} });
          assert.strictEqual(bodyChildren.length, 0);
          assert.strictEqual(dlBtn.focused, true);
          assert.strictEqual(docListeners.size, 0);

          // 4. Mount inside open modal <dialog>, keyboard navigation, focus restore, cleanup.
          useDialogItems = true;
          openSvgExportMenu(dlgCardEl, dlgBtnEl);
          assert.strictEqual(
            bodyChildren.length,
            0,
            'menu inside modal dialog must not mount on document.body',
          );
          assert.strictEqual(dialogChildren.length, 1, 'menu must mount inside open dialog');
          assert.strictEqual(
            dialogListeners.has('close'),
            true,
            'must attach close listener to dialog',
          );
          const dlgMenu = dialogChildren[0]!;
          assert.strictEqual(
            activeEl,
            dlgMenu._items[0],
            'opening menu must focus first menu item',
          );

          let prevented = 0;
          const keyEv = (key: string) => ({
            key,
            preventDefault() {
              prevented += 1;
            },
          });
          docListeners.get('keydown')?.(keyEv('ArrowDown'));
          assert.strictEqual(activeEl, dlgMenu._items[1]);
          docListeners.get('keydown')?.(keyEv('End'));
          assert.strictEqual(activeEl, dlgMenu._items[4]);
          docListeners.get('keydown')?.(keyEv('Home'));
          assert.strictEqual(activeEl, dlgMenu._items[0]);
          docListeners.get('keydown')?.(keyEv('ArrowUp'));
          assert.strictEqual(activeEl, dlgMenu._items[4]);
          assert.strictEqual(prevented, 4);

          docListeners.get('scroll')?.({ type: 'scroll', target: dlgMenu._items[0] });
          assert.strictEqual(
            dialogChildren.length,
            1,
            'internal menu scroll must not close popover',
          );

          await dlgMenu.onclick?.({
            target: { closest: (sel: string) => (sel === '.rs-svg-export-bg' ? {} : null) },
          });
          assert.strictEqual(
            activeEl,
            dlgMenu._items[4],
            'toggling backdrop must restore focus to toggle button',
          );

          dialogListeners.get('close')?.();
          assert.strictEqual(dialogChildren.length, 0);
          assert.strictEqual(dialogListeners.size, 0);
          assert.strictEqual(docListeners.size, 0);

          openSvgExportMenu(dlgCardEl, dlgBtnEl);
          assert.strictEqual(dialogChildren.length, 1);
          dlgCard.dataset.svgReady = '0';
          applySvgCardView(dlgCardEl);
          assert.strictEqual(dialogChildren.length, 0, 'hiding card must close open export menu');
          assert.strictEqual(docListeners.size, 0);

          dlgCard.dataset.svgReady = '1';
          openSvgExportMenu(dlgCardEl, dlgBtnEl);
          docListeners.get('keydown')?.({ key: 'Tab', preventDefault() {} });
          assert.strictEqual(dialogChildren.length, 0, 'Tab must close menu');
          openSvgExportMenu(dlgCardEl, dlgBtnEl);
          dlgBtn.focused = false;
          await dialogChildren[0]!.onclick?.({
            detail: 0,
            target: {
              closest: (sel: string) =>
                sel === '.rs-svg-export-item' ? { dataset: { exportFormat: 'png' } } : null,
            },
          });
          assert.strictEqual(
            dlgBtn.focused,
            true,
            'keyboard selection must restore focus to trigger button',
          );
        },
      );
    } finally {
      resetAllClientState();
    }
  },
);
