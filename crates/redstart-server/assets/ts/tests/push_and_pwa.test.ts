/// <reference lib="deno.ns" />
import { apiClient } from '@rs/api';
import { initPushPrefs, refreshPushEndpoints } from '@rs/push_prefs';
import { initPwa, syncThemeColorMeta, triggerPwaInstall } from '@rs/pwa';
import { assert, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('push_prefs: loads endpoints, renders controls, saves, tests, and deletes', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok-1' });

  const section = makeMockEl('div', 'rs-pref-push-section');
  const badge = makeMockEl('span', 'rs-pref-push-badge');
  const status = makeMockEl('div', 'rs-pref-push-status');
  const list = makeMockEl('div', 'rs-pref-push-list');
  const addToggle = makeMockEl('button', 'rs-pref-push-add-toggle');
  const form = makeMockEl('form', 'rs-pref-push-form');
  form.hidden = true;
  const kindSel = makeMockEl('select', 'rs-push-kind');
  kindSel.value = 'ntfy';
  const labelInput = makeMockEl('input', 'rs-push-label');
  const urlInput = makeMockEl('input', 'rs-push-url');
  const tokenInput = makeMockEl('input', 'rs-push-token');
  const saveBtn = makeMockEl('button', 'rs-push-save');
  const cancelBtn = makeMockEl('button', 'rs-push-cancel');
  const eventsWrap = makeMockEl('div', 'rs-push-events');
  const cbPerm = makeMockEl('input');
  cbPerm.dataset.pushEvent = 'permission';
  cbPerm.checked = true;
  eventsWrap.appendChild(cbPerm);
  section.appendChild(list);
  section.appendChild(form);
  form.appendChild(saveBtn);
  form.appendChild(cancelBtn);

  const doc = makeMockDocument({
    'rs-pref-push-section': section,
    'rs-pref-push-badge': badge,
    'rs-pref-push-status': status,
    'rs-pref-push-list': list,
    'rs-pref-push-add-toggle': addToggle,
    'rs-pref-push-form': form,
    'rs-push-kind': kindSel,
    'rs-push-label': labelInput,
    'rs-push-url': urlInput,
    'rs-push-token': tokenInput,
    'rs-push-save': saveBtn,
    'rs-push-cancel': cancelBtn,
    'rs-push-events': eventsWrap,
  });

  let stored = [
    {
      id: 'push-1',
      label: 'Tailnet ntfy',
      kind: 'ntfy',
      url: 'https://ntfy.tail.ts.net/redstart',
      has_auth_token: true,
      events: ['permission'],
      enabled: true,
      last_status: 'ok',
    },
  ];
  let deletedId = '';
  let testedPath = '';

  apiClient.get = <T>(path: string): Promise<T> => {
    assertStrictEqual(path, '/api/push/endpoints');
    return Promise.resolve({
      has_enabled_endpoints: stored.some((s) => s.enabled),
      endpoints: stored,
    } as T);
  };
  apiClient.post = <T>(path: string, body: unknown): Promise<T | null> => {
    if (path.endsWith('/test')) {
      testedPath = path;
      return Promise.resolve({ ok: true, status_code: 200, message: 'Delivered (HTTP 200)' } as T);
    }
    const payload = body as {
      id?: string;
      label: string;
      kind: string;
      url: string;
      enabled?: boolean;
    };
    if (payload.id) {
      stored = stored.map((ep) =>
        ep.id === payload.id ? { ...ep, enabled: Boolean(payload.enabled) } : ep
      );
    } else {
      stored = [
        ...stored,
        {
          id: 'push-2',
          label: payload.label,
          kind: payload.kind,
          url: payload.url,
          has_auth_token: false,
          events: ['permission'],
          enabled: true,
          last_status: 'ok',
        },
      ];
    }
    return Promise.resolve({ ok: true } as T);
  };

  await withBrowserEnv(
    {
      document: doc,
      fetch: (url: string, init?: { method?: string }) => {
        if (init?.method === 'DELETE') {
          deletedId = url;
          stored = stored.filter((ep) => !url.endsWith(ep.id));
          return Promise.resolve(new Response(JSON.stringify({ ok: true }), { status: 200 }));
        }
        return Promise.resolve(new Response('{}', { status: 200 }));
      },
    },
    async () => {
      initPushPrefs();
      await refreshPushEndpoints();
      assertStrictEqual(badge.textContent, '1 active');
      assertStrictEqual(list.children.length, 1);

      // Test button triggers POST /test.
      const testBtn = list.querySelector('[data-push-action="test"]');
      testBtn?.dispatchEvent({ type: 'click' });
      await flushAsync();
      assertStrictEqual(testedPath, '/api/push/endpoints/push-1/test');
      assert(status.textContent.includes('Delivered'), 'status shows Delivered');

      // Toggle add form and submit new target.
      addToggle.dispatchEvent({ type: 'click' });
      assertStrictEqual(form.hidden, false);
      labelInput.value = 'Home Webhook';
      urlInput.value = 'https://hooks.tail.ts.net/redstart';
      tokenInput.value = '';
      form.dispatchEvent({ type: 'submit', preventDefault() {} });
      await flushAsync();
      assertStrictEqual(form.hidden, true);
      assertStrictEqual(badge.textContent, '2 active');

      // Delete first target.
      const delBtn = list.querySelector('[data-push-action="delete"]');
      delBtn?.dispatchEvent({ type: 'click' });
      await flushAsync();
      assert(deletedId.endsWith('/acp/api/push/endpoints/push-1'), 'delete called for push-1');
      assertStrictEqual(badge.textContent, '1 active');
    },
  );
});

Deno.test('push_prefs: scans LAN Cast speakers and toggles cast form fields', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok-2' });

  const section = makeMockEl('div', 'rs-pref-push-section');
  const badge = makeMockEl('span', 'rs-pref-push-badge');
  const status = makeMockEl('div', 'rs-pref-push-status');
  const list = makeMockEl('div', 'rs-pref-push-list');
  const scanBtn = makeMockEl('button', 'rs-speaker-scan-btn');
  const scanResults = makeMockEl('div', 'rs-speaker-scan-results');
  scanResults.hidden = true;
  const kindSel = makeMockEl('select', 'rs-push-kind');
  kindSel.value = 'ntfy';
  const labelInput = makeMockEl('input', 'rs-push-label');
  const urlInput = makeMockEl('input', 'rs-push-url');
  const tokenInput = makeMockEl('input', 'rs-push-token');

  const doc = makeMockDocument({
    'rs-pref-push-section': section,
    'rs-pref-push-badge': badge,
    'rs-pref-push-status': status,
    'rs-pref-push-list': list,
    'rs-speaker-scan-btn': scanBtn,
    'rs-speaker-scan-results': scanResults,
    'rs-push-kind': kindSel,
    'rs-push-label': labelInput,
    'rs-push-url': urlInput,
    'rs-push-token': tokenInput,
  });

  let stored: Array<Record<string, unknown>> = [];
  apiClient.get = <T>(path: string): Promise<T> => {
    if (path === '/api/speakers/discover') {
      return Promise.resolve({
        speakers: [
          {
            id: 'sp-1',
            name: 'Office Nest Mini',
            model: 'Google Nest Mini',
            host: '192.168.1.42',
            port: 8009,
            url: 'cast://192.168.1.42:8009',
          },
        ],
        tts: {
          neural_configured: false,
          neural_host: null,
          os_fallback: 'espeak-ng',
          ready: true,
        },
      } as T);
    }
    return Promise.resolve({ has_enabled_endpoints: stored.length > 0, endpoints: stored } as T);
  };
  apiClient.post = <T>(_path: string, body: unknown): Promise<T | null> => {
    const payload = body as { label: string; kind: string; url: string };
    stored = [
      ...stored,
      {
        id: 'push-cast-1',
        label: payload.label,
        kind: payload.kind,
        url: payload.url,
        has_auth_token: false,
        events: ['permission', 'turn_completed'],
        enabled: true,
      },
    ];
    return Promise.resolve({ ok: true } as T);
  };

  await withBrowserEnv({ document: doc }, async () => {
    initPushPrefs();
    kindSel.value = 'cast';
    kindSel.dispatchEvent({ type: 'change' });
    assertStrictEqual(tokenInput.hidden, true);
    assert(urlInput.placeholder.startsWith('cast://'), 'cast placeholder applied');

    scanBtn.dispatchEvent({ type: 'click' });
    await flushAsync();
    assertStrictEqual(scanResults.hidden, false);
    assert(status.textContent.includes('Found 1 LAN speaker'), 'scan status reported');

    const addBtn = scanResults.querySelector('[data-speaker-add="cast://192.168.1.42:8009"]');
    addBtn?.dispatchEvent({ type: 'click' });
    await flushAsync();
    assertStrictEqual(badge.textContent, '1 active');
    assertStrictEqual(stored[0]?.kind, 'cast');
  });
});

Deno.test(
  'pwa: registers service worker, handles install prompt, and syncs theme-color',
  async () => {
    resetAllClientState({ basePrefix: '/acp', token: '' });
    const meta = makeMockEl('meta', 'rs-theme-color');
    const row = makeMockEl('div', 'rs-pref-pwa-row');
    row.hidden = true;
    const badge = makeMockEl('span', 'rs-pref-pwa-badge');
    const btn = makeMockEl('button', 'rs-pref-pwa-install');
    const doc = makeMockDocument({
      'rs-theme-color': meta,
      'rs-pref-pwa-row': row,
      'rs-pref-pwa-badge': badge,
      'rs-pref-pwa-install': btn,
    });
    doc.documentElement.setAttribute('data-theme', 'light');

    let registeredUrl = '';
    let registeredScope = '';
    const listeners = new Map<string, Array<(ev: unknown) => void>>();

    await withBrowserEnv(
      {
        document: doc,
        navigator: {
          serviceWorker: {
            register(url: string, opts?: { scope?: string }) {
              registeredUrl = url;
              registeredScope = opts?.scope ?? '';
              return Promise.resolve({});
            },
          },
        },
        matchMedia: () => ({ matches: false }),
        addEventListener: (type: string, fn: (ev: unknown) => void) => {
          const list = listeners.get(type) ?? [];
          list.push(fn);
          listeners.set(type, list);
        },
      },
      async () => {
        initPwa();
        assertStrictEqual(registeredUrl, '/acp/sw.js');
        assertStrictEqual(registeredScope, '/acp/');
        assertStrictEqual(meta.getAttribute('content'), '#f8f9fb');

        doc.documentElement.setAttribute('data-theme', 'dark');
        syncThemeColorMeta();
        assertStrictEqual(meta.getAttribute('content'), '#14171d');

        let prompted = false;
        const bip = {
          preventDefault() {},
          prompt() {
            prompted = true;
            return Promise.resolve();
          },
          userChoice: Promise.resolve({ outcome: 'accepted' as const, platform: 'web' }),
        };
        for (const fn of listeners.get('beforeinstallprompt') ?? []) fn(bip);
        assertStrictEqual(row.hidden, false);
        assertStrictEqual(badge.textContent, 'Ready');

        const outcome = await triggerPwaInstall();
        assertStrictEqual(prompted, true);
        assertStrictEqual(outcome, 'accepted');
        assertStrictEqual(btn.hidden, true);
      },
    );
  },
);
