import { assert } from './assert.ts';
import {
  filterUnifiedSessions,
  matchesAgentFilter,
  parseFleetSessionsPayload,
  type UnifiedMenuFilters,
} from '@rs/unified_menu_logic';
import { renderLocalMcpCard } from '@rs/mcp_hub_render';
import { buildUsageSessionBodyHtml } from '@rs/usage_parse';

Deno.test('parseFleetSessionsPayload deduplicates agents and filters remote tunnel proxies', () => {
  const payload = parseFleetSessionsPayload({
    self_host_id: 'h-self',
    self_host_name: 'bazzite',
    hosts: [{ host_id: 'h-self', host_name: 'bazzite', is_self: true, reachable: true }],
    agents: [
      { id: 'agy', label: 'Antigravity' },
      { id: 'remote_peer1_agy_98ce2596', label: 'Antigravity' },
      { id: 'agy-dup', label: 'antigravity' },
      { id: 'qwen', label: 'Qwen Code' },
      { id: 'remote_peer1_qwen_05712168', label: 'Qwen Code' },
    ],
    sessions: [
      {
        host_id: 'h-self',
        host_name: 'bazzite',
        is_self: true,
        agent_id: 'agy',
        agent_label: 'Antigravity',
        session_id: 's1',
        updated_at: 200,
      },
      {
        host_id: 'h-self',
        host_name: 'bazzite',
        is_self: true,
        agent_id: 'remote_peer1_agy_98ce2596',
        agent_label: 'Antigravity',
        session_id: 's2',
        updated_at: 190,
      },
      {
        host_id: 'h-self',
        host_name: 'bazzite',
        is_self: true,
        agent_id: 'qwen',
        agent_label: 'Qwen Code',
        session_id: 's3',
        updated_at: 180,
      },
    ],
  });
  assert(payload !== null);
  assert(JSON.stringify(payload.agents.map((a) => a.id)) === JSON.stringify(['agy', 'qwen']));
  assert(matchesAgentFilter('remote_peer1_agy_98ce2596', 'agy') === true);
  assert(matchesAgentFilter('remote_peer1_qwen_05712168', 'agy') === false);
  // Host slug named "claude" must not falsely match agent filter "claude" on a remote qwen session.
  assert(matchesAgentFilter('remote_claude_qwen_1234abcd', 'claude') === false);
  assert(matchesAgentFilter('remote_claude_qwen_1234abcd', 'qwen') === true);
  // Local agent IDs with underscores slugify to dashes in remote tunnel IDs.
  assert(matchesAgentFilter('remote_mac_claude-code_deadbeef', 'claude_code') === true);

  const filters: UnifiedMenuFilters = {
    tab: 'all',
    hostId: null,
    agentId: 'agy',
    includeArchived: false,
  };
  const matched = filterUnifiedSessions(payload.sessions, filters, '');
  assert(JSON.stringify(matched.map((s) => s.session_id)) === JSON.stringify(['s1', 's2']));
});

Deno.test('usage popover and MCP cards use semantic theme contrast tokens', () => {
  const usageHtml = buildUsageSessionBodyHtml(
    {
      used: 1000,
      hasUsed: true,
      max: 10000,
      inputTokens: 700,
      outputTokens: 300,
      cachedReadTokens: 200,
      cachedWriteTokens: null,
      thoughtTokens: 50,
      costAmount: null,
      costCurrency: null,
      rateLimit: null,
    },
    'Pro',
  );
  assert(usageHtml.includes('var(--rs-ok-text)'));
  assert(usageHtml.includes('var(--rs-info-text)'));
  assert(!usageHtml.includes('#4ade80'));

  const mcpHtml = renderLocalMcpCard({
    id: 'folio',
    name: 'Folio',
    transport: 'http',
    auth_mode: 'none',
    status: 'ready',
    attach_default: true,
    share_with_fleet: true,
    needs_reconnect: false,
    require_approval: [],
    tool_allowlist: [],
    enabled: true,
    proxy_path: '/mcp/folio',
    overrides_remote_hosts: [],
  });
  assert(mcpHtml.includes('var(--rs-ok-text)'));
  assert(!mcpHtml.includes('#4ade80'));
});
