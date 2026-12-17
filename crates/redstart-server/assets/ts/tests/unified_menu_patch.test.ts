import { assertCompat as assert } from './assert.ts';
import { reconcileUnifiedList, type UnifiedListEntry } from '@rs/unified_menu_dom';
import type { UnifiedSessionRecord } from '@rs/unified_menu_logic';
import { patchSessionLiveAndMetaUi } from '@rs/session_badges';
import { makeMockDocument, makeMockEl, type MockElement } from './mock_dom.ts';
import { withBrowserEnv } from './test_env.ts';

function makeItem(overrides: Partial<UnifiedSessionRecord> = {}): UnifiedSessionRecord {
  return {
    host_id: 'h1',
    host_name: 'mac',
    host_web_url: '',
    host_ws_url: '',
    is_self: true,
    agent_id: 'agy',
    agent_label: 'Antigravity',
    session_id: 's-1',
    title: 'Session One',
    cwd: '/repo',
    updated_at: 1_700_000_000,
    pinned: false,
    archived: false,
    active_turn: { agent_id: 'agy', session_id: 's-1', label: 'Thinking…' },
    live_state: 'active_turn',
    ...overrides,
  };
}

function makeRowEntry(
  item: UnifiedSessionRecord,
  isActive = false,
  snippet = '',
): UnifiedListEntry {
  return {
    kind: 'row',
    item,
    opts: { isActive, showHost: false, showAgent: false, snippet },
  };
}

function attachHydratingRowFactory(doc: ReturnType<typeof makeMockDocument>): void {
  const origCreate = doc.createElement;
  doc.createElement = (tag: string): MockElement => {
    const el = origCreate(tag);
    let inner = '';
    Object.defineProperty(el, 'innerHTML', {
      configurable: true,
      get: () => inner,
      set: (val: string) => {
        inner = val;
        if (el.classList.contains('rs-session-row') && val.includes('rs-session-meta')) {
          el.children.length = 0;
          const meta = origCreate('div');
          meta.className = 'rs-session-meta';
          const title = origCreate('div');
          title.className = 'rs-session-title';
          if (val.includes('rs-live-dot')) {
            const dot = origCreate('span');
            dot.className = val.includes('is-live-ok') ? 'rs-live-dot is-live-ok' : 'rs-live-dot';
            title.appendChild(dot);
          }
          const titleText = origCreate('span');
          titleText.className = 'rs-session-title-text';
          title.appendChild(titleText);
          const submeta = origCreate('div');
          submeta.className = 'rs-session-submeta';
          meta.appendChild(title);
          meta.appendChild(submeta);
          const actions = origCreate('div');
          actions.className = 'rs-row-actions';
          const pinBtn = origCreate('button');
          pinBtn.setAttribute('data-action', 'pin');
          actions.appendChild(pinBtn);
          el.appendChild(meta);
          el.appendChild(actions);
        }
      },
    });
    return el;
  };
}

Deno.test('reconcileUnifiedList preserves row, dot, and action nodes across active-turn label churn', async () => {
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });
  attachHydratingRowFactory(doc);

  await withBrowserEnv({ document: doc }, () => {
    const list = listEl as unknown as HTMLElement;
    const s1 = makeItem({ session_id: 's-1', title: 'Alpha' });
    const s2 = makeItem({ session_id: 's-2', title: 'Beta', updated_at: 1_699_999_900 });
    reconcileUnifiedList(list, [], [makeRowEntry(s1, true), makeRowEntry(s2)], 'Empty', () => {});

    assert.strictEqual(listEl.children.length, 2);
    const row1 = listEl.children[0]!;
    const row2 = listEl.children[1]!;
    const dot1 = row1.querySelector('.rs-live-dot');
    const pinBtn1 = row1.querySelector('button[data-action="pin"]');
    assert.ok(dot1 && pinBtn1);

    // Count innerHTML mutations on row1's wrapper; none should occur on label churn or title/age patch.
    let row1InnerWrites = 0;
    const origDesc = Object.getOwnPropertyDescriptor(row1, 'innerHTML')!;
    Object.defineProperty(row1, 'innerHTML', {
      configurable: true,
      get: () => origDesc.get!.call(row1),
      set: (v: string) => {
        row1InnerWrites += 1;
        origDesc.set!.call(row1, v);
      },
    });

    // Label changes on both active sessions (Thinking -> Running -> Responding).
    const s1Next = makeItem({
      session_id: 's-1',
      title: 'Alpha Renamed',
      active_turn: { agent_id: 'agy', session_id: 's-1', label: 'Running cargo test…' },
    });
    const s2Next = makeItem({
      session_id: 's-2',
      title: 'Beta',
      updated_at: 1_699_999_900,
      active_turn: { agent_id: 'agy', session_id: 's-2', label: 'Responding…' },
    });
    reconcileUnifiedList(
      list,
      [],
      [makeRowEntry(s1Next, true), makeRowEntry(s2Next)],
      'Empty',
      () => {},
    );

    assert.strictEqual(listEl.children[0], row1, 'row1 DOM node must be reused');
    assert.strictEqual(listEl.children[1], row2, 'row2 DOM node must be reused');
    assert.strictEqual(
      row1.querySelector('.rs-live-dot'),
      dot1,
      'live dot must not restart animation',
    );
    assert.strictEqual(
      row1.querySelector('button[data-action="pin"]'),
      pinBtn1,
      'pin button must not be recreated when only title/label changes',
    );
    assert.strictEqual(row1.querySelector('.rs-session-title-text')?.textContent, 'Alpha Renamed');
    assert.strictEqual(row1InnerWrites, 0, 'outer row innerHTML must not be rewritten');
  });
});

interface CapturedListener {
  type: string;
  fn: () => void;
  capture: boolean;
}

function parseCapture(opts?: boolean | EventListenerOptions): boolean {
  return typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
}

async function withGlobalListenerSpy(
  fn: (spy: {
    listeners: CapturedListener[];
    dispatch: (type: string, capture: boolean) => number;
  }) => Promise<void> | void,
): Promise<void> {
  const listeners: CapturedListener[] = [];
  const origAdd = globalThis.addEventListener;
  const origRemove = globalThis.removeEventListener;
  globalThis.addEventListener = ((
    type: string,
    listener: () => void,
    opts?: boolean | AddEventListenerOptions,
  ) => {
    const capture = parseCapture(opts);
    if (!listeners.some((l) => l.type === type && l.fn === listener && l.capture === capture)) {
      listeners.push({ type, fn: listener, capture });
    }
  }) as typeof globalThis.addEventListener;
  globalThis.removeEventListener = ((
    type: string,
    listener: () => void,
    opts?: boolean | EventListenerOptions,
  ) => {
    const capture = parseCapture(opts);
    const idx = listeners.findIndex(
      (l) => l.type === type && l.fn === listener && l.capture === capture,
    );
    if (idx !== -1) listeners.splice(idx, 1);
  }) as typeof globalThis.removeEventListener;
  try {
    await fn({
      listeners,
      dispatch(type: string, capture: boolean): number {
        const matching = listeners.filter((l) => l.type === type && l.capture === capture);
        for (const entry of matching) entry.fn();
        return matching.length;
      },
    });
  } finally {
    globalThis.addEventListener = origAdd;
    globalThis.removeEventListener = origRemove;
  }
}

Deno.test('reconcileUnifiedList defers structural reorder and removal during pointerdown until pointerup', async () => {
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  await withGlobalListenerSpy(async (spy) => {
    await withBrowserEnv({ document: doc }, async () => {
      const list = listEl as unknown as HTMLElement;
      const s1 = makeItem({ session_id: 's-1', title: 'First' });
      const s2 = makeItem({ session_id: 's-2', title: 'Second' });
      reconcileUnifiedList(list, [], [makeRowEntry(s1), makeRowEntry(s2)], 'Empty', () => {});
      const row1 = listEl.children[0]!;
      const row2 = listEl.children[1]!;

      // Press pointer down on the list.
      listEl.dispatchEvent({ type: 'pointerdown' });

      // Attempt to reorder (s2 before s1) and add s3 while pressed; DOM order must stay frozen.
      let flushed = false;
      const s3 = makeItem({ session_id: 's-3', title: 'Third' });
      const flushDone = new Promise<void>((resolve) => {
        reconcileUnifiedList(
          list,
          [],
          [makeRowEntry(s2), makeRowEntry(s1), makeRowEntry(s3)],
          'Empty',
          () => {},
          () => {
            flushed = true;
            reconcileUnifiedList(
              list,
              [],
              [makeRowEntry(s2), makeRowEntry(s1), makeRowEntry(s3)],
              'Empty',
              () => {},
            );
            resolve();
          },
        );
      });
      assert.strictEqual(listEl.children.length, 2);
      assert.strictEqual(listEl.children[0], row1);
      assert.strictEqual(listEl.children[1], row2);

      // `blur` is target-phase (non-capture) so descendant blur does not release early.
      assert.strictEqual(spy.dispatch('blur', true), 0);
      assert.strictEqual(flushed, false);

      // Release pointer in capture phase -> all listeners detached and deferred flush runs.
      assert.strictEqual(spy.dispatch('pointerup', true), 1);
      assert.strictEqual(spy.listeners.length, 0, 'all global release listeners must be removed');
      await flushDone;
      assert.strictEqual(flushed, true);
      assert.strictEqual(listEl.children.length, 3);
      assert.strictEqual(listEl.children[0], row2);
      assert.strictEqual(listEl.children[1], row1);
    });
  });
});

Deno.test('reconcileUnifiedList pointer guard ignores non-primary buttons/pointers and releases on contextmenu', async () => {
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  await withGlobalListenerSpy(async (spy) => {
    await withBrowserEnv({ document: doc }, async () => {
      const list = listEl as unknown as HTMLElement;
      const s1 = makeItem({ session_id: 's-1', title: 'First' });
      const s2 = makeItem({ session_id: 's-2', title: 'Second' });
      const s3 = makeItem({ session_id: 's-3', title: 'Third' });
      reconcileUnifiedList(list, [], [makeRowEntry(s1), makeRowEntry(s2)], 'Empty', () => {});

      // Right-click, middle-click, and secondary touch pointer must neither attach listeners nor freeze.
      for (
        const ev of [
          { type: 'pointerdown', button: 2, isPrimary: true },
          { type: 'pointerdown', button: 1, isPrimary: true },
          { type: 'pointerdown', button: 0, isPrimary: false },
        ]
      ) {
        listEl.dispatchEvent(ev);
        assert.strictEqual(spy.listeners.length, 0);
      }
      reconcileUnifiedList(
        list,
        [],
        [makeRowEntry(s2), makeRowEntry(s1), makeRowEntry(s3)],
        'Empty',
        () => {},
      );
      assert.strictEqual(listEl.children.length, 3);

      // macOS Ctrl+Click reports button === 0 and emits capture-phase `contextmenu` without `pointerup`.
      listEl.dispatchEvent({ type: 'pointerdown', button: 0, isPrimary: true, ctrlKey: true });
      let flushed = false;
      const flushDone = new Promise<void>((resolve) => {
        reconcileUnifiedList(list, [], [], 'Empty', () => {}, () => {
          flushed = true;
          reconcileUnifiedList(list, [], [], 'Empty', () => {});
          resolve();
        });
      });
      assert.strictEqual(listEl.children.length, 3, 'empty transition deferred while pressed');

      assert.strictEqual(spy.dispatch('contextmenu', true), 1);
      assert.strictEqual(spy.listeners.length, 0, 'contextmenu must detach all global listeners');
      await flushDone;
      assert.strictEqual(flushed, true);
      assert.strictEqual(listEl.children.length, 0);
    });
  });
});

Deno.test('reconcileUnifiedList pointer guard skips freezing when globalThis.addEventListener is absent', async () => {
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });
  const origAdd = globalThis.addEventListener;
  Object.defineProperty(globalThis, 'addEventListener', {
    configurable: true,
    writable: true,
    value: undefined,
  });
  try {
    await withBrowserEnv({ document: doc }, () => {
      const list = listEl as unknown as HTMLElement;
      const s1 = makeItem({ session_id: 's-1', title: 'First' });
      const s2 = makeItem({ session_id: 's-2', title: 'Second' });
      reconcileUnifiedList(list, [], [makeRowEntry(s1)], 'Empty', () => {});
      listEl.dispatchEvent({ type: 'pointerdown', button: 0, isPrimary: true });
      reconcileUnifiedList(list, [], [makeRowEntry(s2), makeRowEntry(s1)], 'Empty', () => {});
      assert.strictEqual(listEl.children.length, 2);
    });
  } finally {
    Object.defineProperty(globalThis, 'addEventListener', {
      configurable: true,
      writable: true,
      value: origAdd,
    });
  }
});

Deno.test('patchSessionLiveAndMetaUi updates label text in place without replacing rs-live-dot', () => {
  const row = makeMockEl('div');
  const live = makeMockEl('div');
  live.className = 'rs-session-live';
  const dot = makeMockEl('span');
  dot.className = 'rs-live-dot';
  const label = makeMockEl('span');
  label.textContent = 'Thinking…';
  live.appendChild(dot);
  live.appendChild(label);
  row.appendChild(live);

  patchSessionLiveAndMetaUi(
    row as unknown as HTMLElement,
    { sessionId: 's-1' },
    { agent_id: 'agy', session_id: 's-1', label: 'Running tests…' },
  );
  assert.strictEqual(live.children[0], dot);
  assert.strictEqual(label.textContent, 'Running tests…');
});
