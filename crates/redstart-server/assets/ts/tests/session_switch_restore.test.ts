/// <reference lib="deno.ns" />
import { persistClientState, state } from '@rs/state';
import { boot, connectAgent } from '@rs/ws';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('persistClientState clears stale active_session_id when switching agents without session', () => {
  resetAllClientState();
  state.savedState = {
    active_agent_id: 'omp',
    active_session_id: 's-omp-1',
    active_cwd: '/repo',
    last_sessions_by_agent: { omp: 's-omp-1' },
  };
  withAppHooks({ apiPost: () => Promise.resolve({}) }, () => {
    persistClientState({ active_agent_id: 'claude' });
  });
  assert.strictEqual(state.savedState.active_agent_id, 'claude');
  assert.strictEqual(state.savedState.active_session_id, null);

  state.savedState.last_sessions_by_agent.codex = 's-codex-9';
  withAppHooks({ apiPost: () => Promise.resolve({}) }, () => {
    persistClientState({ active_agent_id: 'codex' });
  });
  assert.strictEqual(state.savedState.active_agent_id, 'codex');
  assert.strictEqual(state.savedState.active_session_id, 's-codex-9');
  resetAllClientState();
});

Deno.test('boot deep-link opens target session in parallel with refreshSessions and preserves params until ws.onopen', async () => {
  const timelineEl = makeMockEl('div', 'rs-timeline');
  const titleEl = makeMockEl('span', 'rs-session-title');
  const connEl = makeMockEl('span', 'rs-conn-status');
  const chipsEl = makeMockEl('div', 'rs-agent-chips');
  const doc = makeMockDocument({
    'rs-timeline': timelineEl,
    'rs-session-title': titleEl,
    'rs-conn-status': connEl,
    'rs-agent-chips': chipsEl,
  });

  class FakeWebSocket {
    static readonly OPEN = 1;
    static readonly CLOSED = 3;
    static last: FakeWebSocket | null = null;
    readyState = FakeWebSocket.OPEN;
    onopen: (() => void | Promise<void>) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;
    onclose: (() => void) | null = null;
    url: string;
    constructor(url: string) {
      this.url = url;
      FakeWebSocket.last = this;
    }
    send(_data: string): void {}
    close(): void {
      this.readyState = FakeWebSocket.CLOSED;
    }
  }

  const { promise: sessionsGate, resolve: resolveSessionsList } = Promise.withResolvers<unknown>();
  const openedSessions: string[] = [];
  const replacedUrls: string[] = [];

  await withBrowserEnv(
    {
      document: doc,
      WebSocket: FakeWebSocket,
      location: {
        protocol: 'https:',
        host: 'bazzite.ts.net',
        href: 'https://bazzite.ts.net/acp/ui?session=s-deep&agent=claude',
        search: '?session=s-deep&agent=claude',
      },
      history: {
        replaceState: (_d: unknown, _t: string, url?: string | URL | null) => {
          replacedUrls.push(String(url ?? ''));
        },
      },
    },
    async () => {
      resetAllClientState();
      await withApiClient(
        {
          rpcCall: <T>(method: string) => {
            if (method === 'initialize') {
              return Promise.resolve({ agentInfo: { name: 'Claude', version: '1.0' } } as T);
            }
            return Promise.resolve({} as T);
          },
          get: <T>(path: string) => {
            if (path === '/agents') {
              return Promise.resolve({
                default: 'omp',
                agents: [
                  { id: 'omp', label: 'omp', running: true },
                  { id: 'claude', label: 'Claude', running: true },
                ],
              } as T);
            }
            if (path === '/api/state') {
              return Promise.resolve({
                active_agent_id: 'omp',
                active_session_id: 's-old-omp',
                last_sessions_by_agent: { omp: 's-old-omp' },
              } as T);
            }
            if (path.startsWith('/api/sessions')) return sessionsGate as Promise<T>;
            if (path.startsWith('/api/active-turns')) return Promise.resolve({ turns: [] } as T);
            return Promise.resolve({} as T);
          },
          post: <T>(path: string) => {
            const m = /\/api\/sessions\/([^/]+)\/open/.exec(path);
            if (m?.[1]) openedSessions.push(decodeURIComponent(m[1]));
            return Promise.resolve({ items: [], loaded_from_agent: true } as T);
          },
        },
        async () => {
          await withAppHooks(
            {
              refreshAttentionInbox: () => {},
              renderSessions: () => {},
              renderTimeline: () => {},
              renderConfigOptions: () => {},
              renderUsagePill: () => {},
              syncTabStatus: () => {},
              updateAgentChipActivity: () => {},
              updateTopbarCwd: () => {},
              fetchSessionQueue: () => {},
              applyBusySendModeFromServer: () => {},
            },
            async () => {
              await boot();
              // Deep-link params must NOT be stripped before ws.onopen succeeds.
              assert.strictEqual(replacedUrls.length, 0);
              assert.strictEqual(state.activeAgentId, 'claude');

              const ws = FakeWebSocket.last;
              assert.ok(ws && ws.onopen);
              const onOpenPromise = Promise.resolve(ws.onopen!());
              await flushAsync();

              // s-deep must start opening BEFORE refreshSessions() resolves!
              assert.deepStrictEqual(openedSessions, ['s-deep']);
              assert.strictEqual(replacedUrls.length, 1);
              assert.strictEqual(replacedUrls[0], '/acp/ui');

              resolveSessionsList({ sessions: [{ session_id: 's-deep', title: 'Deep' }] });
              await onOpenPromise;
              await flushAsync();
              assert.strictEqual(state.sessionId, 's-deep');
              // Title must resolve to 'Deep' once refreshSessions completes, never stuck on 'Loading…'.
              assert.strictEqual(titleEl.textContent, 'Deep');

              // Switching to another agent while URL still holds ?session=s-deep&agent=claude must NOT
              // hijack omp's preview/target or render an empty welcome screen via renderTimeline.
              let emptyRenderCalls = 0;
              await withAppHooks({
                renderTimeline: () => {
                  emptyRenderCalls += 1;
                },
              }, async () => {
                await connectAgent('omp');
              });
              assert.strictEqual(emptyRenderCalls, 0);
              assert.strictEqual(titleEl.textContent, 'Loading…');
            },
          );
        },
      );
      resetAllClientState();
    },
  );
});
