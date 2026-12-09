import { assert, assertStrictEqual } from './assert.ts';
import {
  filterMcpCatalog,
  handleMcpHubPhoneAction,
  isCatalogEntryInstalled,
  type McpCatalogItem,
  parseMcpHubServers,
  parseMcpRemoteServers,
} from '@rs/mcp_hub';
import { renderCatalogMcpRow, renderLocalMcpCard, renderRemoteMcpCard } from '@rs/mcp_hub_render';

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

Deno.test('parseMcpRemoteServers & renderers support unified local + via-host cards and provider switcher', () => {
  const remote = parseMcpRemoteServers({
    remote_servers: [
      {
        id: 'linear',
        name: 'Linear',
        active_host_id: 'host-ws',
        active_host_name: 'workstation',
        providers: [
          {
            host_id: 'host-ws',
            host_name: 'workstation',
            status: 'connected',
            needs_reconnect: false,
            attach_default: true,
            require_approval_count: 1,
          },
          {
            host_id: 'host-lab',
            host_name: 'homelab',
            status: 'auth_expired',
            needs_reconnect: true,
            attach_default: true,
            require_approval_count: 0,
          },
        ],
        enabled: true,
        status: 'connected',
        needs_reconnect: false,
        attach_default: true,
        require_approval_count: 1,
        proxy_path: '/mcp-proxy/linear',
      },
      { id: 'broken', active_host_id: '' },
    ],
  });
  assertStrictEqual(remote.length, 1);
  assertStrictEqual(remote[0]?.providers.length, 2);
  const remoteHtml = renderRemoteMcpCard(remote[0]!);
  assert(remoteHtml.includes('data-mcp-remote-provider="linear"'));
  assert(remoteHtml.includes('via workstation'));
  assert(remoteHtml.includes('via homelab'));
  assert(remoteHtml.includes('Use here'));
  assert(remoteHtml.includes('Approval (1)'));

  const local = parseMcpHubServers({
    servers: [{
      id: 'github',
      name: 'GitHub',
      transport: 'http',
      auth_mode: 'oauth2',
      status: 'connected',
      share_with_fleet: false,
      attach_default: true,
      overrides_remote_hosts: ['workstation'],
    }],
  });
  const localHtml = renderLocalMcpCard(local[0]!);
  assert(localHtml.includes('data-mcp-toggle-share="github"'));
  assert(localHtml.includes('This host only'));
  assert(localHtml.includes('Overrides workstation'));

  const catalogHtml = renderCatalogMcpRow(
    {
      id: 'linear',
      name: 'Linear',
      category: 'Issues',
      description: 'Tracks',
      transport: 'http',
      auth_mode: 'oauth2',
    },
    false,
    remote[0],
  );
  assert(catalogHtml.includes('Shared via workstation'));
  assert(catalogHtml.includes('Add local'));
});
