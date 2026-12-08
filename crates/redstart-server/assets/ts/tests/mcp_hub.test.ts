import { assert, assertStrictEqual } from './assert.ts';
import {
  filterMcpCatalog,
  handleMcpHubPhoneAction,
  isCatalogEntryInstalled,
  type McpCatalogItem,
  parseMcpHubServers,
} from '@rs/mcp_hub';

Deno.test('parseMcpHubServers decodes redacted server metadata safely', () => {
  const parsed = parseMcpHubServers({
    servers: [
      {
        id: 'linear',
        name: 'Linear',
        transport: 'http',
        endpoint_url: 'https://mcp.linear.app/mcp',
        auth_mode: 'oauth2',
        status: 'connected',
        needs_reconnect: false,
        attach_default: true,
        share_with_fleet: true,
        tool_allowlist: ['list_issues'],
        require_approval: ['delete_issue'],
        enabled: true,
        proxy_path: '/mcp-proxy/linear',
      },
      { id: '' },
    ],
  });
  assertStrictEqual(parsed.length, 1);
  assertStrictEqual(parsed[0]?.id, 'linear');
  assertStrictEqual(parsed[0]?.share_with_fleet, true);
  assertStrictEqual(parsed[0]?.require_approval[0], 'delete_issue');
});

Deno.test('filterMcpCatalog matches name, category, and description case-insensitively', () => {
  const items: McpCatalogItem[] = [
    {
      id: 'linear',
      name: 'Linear',
      category: 'Issues',
      description: 'Roadmaps and cycles',
      transport: 'http',
      auth_mode: 'oauth2',
    },
    {
      id: 'sentry',
      name: 'Sentry',
      category: 'Observability',
      description: 'Stack traces',
      transport: 'http',
      auth_mode: 'oauth2',
    },
  ];
  assertStrictEqual(filterMcpCatalog(items, '').length, 2);
  assertStrictEqual(filterMcpCatalog(items, 'OBSERVABILITY')[0]?.id, 'sentry');
  assertStrictEqual(filterMcpCatalog(items, 'cycles')[0]?.id, 'linear');
  assertStrictEqual(filterMcpCatalog(items, 'nonexistent').length, 0);
});

Deno.test('handleMcpHubPhoneAction handles refresh_mcp_hub and mcp_reconnect_needed', () => {
  assert(handleMcpHubPhoneAction({ action: 'refresh_mcp_hub' }));
  assert(
    handleMcpHubPhoneAction({
      action: 'mcp_reconnect_needed',
      server_id: 'linear',
      server_name: 'Linear',
    }),
  );
  assertStrictEqual(handleMcpHubPhoneAction({ action: 'other' }), false);
});

Deno.test('isCatalogEntryInstalled detects already-added servers to guard catalog re-upsert', () => {
  const servers = parseMcpHubServers({
    servers: [{
      id: 'linear',
      name: 'Linear',
      transport: 'http',
      auth_mode: 'oauth2',
      status: 'connected',
      share_with_fleet: true,
      tool_allowlist: ['list_issues'],
      require_approval: ['delete_issue'],
    }],
  });
  assertStrictEqual(isCatalogEntryInstalled(servers, 'linear'), true);
  assertStrictEqual(isCatalogEntryInstalled(servers, 'sentry'), false);
});
