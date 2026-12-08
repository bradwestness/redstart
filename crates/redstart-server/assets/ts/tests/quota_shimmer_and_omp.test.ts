/// <reference lib="deno.ns" />
import { $ } from '@rs/dom';
import { selectSession } from '@rs/history';
import { canonicalAgentBrand, state } from '@rs/state';
import {
  ensureUsagePopoverShell,
  loadAgentQuotaPartial,
  renderQuotaLoadingShimmer,
  resetAgentQuotaState,
} from '@rs/usage';
import { assertCompat as assert } from './assert.ts';
import { resetAllClientState, withAppHooks, withBrowserEnv } from './test_env.ts';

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

Deno.test(
  'selectSession adopts authoritative cwd returned by /api/sessions/{id}/open',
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
    const fakeWs = { readyState: 1 } as unknown as WebSocket;

    await withBrowserEnv(
      {
        document: {
          getElementById: (id: string) =>
            id === 'rs-session-list' || id === 'rs-timeline' ? null : getEl(id),
          querySelector: () => null,
          addEventListener: () => {},
          documentElement: { setAttribute: () => {} },
        },
        window: {
          WebSocket: { OPEN: 1 },
          location: { origin: 'http://127.0.0.1:9123', pathname: '/' },
        },
        fetch: (url: string) => {
          const payload = String(url).includes('/open')
            ? {
              session_id: 's-omp-1',
              cwd: '/Users/dev/real-repo',
              loaded_from_agent: true,
              items: [],
              plan: [],
              config_options: [],
              available_commands: [],
            }
            : {};
          return Promise.resolve({
            ok: true,
            json: () => Promise.resolve(payload),
            text: () => Promise.resolve(JSON.stringify(payload)),
          });
        },
      },
      async () => {
        resetAllClientState();
        state.ws = fakeWs;
        state.activeAgentId = 'omp';
        state.cwd = '/private/tmp/stale-dir';
        await withAppHooks(
          {
            fetchSessionQueue: () => Promise.resolve(),
            renderConfigOptions: () => {},
            syncComposerActionButton: () => {},
            refreshInspector: () => Promise.resolve(),
            refreshAttentionInbox: () => {},
          },
          async () => {
            await selectSession(
              { sessionId: 's-omp-1', cwd: '/private/tmp/stale-dir', title: 'OMP' },
              false,
            );
            assert.strictEqual(state.cwd, '/Users/dev/real-repo');
            const rec = state.sessions.find((s) => s.sessionId === 's-omp-1');
            assert.strictEqual(rec?.cwd, '/Users/dev/real-repo');
          },
        );
      },
    );
  },
);

Deno.test('sanitizeSessionTitle strips leading PUA Nerd Font prefixes while preserving emoji', async () => {
  const { sanitizeSessionTitle, normalizeSession } = await import('../sessions.ts');
  assert.strictEqual(
    sanitizeSessionTitle('\uE702 DALLIN: Summarize stories'),
    'DALLIN: Summarize stories',
  );
  assert.strictEqual(
    sanitizeSessionTitle('\u{F024B} SKILL: Work backlog'),
    'SKILL: Work backlog',
  );
  assert.strictEqual(sanitizeSessionTitle('🚀 Deploy v0.2.0'), '🚀 Deploy v0.2.0');
  assert.strictEqual(sanitizeSessionTitle('   '), null);
  const norm = normalizeSession({ sessionId: 's-1', title: '\uE702 GANTT: Plan inputs' });
  assert.strictEqual(norm?.title, 'GANTT: Plan inputs');
});
