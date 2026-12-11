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
import { applyBusySendModeFromServer, setAutoArchiveDays, setBusySendMode } from '@rs/prefs';
import { refreshSessions, renderSessions } from '@rs/sessions';
import { state } from '@rs/state';
import { prefs } from '@rs/tts';
import { resetUnifiedMenuForTest, setUnifiedFilterTab } from '@rs/unified_menu';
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

Deno.test('setAutoArchiveDays refreshes local catalog + unified menu without resurrecting or hiding sessions', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  setUnifiedFilterTab('recent');
  const { storage } = makeMemoryStorage();
  const listEl = makeMockEl('div', 'rs-session-list');
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  let serverAutoArchiveDays = '0';

  await withBrowserEnv({ document: doc, localStorage: storage }, async () => {
    state.activeAgentId = 'omp';
    state.agents = [{ id: 'omp', label: 'omp' }];
    state.sessions = [{ sessionId: 's-old-cli', title: 'Old CLI', updated_at: 1_700_000_000 }];
    state.meta = {
      's-old-cli': {
        session_id: 's-old-cli',
        pinned: false,
        archived: false,
        title: 'Old CLI',
        updated_at: 1_700_000_000,
      },
    };

    await withAppHooks({
      refreshSessions,
      renderSessions,
    }, async () => {
      await withApiClient({
        post: <T>(path: string, body: unknown) => {
          if (path === '/api/fleet/prefs') {
            const p = (body as { prefs?: Record<string, string> })?.prefs;
            if (p?.auto_archive_days !== undefined) serverAutoArchiveDays = p.auto_archive_days;
          }
          return Promise.resolve({ ok: true } as T);
        },
        get: <T>(path: string) => {
          const archived = serverAutoArchiveDays !== '0';
          if (path.startsWith('/api/sessions')) {
            return Promise.resolve({
              agent_id: 'omp',
              sessions: [
                {
                  session_id: 's-old-cli',
                  title: 'Old CLI',
                  cwd: '/repo',
                  updated_at: 1_700_000_000,
                  pinned: false,
                  archived,
                },
              ],
              active_turns: [],
            } as T);
          }
          if (path.startsWith('/api/fleet/sessions')) {
            return Promise.resolve({
              self_host_id: 'h-self',
              self_host_name: 'mac',
              host_count: 1,
              reachable_hosts: 1,
              has_multiple_hosts: false,
              hosts: [{ host_id: 'h-self', host_name: 'mac', is_self: true, reachable: true }],
              agents: [{ id: 'omp', label: 'omp' }],
              sessions: archived ? [] : [
                {
                  host_id: 'h-self',
                  host_name: 'mac',
                  host_web_url: '',
                  host_ws_url: '',
                  is_self: true,
                  agent_id: 'omp',
                  agent_label: 'omp',
                  session_id: 's-old-cli',
                  title: 'Old CLI',
                  cwd: '/repo',
                  updated_at: 1_700_000_000,
                  pinned: false,
                  archived: false,
                },
              ],
              errors: [],
            } as T);
          }
          return Promise.resolve({} as T);
        },
      }, async () => {
        // 1) Enabling auto-archive (0 -> 7) must refresh state.meta and hide the old CLI session
        //    instead of resurrecting it from stale state.sessions.
        setAutoArchiveDays('7');
        await flushAsync();
        await flushAsync();
        assertStrictEqual(state.meta['s-old-cli']?.archived, true);
        assertStrictEqual(listEl.innerHTML.includes('No sessions yet.'), true);
        assertStrictEqual(listEl.innerHTML.includes('s-old-cli'), false);

        // 2) Disabling auto-archive (7 -> 0) must refresh state.meta and restore the session
        //    instead of keeping it hidden under stale meta.archived === true.
        setAutoArchiveDays('0');
        await flushAsync();
        await flushAsync();
        assertStrictEqual(state.meta['s-old-cli']?.archived, false);
        assertStrictEqual(listEl.innerHTML.includes('s-old-cli'), true);
      });
    });
  });
  resetUnifiedMenuForTest();
  resetAllClientState();
});
