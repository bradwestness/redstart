/// <reference lib="deno.ns" />
import { executeLocalSlashCommand } from '@rs/commands';
import { handleComposerArrowKey, isCursorOnLastLine } from '@rs/composer_wrap';
import { $ } from '@rs/dom';
import { formatTopbarRepoName } from '@rs/inspector';
import { state } from '@rs/state';
import {
  bindUsagePopoverControls,
  ensureUsagePopoverShell,
  loadAgentQuotaPartial,
  parseWebRateLimitObj,
  renderUsagePill,
  renderUsagePopover,
  resetAgentQuotaState,
} from '@rs/usage';
import { assertCompat as assert } from './assert.ts';
import { flushAsync, resetAllClientState, withAppHooks, withBrowserEnv } from './test_env.ts';

interface MockXhr {
  aborted: boolean;
  _rsQuotaSeq?: number;
  abort: () => void;
}

interface HtmxDetail {
  target: DispatchDomEl;
  xhr: MockXhr;
  shouldSwap?: boolean;
}

interface HtmxEvent {
  type: string;
  detail: HtmxDetail;
}

interface DispatchDomEl {
  hidden: boolean;
  innerHTML: string;
  textContent: string;
  title: string;
  className: string;
  value: string;
  selectionStart: number;
  selectionEnd: number;
  clientWidth: number;
  dataset: Record<string, string>;
  style: Record<string, string>;
  attrs: Record<string, string>;
  setAttribute: (k: string, v: unknown) => void;
  getAttribute: (k: string) => string | null;
  setSelectionRange: (a: number, b: number) => void;
  addEventListener: (type: string, fn: (ev: HtmxEvent) => void) => void;
  dispatch: (type: string, detail: HtmxDetail) => HtmxEvent;
  contains: (node?: unknown) => boolean;
}

class MockKeyboardEvent {
  type: string;
  key: string;
  isComposing = false;
  ctrlKey = false;
  metaKey = false;
  altKey = false;
  shiftKey = false;
  defaultPrevented = false;

  constructor(type: string, init: { key?: string } = {}) {
    this.type = type;
    this.key = init.key ?? '';
  }

  preventDefault(): void {
    this.defaultPrevented = true;
  }
}

function computeWordWrapLineTops(text: string, maxCols: number): number[] {
  const tops: number[] = new Array(text.length).fill(0);
  let row = 0;
  let col = 0;
  let i = 0;
  while (i < text.length) {
    if (text[i] === '\n') {
      tops[i] = row * 20;
      row += 1;
      col = 0;
      i += 1;
      continue;
    }
    if (text[i] === ' ') {
      tops[i] = row * 20;
      col += 1;
      if (col > maxCols) {
        row += 1;
        col = 0;
      }
      i += 1;
      continue;
    }
    let end = i;
    while (end < text.length && text[end] !== ' ' && text[end] !== '\n') end += 1;
    const wordLen = end - i;
    if (col > 0 && col + wordLen > maxCols) {
      row += 1;
      col = 0;
    }
    for (let k = i; k < end; k += 1) {
      if (col >= maxCols) {
        row += 1;
        col = 0;
      }
      tops[k] = row * 20;
      col += 1;
    }
    i = end;
  }
  return tops;
}

Deno.test(
  'usage ring, quota HTMX popover races, /usage click dismissal, and wrapped composer ArrowUp nav',
  async () => {
    resetAllClientState({ basePrefix: '', defaultCwd: '/repo', token: '' });

    const els = new Map<string, DispatchDomEl>();
    const makeDomEl = (): DispatchDomEl => {
      const listeners = new Map<string, Array<(ev: HtmxEvent) => void>>();
      return {
        hidden: false,
        innerHTML: '',
        textContent: '',
        title: '',
        className: '',
        value: '',
        selectionStart: 0,
        selectionEnd: 0,
        clientWidth: 200,
        dataset: {},
        style: {},
        attrs: {},
        setAttribute(k, v) {
          this.attrs[k] = String(v);
        },
        getAttribute(k) {
          return this.attrs[k] ?? null;
        },
        setSelectionRange(a, b) {
          this.selectionStart = a;
          this.selectionEnd = b;
        },
        addEventListener(type, fn) {
          if (!listeners.has(type)) listeners.set(type, []);
          listeners.get(type)!.push(fn);
        },
        dispatch(type, detail) {
          const ev: HtmxEvent = { type, detail };
          for (const fn of listeners.get(type) ?? []) fn(ev);
          return ev;
        },
        contains() {
          return false;
        },
      };
    };
    const getEl = (id: string): DispatchDomEl => {
      let el = els.get(id);
      if (!el) {
        el = makeDomEl();
        els.set(id, el);
      }
      return el;
    };

    let mirrorTextNode: { kind: string; text: string } | null = null;
    let injectedSpans = 0;
    const fakeMirror = {
      style: {},
      setAttribute() {},
      remove() {},
      set textContent(_v: string) {
        mirrorTextNode = null;
      },
      appendChild(node: { kind?: string; text?: string } | null) {
        if (node && node.kind === 'text' && typeof node.text === 'string') {
          assert.ok(
            !node.text.includes('\u200b'),
            'mirror must not inject U+200B break opportunities',
          );
          mirrorTextNode = { kind: 'text', text: node.text };
        } else {
          injectedSpans += 1;
        }
        return node;
      },
    };

    const docListeners = new Map<string, Array<(ev: { target: unknown }) => void>>();
    let mirrorCreated = false;
    const htmxAjaxCalls: Array<{ method: string; url: string; opts: unknown }> = [];
    let getByIdImpl: (id: string) => DispatchDomEl | null = getEl;

    const docObj = {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' } }),
      getElementById: (id: string) => getByIdImpl(id),
      addEventListener: (type: string, fn: (ev: { target: unknown }) => void) => {
        if (!docListeners.has(type)) docListeners.set(type, []);
        docListeners.get(type)!.push(fn);
      },
      body: { appendChild: () => {}, addEventListener: () => {} },
      createElement: (tag: string) => {
        if (tag === 'div' && !mirrorCreated) {
          mirrorCreated = true;
          return fakeMirror;
        }
        return makeDomEl();
      },
      createTextNode: (text: string) => ({ kind: 'text', text }),
      createRange: () => {
        let start = 0;
        let node: { text?: string } | null = null;
        return {
          setStart(n: { text?: string }, s: number) {
            node = n;
            start = s;
          },
          setEnd() {},
          getClientRects() {
            const text = node?.text || mirrorTextNode?.text || '';
            const tops = computeWordWrapLineTops(text, 20);
            const top = tops[Math.min(start, Math.max(0, tops.length - 1))] ?? 0;
            return [{ top, height: 20, width: 8 }];
          },
        };
      },
    };

    try {
      await withBrowserEnv(
        {
          KeyboardEvent: MockKeyboardEvent,
          document: docObj,
          location: { search: '' },
          htmx: {
            trigger() {},
            ajax(method: string, url: string, opts: unknown) {
              htmxAjaxCalls.push({ method, url, opts });
            },
          },
          getComputedStyle: () => ({
            font: '14px sans-serif',
            fontFamily: 'sans-serif',
            fontSize: '14px',
            fontWeight: '400',
            letterSpacing: '0px',
            lineHeight: '20px',
            paddingTop: '0px',
            paddingRight: '0px',
            paddingBottom: '0px',
            paddingLeft: '0px',
            tabSize: '4',
          }),
        },
        async () => {
          bindUsagePopoverControls();
          state.sessionId = 'S1';
          state.activeAgentId = 'agy';
          state.items = [
            { type: 'user', body: 'first older prompt' },
            { type: 'user', body: 'second wrapped prompt that spans more than twenty chars' },
          ];

          const wrappedDraft = 'hello world supercalifragilistic';
          const rawInput = getEl('rs-prompt-input');
          rawInput.value = wrappedDraft;
          rawInput.selectionStart = 'hello world super'.length;
          rawInput.selectionEnd = 'hello world super'.length;
          rawInput.clientWidth = 200;
          const input = $<HTMLTextAreaElement>('rs-prompt-input')!;

          const upEv1 = new KeyboardEvent('keydown', { key: 'ArrowUp' });
          assert.strictEqual(handleComposerArrowKey(upEv1, input), false);
          assert.strictEqual(upEv1.defaultPrevented, false);
          assert.strictEqual(injectedSpans, 0);

          input.selectionStart = 'hello world '.length;
          input.selectionEnd = 'hello world '.length;
          const upEv2 = new KeyboardEvent('keydown', { key: 'ArrowUp' });
          assert.strictEqual(handleComposerArrowKey(upEv2, input), false);

          input.selectionStart = 'hello world super'.length;
          input.selectionEnd = 'hello world super'.length;
          assert.strictEqual(isCursorOnLastLine(input), true);

          input.selectionStart = 5;
          input.selectionEnd = 5;
          const upEv3 = new KeyboardEvent('keydown', { key: 'ArrowUp' });
          assert.strictEqual(handleComposerArrowKey(upEv3, input), true);
          assert.strictEqual(upEv3.defaultPrevented, true);
          assert.strictEqual(
            input.value,
            'second wrapped prompt that spans more than twenty chars',
          );

          const upEv4 = new KeyboardEvent('keydown', { key: 'ArrowUp' });
          assert.strictEqual(handleComposerArrowKey(upEv4, input), true);
          assert.strictEqual(input.value, 'first older prompt');

          const rl1 = parseWebRateLimitObj({ used_percent: 1 });
          const rlHalf = parseWebRateLimitObj({ usedPercent: 0.5 });
          assert.ok(rl1 !== null && rl1.utilization !== null);
          assert.ok(rlHalf !== null && rlHalf.utilization !== null);
          assert.ok(Math.abs(rl1.utilization - 0.01) < 1e-6);
          assert.ok(Math.abs(rlHalf.utilization - 0.005) < 1e-6);

          renderUsagePill();
          const pill = getEl('rs-usage-pill');
          assert.strictEqual(pill.hidden, false);
          assert.ok(pill.innerHTML.includes('rs-context-ring-svg'));
          state.usage = {
            used: 42000,
            max: 100000,
            hasUsed: true,
            inputTokens: null,
            outputTokens: null,
            thoughtTokens: null,
            cachedReadTokens: null,
            cachedWriteTokens: null,
            costAmount: null,
            costCurrency: null,
            rateLimit: null,
          };
          renderUsagePill();
          assert.ok(pill.innerHTML.includes('>42<'));

          const pop = getEl('rs-usage-popover');
          assert.ok(getEl('rs-usage-session-body') && getEl('rs-usage-footer-host'));
          state.usagePopoverOpen = true;
          renderUsagePopover();
          assert.strictEqual(pop.hidden, false);
          state.activeAgentId = 'codex';
          state.usage = null;
          state.usagePopoverOpen = false;
          resetAgentQuotaState();
          renderUsagePill();
          assert.strictEqual(pop.hidden, true);

          els.delete('rs-usage-session-body');
          els.delete('rs-usage-quota-host');
          els.delete('rs-usage-footer-host');
          const boundHost = getEl('rs-usage-quota-host');
          const pop2 = getEl('rs-usage-popover');
          const pop2El = $('rs-usage-popover')!;
          let shellCreated = false;
          getByIdImpl = (id: string) => {
            if (!shellCreated && id === 'rs-usage-session-body') {
              shellCreated = true;
              return null;
            }
            return getEl(id);
          };
          state.activeAgentId = 'agy';
          state.usagePopoverOpen = true;
          ensureUsagePopoverShell(pop2El);
          getByIdImpl = getEl;
          assert.ok(pop2.innerHTML.includes('hx-sync="#rs-usage-quota-host:replace"'));

          const makeXhr = (): MockXhr => ({
            aborted: false,
            abort() {
              this.aborted = true;
            },
          });

          const xhr1 = makeXhr();
          boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr1 });
          state.activeAgentId = 'codex';
          loadAgentQuotaPartial(false);
          assert.strictEqual(xhr1.aborted, true);
          assert.strictEqual(boundHost.dataset.loadedAgent, '');

          const xhr2 = makeXhr();
          boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr2 });
          const swapOk = boundHost.dispatch('htmx:beforeSwap', {
            target: boundHost,
            xhr: xhr2,
            shouldSwap: true,
          });
          assert.strictEqual(swapOk.detail.shouldSwap, true);
          boundHost.dispatch('htmx:afterSwap', { target: boundHost, xhr: xhr2 });
          assert.strictEqual(boundHost.dataset.loadedAgent, 'codex');

          const swapStale = boundHost.dispatch('htmx:beforeSwap', {
            target: boundHost,
            xhr: xhr1,
            shouldSwap: true,
          });
          assert.strictEqual(swapStale.detail.shouldSwap, false);

          const xhr3 = makeXhr();
          boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr3 });
          boundHost.dispatch('htmx:timeout', { target: boundHost, xhr: xhr3 });
          assert.strictEqual(boundHost.dataset.loadedAgent, '');

          state.activeAgentId = 'codex';
          state.usagePopoverOpen = true;
          boundHost.innerHTML =
            '<div class="rs-usage-quota"><button id="btn1">Refresh</button><button id="btn2">All agents</button></div>';
          boundHost.dataset.loadedAgent = 'codex';
          const btn2 = { id: 'btn2' };
          pop2.contains = (node: unknown) =>
            node === btn2 && boundHost.innerHTML.includes('id="btn2"');

          const xhrA = makeXhr();
          boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhrA });
          assert.strictEqual(typeof xhrA._rsQuotaSeq, 'number');
          boundHost.dispatch('htmx:sendAbort', { target: boundHost, xhr: xhrA });
          assert.ok(boundHost.innerHTML.includes('id="btn2"'));
          assert.strictEqual(pop2.contains(btn2), true);

          for (const fn of docListeners.get('click') ?? []) fn({ target: btn2 });
          assert.strictEqual(state.usagePopoverOpen, true);

          const xhrB = makeXhr();
          boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhrB });
          assert.strictEqual(typeof xhrB._rsQuotaSeq, 'number');
          assert.notStrictEqual(xhrB._rsQuotaSeq, xhrA._rsQuotaSeq);
          const swapB = boundHost.dispatch('htmx:beforeSwap', {
            target: boundHost,
            xhr: xhrB,
            shouldSwap: true,
          });
          assert.strictEqual(swapB.detail.shouldSwap, true);
          boundHost.dispatch('htmx:afterSwap', { target: boundHost, xhr: xhrB });
          assert.strictEqual(boundHost.dataset.loadedAgent, 'codex');
          const swapAbortedA = boundHost.dispatch('htmx:beforeSwap', {
            target: boundHost,
            xhr: xhrA,
            shouldSwap: true,
          });
          assert.strictEqual(swapAbortedA.detail.shouldSwap, false);

          let closedConfigCount = 0;
          await withAppHooks(
            {
              closeConfigPopover: () => {
                closedConfigCount += 1;
              },
            },
            async () => {
              state.activeAgentId = 'agy';
              state.usagePopoverOpen = false;
              pop2.hidden = true;
              pop2.contains = () => false;
              const sendBtn = makeDomEl();
              const htmxCountBefore = htmxAjaxCalls.length;
              const slashPromise = executeLocalSlashCommand('/usage');
              for (const fn of docListeners.get('click') ?? []) fn({ target: sendBtn });
              assert.strictEqual(closedConfigCount, 1);
              assert.strictEqual(state.usagePopoverOpen, true);
              assert.strictEqual(pop2.hidden, false);
              assert.ok(htmxAjaxCalls.length > htmxCountBefore);
              assert.strictEqual(await slashPromise, true);
              await flushAsync();
              for (const fn of docListeners.get('click') ?? []) fn({ target: sendBtn });
              assert.strictEqual(state.usagePopoverOpen, false);
              assert.strictEqual(pop2.hidden, true);
            },
          );
        },
      );
    } finally {
      resetAllClientState();
    }
  },
);

Deno.test('formatTopbarRepoName extracts repo basename while preserving home and root', () => {
  assert.strictEqual(formatTopbarRepoName('/Users/alex/source/repos/beacon-api/'), 'beacon-api');
  assert.strictEqual(formatTopbarRepoName('/var/home/alex/projects/redstart'), 'redstart');
  assert.strictEqual(formatTopbarRepoName('C:\\Users\\alex\\work\\my-app\\'), 'my-app');
  assert.strictEqual(formatTopbarRepoName('/Users/alex'), '~');
  assert.strictEqual(formatTopbarRepoName('/'), '/');
  assert.strictEqual(formatTopbarRepoName('  '), '');
});
