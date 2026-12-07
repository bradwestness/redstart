/// <reference lib="deno.ns" />
import { $ } from '@rs/dom';
import { canonicalAgentBrand, state } from '@rs/state';
import {
  ensureUsagePopoverShell,
  loadAgentQuotaPartial,
  renderQuotaLoadingShimmer,
  resetAgentQuotaState,
} from '@rs/usage';
import { assertCompat as assert } from './assert.ts';
import { resetAllClientState, withBrowserEnv } from './test_env.ts';

interface MockXhr {
  aborted: boolean;
  _rsQuotaSeq?: number;
  _rsQuotaAgent?: string;
  abort: () => void;
}

interface MockQuotaEl {
  hidden: boolean;
  innerHTML: string;
  dataset: Record<string, string>;
  attrs: Record<string, string>;
  classes: Set<string>;
  classList: {
    toggle: (cls: string, force?: boolean) => boolean;
    contains: (cls: string) => boolean;
  };
  setAttribute: (k: string, v: string) => void;
  removeAttribute: (k: string) => void;
  getAttribute: (k: string) => string | null;
  addEventListener: (type: string, fn: (ev: { type: string; detail: unknown }) => void) => void;
  dispatch: (type: string, detail: unknown) => { type: string; detail: unknown };
}

function makeMockEl(): MockQuotaEl {
  const listeners = new Map<string, Array<(ev: { type: string; detail: unknown }) => void>>();
  const classes = new Set<string>();
  const attrs: Record<string, string> = {};
  return {
    hidden: false,
    innerHTML: '',
    dataset: {},
    attrs,
    classes,
    classList: {
      toggle(cls: string, force?: boolean) {
        if (force === true) {
          classes.add(cls);
          return true;
        }
        if (force === false) {
          classes.delete(cls);
          return false;
        }
        if (classes.has(cls)) {
          classes.delete(cls);
          return false;
        }
        classes.add(cls);
        return true;
      },
      contains(cls: string) {
        return classes.has(cls);
      },
    },
    setAttribute(k: string, v: string) {
      attrs[k] = String(v);
    },
    removeAttribute(k: string) {
      delete attrs[k];
    },
    getAttribute(k: string): string | null {
      return attrs[k] ?? null;
    },
    addEventListener(type: string, fn: (ev: { type: string; detail: unknown }) => void) {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    dispatch(type: string, detail: unknown) {
      const ev = { type, detail };
      for (const fn of listeners.get(type) ?? []) fn(ev);
      return ev;
    },
  };
}

Deno.test('canonicalAgentBrand recognizes omp and avoids substring false positives', () => {
  assert.strictEqual(canonicalAgentBrand('omp'), 'omp');
  assert.strictEqual(canonicalAgentBrand('OMP'), 'omp');
  assert.strictEqual(canonicalAgentBrand('omp-work'), 'omp');
  assert.strictEqual(canonicalAgentBrand('work_omp'), 'omp');
  assert.strictEqual(canonicalAgentBrand('oh-my-pi'), 'omp');
  assert.strictEqual(canonicalAgentBrand('composer'), 'agy');
  assert.strictEqual(canonicalAgentBrand('autocomplete'), 'agy');
  assert.strictEqual(canonicalAgentBrand('qwen'), 'qwen');
});

Deno.test(
  'account quota flyout renders loading shimmer on open and toggles loading state on refresh',
  async () => {
    const els = new Map<string, MockQuotaEl>();
    const getEl = (id: string): MockQuotaEl => {
      let el = els.get(id);
      if (!el) {
        el = makeMockEl();
        els.set(id, el);
      }
      return el;
    };

    let shellCreated = false;
    await withBrowserEnv(
      {
        document: {
          getElementById: (id: string) => {
            if (!shellCreated && id === 'rs-usage-session-body') {
              shellCreated = true;
              return null;
            }
            return getEl(id);
          },
          querySelector: () => null,
          addEventListener: () => {},
          documentElement: { setAttribute: () => {} },
        },
        window: {
          htmx: {
            trigger: () => {},
            ajax: () => {},
          },
        },
      },
      () => {
        resetAllClientState();
        const shimmer = renderQuotaLoadingShimmer();
        assert.ok(shimmer.includes('class="rs-quota-shimmer"'));
        assert.ok(shimmer.includes('role="status"'));
        assert.ok(shimmer.includes('aria-label="Checking account quota"'));
        assert.ok(shimmer.includes('class="rs-quota-shimmer-track"'));

        const pop = $('rs-usage-popover')!;
        ensureUsagePopoverShell(pop);
        const host = getEl('rs-usage-quota-host');

        state.activeAgentId = 'omp';
        state.usagePopoverOpen = true;
        loadAgentQuotaPartial(false);

        assert.ok(host.innerHTML.includes('rs-quota-shimmer'));
        assert.ok(!host.innerHTML.includes('Checking account quota…'));
        assert.strictEqual(host.classList.contains('is-quota-loading'), true);
        assert.strictEqual(host.getAttribute('aria-busy'), 'true');

        // In-flight HTMX swap clears loading class and aria-busy.
        const xhr1: MockXhr = {
          aborted: false,
          abort() {
            this.aborted = true;
          },
        };
        host.dispatch('htmx:beforeRequest', { target: host, xhr: xhr1 });
        assert.strictEqual(host.classList.contains('is-quota-loading'), true);
        host.innerHTML =
          '<div class="rs-usage-quota"><button id="refresh-btn">Refresh</button></div>';
        host.dispatch('htmx:afterSwap', { target: host, xhr: xhr1 });
        assert.strictEqual(host.classList.contains('is-quota-loading'), false);
        assert.strictEqual(host.getAttribute('aria-busy'), null);

        // In-flyout Refresh sets loading shimmer class without detaching existing buttons.
        const xhr2: MockXhr = {
          aborted: false,
          abort() {
            this.aborted = true;
          },
        };
        host.dispatch('htmx:beforeRequest', { target: host, xhr: xhr2 });
        assert.strictEqual(host.classList.contains('is-quota-loading'), true);
        assert.strictEqual(host.getAttribute('aria-busy'), 'true');
        assert.ok(host.innerHTML.includes('id="refresh-btn"'));

        // Timeout clears loading state cleanly.
        host.dispatch('htmx:timeout', { target: host, xhr: xhr2 });
        assert.strictEqual(host.classList.contains('is-quota-loading'), false);
        assert.strictEqual(host.getAttribute('aria-busy'), null);

        // Reset clears loading state cleanly.
        const xhr3: MockXhr = {
          aborted: false,
          abort() {
            this.aborted = true;
          },
        };
        host.dispatch('htmx:beforeRequest', { target: host, xhr: xhr3 });
        assert.strictEqual(host.classList.contains('is-quota-loading'), true);
        resetAgentQuotaState();
        assert.strictEqual(host.classList.contains('is-quota-loading'), false);
        assert.strictEqual(host.getAttribute('aria-busy'), null);
        assert.strictEqual(xhr3.aborted, true);
      },
    );
  },
);
