import { assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';
import { initFleetCommandCenter, syncFleetPrefsFromHost } from '@rs/fleet';
import { areFeatureTipsEnabled, getNudgeState } from '@rs/nudges';
import { applyBusySendModeFromServer, setBusySendMode } from '@rs/prefs';
import { prefs } from '@rs/tts';
import { boot } from '@rs/ws';

function makeMemoryStorage(): {
  storageMap: Map<string, string>;
  storage: {
    getItem: (k: string) => string | null;
    setItem: (k: string, v: string) => void;
    removeItem: (k: string) => void;
  };
} {
  const storageMap = new Map<string, string>();
  return {
    storageMap,
    storage: {
      getItem: (k: string) => storageMap.get(k) ?? null,
      setItem: (k: string, v: string) => {
        storageMap.set(k, v);
      },
      removeItem: (k: string) => {
        storageMap.delete(k);
      },
    },
  };
}

class StubWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readyState = StubWebSocket.CONNECTING;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((ev: { data: string }) => void) | null = null;
  close(): void {
    this.readyState = StubWebSocket.CLOSED;
  }
  send(): void {}
}

Deno.test('boot() stale /api/state busy_send_mode does not revert LWW-synced fleet pref or local toggle', async () => {
  resetAllClientState();
  const { storageMap, storage } = makeMemoryStorage();

  await withBrowserEnv({
    document: makeMockDocument(),
    localStorage: storage,
    WebSocket: StubWebSocket,
  }, async () => {
    await withAppHooks({
      applyBusySendModeFromServer,
      refreshInspector: () => {},
      updateTopbarCwd: () => {},
    }, async () => {
      await withApiClient({
        get: <T>(path: string) => {
          if (path === '/api/fleet/prefs') {
            return Promise.resolve({ prefs: { busy_send_mode: 'interrupt' } } as T);
          }
          if (path === '/api/state') {
            return Promise.resolve({ busy_send_mode: 'queue' } as T);
          }
          return Promise.resolve({ agents: [], default_agent: 'agy' } as T);
        },
        post: <T>() => Promise.resolve({} as T),
      }, async () => {
        // Fleet prefs resolve before boot() finishes /api/state.
        await syncFleetPrefsFromHost();
        assertStrictEqual(prefs.busySendMode, 'interrupt');
        assertStrictEqual(storageMap.get('rs_pref_busy_send_mode'), 'interrupt');

        await boot();
        assertStrictEqual(prefs.busySendMode, 'interrupt');
        assertStrictEqual(storageMap.get('rs_pref_busy_send_mode'), 'interrupt');

        // Live refresh_state broadcasts (not fromBoot) still apply updates from other devices.
        applyBusySendModeFromServer('queue');
        assertStrictEqual(prefs.busySendMode, 'queue');
        assertStrictEqual(storageMap.get('rs_pref_busy_send_mode'), 'queue');

        // User local toggle before a slow boot() response also wins over stale boot /api/state.
        resetAllClientState();
        setBusySendMode('interrupt');
        await boot();
        assertStrictEqual(prefs.busySendMode, 'interrupt');
      });
    });
  });
  resetAllClientState();
});

Deno.test('Hosts dialog Sync button pulls and applies synced prefs and nudges on successful htmx:afterRequest', async () => {
  resetAllClientState();
  const { storage } = makeMemoryStorage();
  const dlg = makeMockEl('dialog', 'rs-hosts-dialog');
  const syncBtn = makeMockEl('button', 'rs-hosts-sync-btn');
  dlg.append(syncBtn);
  const doc = makeMockDocument({
    'rs-hosts-dialog': dlg,
    'rs-hosts-sync-btn': syncBtn,
  });

  let prefsFetches = 0;
  let appliedTheme = '';
  let applyPrefsUiCalls = 0;

  await withBrowserEnv({ document: doc, localStorage: storage }, async () => {
    await withAppHooks({
      applyPrefsUI: () => {
        applyPrefsUiCalls += 1;
      },
    }, async () => {
      await withApiClient({
        get: <T>(path: string) => {
          if (path === '/api/fleet/prefs') {
            prefsFetches += 1;
            return Promise.resolve({
              prefs: {
                theme: 'light',
                busy_send_mode: 'interrupt',
                voice_replies: 'true',
                tips_enabled: 'false',
                tip_diagram_export: 'dismissed',
              },
            } as T);
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        initFleetCommandCenter((theme) => {
          appliedTheme = theme;
        });

        // Failed sync request must not pull prefs.
        syncBtn.dispatchEvent({ type: 'htmx:afterRequest', detail: { successful: false } });
        await flushAsync();
        assertStrictEqual(prefsFetches, 0);

        // Successful sync request pulls and applies synced prefs, theme, and nudge states.
        syncBtn.dispatchEvent({ type: 'htmx:afterRequest', detail: { successful: true } });
        await flushAsync();
        assertStrictEqual(prefsFetches, 1);
        assertStrictEqual(appliedTheme, 'light');
        assertStrictEqual(prefs.busySendMode, 'interrupt');
        assertStrictEqual(prefs.voiceReplies, true);
        assertStrictEqual(applyPrefsUiCalls, 1);
        assertStrictEqual(areFeatureTipsEnabled(), false);
        assertStrictEqual(getNudgeState('diagram_export'), 'dismissed');
      });
    });
  });
});
