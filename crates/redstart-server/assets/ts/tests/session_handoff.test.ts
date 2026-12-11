import { assert, assertStrictEqual } from './assert.ts';
import {
  formatAgentChoiceLabel,
  initSessionHandoffUi,
  openHandoffDialog,
  parseSessionHandoffResult,
  resetSessionHandoffForTest,
} from '@rs/session_handoff';
import { parseLaunchTargetsPayload } from '@rs/smart_launch';
import { state } from '@rs/state';
import { syncTopbarHostAgent } from '@rs/unified_menu';
import { makeMockDocument, makeMockEl } from './mock_dom.ts';
import { resetAllClientState, withApiClient, withAppHooks, withBrowserEnv } from './test_env.ts';

Deno.test('session_handoff formats remote agent choices and parses handoff results', () => {
  assertStrictEqual(
    formatAgentChoiceLabel({ id: 'qwen', label: 'Qwen Local' }),
    'Qwen Local',
  );
  assertStrictEqual(
    formatAgentChoiceLabel({
      id: 'remote_mac_claude_1234',
      label: 'Claude Code',
      remote_host_id: 'mac-1',
      remote_host_name: 'MacBook Pro',
      remote_agent_id: 'claude',
    }),
    'Claude Code · via MacBook Pro',
  );

  const parsed = parseSessionHandoffResult({
    session_id: 's-new-1',
    agent_id: 'remote_mac_claude_1234',
    agent_label: 'Claude Code',
    cwd: '/repos/redstart',
    title: 'Fix bug -> Claude Code',
    handoff_parent_id: 's-old-1',
    remote_host_id: 'mac-1',
    remote_host_name: 'MacBook Pro',
    seeded: true,
  });
  assert(parsed !== null);
  assertStrictEqual(parsed.session_id, 's-new-1');
  assertStrictEqual(parsed.remote_host_name, 'MacBook Pro');
  assertStrictEqual(parsed.seeded, true);
  assertStrictEqual(parseSessionHandoffResult({ session_id: '' }), null);
});

Deno.test('smart_launch parses remote peer agent metadata and topbar shows via host', () => {
  resetAllClientState();
  const payload = parseLaunchTargetsPayload({
    self_host_id: 'linux-1',
    self_host_name: 'Linux Box',
    has_multiple_hosts: true,
    hosts: [{
      host_id: 'linux-1',
      host_name: 'Linux Box',
      is_self: true,
      role: 'host',
      os: 'linux',
      arch: 'x86_64',
      online: true,
      can_wake: false,
      web_url: 'https://linux.ts.net',
      ws_url: 'wss://linux.ts.net/acp',
      agents: [
        { id: 'qwen', name: 'Qwen', running: true, is_default: true },
        {
          id: 'remote_mac_claude_abcd1234',
          name: 'Claude Code',
          running: false,
          is_default: false,
          remote_host_id: 'mac-1',
          remote_host_name: 'MacBook',
          remote_agent_id: 'claude',
        },
      ],
    }],
    repos: [],
  });
  assert(payload !== null);
  const selfHost = payload.hosts[0];
  assert(selfHost !== undefined);
  assertStrictEqual(selfHost.agents.length, 2);
  assertStrictEqual(selfHost.agents[1]?.remote_host_name, 'MacBook');

  const topbar = makeMockEl('span', 'rs-topbar-host-agent');
  topbar.dataset.hostName = 'Linux Box';
  const doc = makeMockDocument({ 'rs-topbar-host-agent': topbar });
  withBrowserEnv({ document: doc }, () => {
    state.activeAgentId = 'remote_mac_claude_abcd1234';
    state.agents = [{
      id: 'remote_mac_claude_abcd1234',
      label: 'Claude Code',
      remote_host_id: 'mac-1',
      remote_host_name: 'MacBook',
      remote_agent_id: 'claude',
    }];
    syncTopbarHostAgent();
  });
  assertStrictEqual(topbar.textContent, 'Linux Box · Claude Code (via MacBook)');
});

Deno.test('openHandoffDialog submits POST /api/sessions/{id}/handoff and jumps to target agent', async () => {
  resetAllClientState();
  resetSessionHandoffForTest();

  const dlg = makeMockEl('dialog', 'rs-handoff-dialog');
  const form = makeMockEl('form', 'rs-handoff-form');
  const meta = makeMockEl('div', 'rs-handoff-source-meta');
  const agentsEl = makeMockEl('div', 'rs-handoff-agents');
  const noteInput = makeMockEl('textarea', 'rs-handoff-note-input');
  const statusEl = makeMockEl('div', 'rs-handoff-status');
  const submitBtn = makeMockEl('button', 'rs-handoff-submit');
  const doc = makeMockDocument({
    'rs-handoff-dialog': dlg,
    'rs-handoff-form': form,
    'rs-handoff-source-meta': meta,
    'rs-handoff-agents': agentsEl,
    'rs-handoff-note-input': noteInput,
    'rs-handoff-status': statusEl,
    'rs-handoff-submit': submitBtn,
  });

  const jumps: Array<{ agentId: string; sid: string }> = [];
  let postedPath = '';
  let postedBody: Record<string, unknown> = {};

  await withBrowserEnv({ document: doc }, async () => {
    await withAppHooks(
      {
        jumpToAgentSession: (agentId, target) => {
          jumps.push({ agentId: agentId ?? '', sid: target?.sessionId ?? '' });
          return Promise.resolve();
        },
      },
      async () => {
        await withApiClient(
          {
            get: <T>(path: string): Promise<T> => {
              if (path === '/agents') {
                return Promise.resolve({
                  default: 'qwen',
                  agents: [
                    { id: 'qwen', label: 'Qwen' },
                    {
                      id: 'remote_mac_claude_1234',
                      label: 'Claude Code',
                      remote_host_id: 'mac-1',
                      remote_host_name: 'MacBook',
                      remote_agent_id: 'claude',
                    },
                  ],
                } as T);
              }
              return Promise.resolve({} as T);
            },
            post: <T>(path: string, body?: unknown): Promise<T> => {
              postedPath = path;
              postedBody = (body ?? {}) as Record<string, unknown>;
              return Promise.resolve({
                session_id: 'sess-remote-99',
                agent_id: 'remote_mac_claude_1234',
                agent_label: 'Claude Code',
                cwd: '/repos/app',
                title: 'Bug -> Claude Code',
                handoff_parent_id: 'sess-qwen-1',
                remote_host_id: 'mac-1',
                remote_host_name: 'MacBook',
                seeded: true,
              } as T);
            },
          },
          async () => {
            initSessionHandoffUi();
            await openHandoffDialog({
              sessionId: 'sess-qwen-1',
              sourceAgentId: 'qwen',
              cwd: '/repos/app',
            });
            noteInput.value = 'Finish the tricky refactor';
            form.dispatchEvent({ type: 'submit', preventDefault() {} });
            await Promise.resolve();
            await Promise.resolve();
            await Promise.resolve();
          },
        );
      },
    );
  });

  assertStrictEqual(postedPath, '/api/sessions/sess-qwen-1/handoff');
  assertStrictEqual(postedBody.target_agent_id, 'remote_mac_claude_1234');
  assertStrictEqual(postedBody.note, 'Finish the tricky refactor');
  assertStrictEqual(jumps.length, 1);
  assertStrictEqual(jumps[0]?.agentId, 'remote_mac_claude_1234');
  assertStrictEqual(jumps[0]?.sid, 'sess-remote-99');
});
