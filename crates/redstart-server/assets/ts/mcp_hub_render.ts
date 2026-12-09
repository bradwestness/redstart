/** Pure HTML card & catalog renderers for the MCP Hub modal (local + tailnet-shared). */
import { escapeHtml, isRecord } from '@rs/dom';
export interface McpHubServerItem {
  id: string;
  name: string;
  transport: string;
  endpoint_url?: string;
  stdio_command?: string;
  auth_mode: string;
  status: string;
  needs_reconnect: boolean;
  last_error?: string;
  attach_default: boolean;
  share_with_fleet: boolean;
  tool_allowlist: string[];
  require_approval: string[];
  enabled: boolean;
  proxy_path: string;
  overrides_remote_hosts: string[];
}

export interface McpRemoteProviderItem {
  host_id: string;
  host_name: string;
  status: string;
  needs_reconnect: boolean;
  attach_default: boolean;
  require_approval_count: number;
}

export interface McpRemoteServerItem {
  id: string;
  name: string;
  active_host_id: string;
  active_host_name: string;
  providers: McpRemoteProviderItem[];
  enabled: boolean;
  preferred_host_id?: string;
  status: string;
  needs_reconnect: boolean;
  attach_default: boolean;
  require_approval_count: number;
  proxy_path: string;
}

export interface McpCatalogItem {
  id: string;
  name: string;
  category: string;
  description: string;
  transport: string;
  endpoint_url?: string;
  stdio_command?: string;
  auth_mode: string;
  default_scopes?: string;
}

export interface McpOverlapItem {
  server_id: string;
  server_name: string;
  source_agent: string;
  config_path: string;
  local_entry_name: string;
  hint: string;
}
export function parseMcpHubServers(raw: unknown): McpHubServerItem[] {
  if (!isRecord(raw) || !Array.isArray(raw.servers)) return [];
  return raw.servers.filter(isRecord).map((s) => ({
    id: String(s.id ?? ''),
    name: String(s.name ?? ''),
    transport: String(s.transport ?? 'http'),
    endpoint_url: typeof s.endpoint_url === 'string' ? s.endpoint_url : undefined,
    stdio_command: typeof s.stdio_command === 'string' ? s.stdio_command : undefined,
    auth_mode: String(s.auth_mode ?? 'oauth2'),
    status: String(s.status ?? 'needs_auth'),
    needs_reconnect: Boolean(s.needs_reconnect),
    last_error: typeof s.last_error === 'string' ? s.last_error : undefined,
    attach_default: Boolean(s.attach_default),
    share_with_fleet: Boolean(s.share_with_fleet),
    tool_allowlist: Array.isArray(s.tool_allowlist) ? s.tool_allowlist.map(String) : [],
    require_approval: Array.isArray(s.require_approval) ? s.require_approval.map(String) : [],
    enabled: s.enabled !== false,
    proxy_path: String(s.proxy_path ?? ''),
    overrides_remote_hosts: Array.isArray(s.overrides_remote_hosts)
      ? s.overrides_remote_hosts.map(String).filter(Boolean)
      : [],
  })).filter((s) => s.id.length > 0);
}

export function parseMcpRemoteServers(raw: unknown): McpRemoteServerItem[] {
  if (!isRecord(raw) || !Array.isArray(raw.remote_servers)) return [];
  return raw.remote_servers.filter(isRecord).map((r) => ({
    id: String(r.id ?? ''),
    name: String(r.name ?? ''),
    active_host_id: String(r.active_host_id ?? ''),
    active_host_name: String(r.active_host_name ?? ''),
    providers: Array.isArray(r.providers)
      ? r.providers.filter(isRecord).map((p) => ({
        host_id: String(p.host_id ?? ''),
        host_name: String(p.host_name ?? ''),
        status: String(p.status ?? 'connected'),
        needs_reconnect: Boolean(p.needs_reconnect),
        attach_default: p.attach_default !== false,
        require_approval_count: Number(p.require_approval_count ?? 0) || 0,
      })).filter((p) => p.host_id.length > 0)
      : [],
    enabled: r.enabled !== false,
    preferred_host_id: typeof r.preferred_host_id === 'string' && r.preferred_host_id
      ? r.preferred_host_id
      : undefined,
    status: String(r.status ?? 'connected'),
    needs_reconnect: Boolean(r.needs_reconnect),
    attach_default: r.attach_default !== false,
    require_approval_count: Number(r.require_approval_count ?? 0) || 0,
    proxy_path: String(r.proxy_path ?? ''),
  })).filter((r) => r.id.length > 0 && r.active_host_id.length > 0);
}

export function isCatalogEntryInstalled(
  servers: readonly McpHubServerItem[],
  catalogId: string,
): boolean {
  return servers.some((s) => s.id === catalogId);
}

export function filterMcpCatalog(
  items: readonly McpCatalogItem[],
  query: string,
): McpCatalogItem[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...items];
  return items.filter((item) =>
    item.id.toLowerCase().includes(q) ||
    item.name.toLowerCase().includes(q) ||
    item.category.toLowerCase().includes(q) ||
    item.description.toLowerCase().includes(q)
  );
}

function statusMeta(status: string): [string, string] {
  if (status === 'connected') return ['Connected', '#4ade80'];
  if (status === 'ready') return ['Ready', '#4ade80'];
  if (status === 'auth_expired') return ['Reconnect required', '#f87171'];
  return ['Needs auth', '#fbbf24'];
}

export function renderLocalMcpCard(s: McpHubServerItem): string {
  const [statusLabel, badgeColor] = statusMeta(s.status);
  const connectBtn = s.auth_mode === 'oauth2'
    ? `<button type="button" class="rs-sm-btn" data-mcp-oauth="${
      escapeHtml(s.id)
    }" data-mcp-label="${
      escapeHtml(s.name)
    }" style="margin:0;padding:0.2rem 0.55rem;font-size:0.74rem;">${
      s.needs_reconnect ? `Reconnect ${escapeHtml(s.name)}` : 'Re-auth'
    }</button>`
    : '';
  const shareChip = s.transport === 'http'
    ? `<button type="button" class="rs-chip${
      s.share_with_fleet ? ' active' : ''
    }" data-mcp-toggle-share="${escapeHtml(s.id)}" data-next="${
      s.share_with_fleet ? '0' : '1'
    }" style="font-size:0.68rem;padding:0.1rem 0.48rem;cursor:pointer;">${
      s.share_with_fleet ? 'Tailnet shared' : 'This host only'
    }</button>`
    : `<span class="rs-chip" style="font-size:0.68rem;padding:0.1rem 0.48rem;">Local stdio</span>`;
  const attachChip = `<button type="button" class="rs-chip${
    s.attach_default ? ' active' : ''
  }" data-mcp-toggle-attach="${escapeHtml(s.id)}" data-next="${
    s.attach_default ? '0' : '1'
  }" style="font-size:0.68rem;padding:0.1rem 0.48rem;cursor:pointer;">${
    s.attach_default ? 'Auto-attach' : 'Scoped only'
  }</button>`;
  const approvalChip = s.require_approval.length
    ? `<span class="rs-chip" style="font-size:0.68rem;padding:0.1rem 0.48rem;">Approval (${s.require_approval.length})</span>`
    : '';
  const overrideHint = s.overrides_remote_hosts.length
    ? `<span class="rs-muted" style="font-size:0.7rem;">Overrides ${
      escapeHtml(s.overrides_remote_hosts.join(', '))
    }</span>`
    : '';
  const detail = s.endpoint_url || s.stdio_command || '';
  return `<div style="padding:0.6rem 0.7rem;border:1px solid var(--rs-border);border-radius:0.55rem;margin-bottom:0.45rem;display:flex;flex-direction:column;gap:0.35rem;">` +
    `<div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;">` +
    `<div style="min-width:0;"><strong>${escapeHtml(s.name)}</strong> ` +
    `<span style="font-size:0.72rem;color:${badgeColor};font-weight:600;">· ${statusLabel}</span>` +
    `<div class="rs-muted rs-mono" style="font-size:0.72rem;overflow:hidden;text-overflow:ellipsis;">${
      escapeHtml(detail)
    }</div></div>` +
    `<div style="display:flex;align-items:center;gap:0.35rem;flex-shrink:0;">${connectBtn}` +
    `<button type="button" class="outline secondary rs-sm-btn" data-mcp-del="${
      escapeHtml(s.id)
    }" style="margin:0;padding:0.2rem 0.45rem;font-size:0.74rem;">Remove</button></div></div>` +
    `<div style="display:flex;flex-wrap:wrap;align-items:center;gap:0.3rem;">${shareChip}${attachChip}${approvalChip}${overrideHint}</div>` +
    (s.last_error
      ? `<div style="font-size:0.72rem;color:#f87171;">${escapeHtml(s.last_error)}</div>`
      : '') +
    `</div>`;
}

export function renderRemoteMcpCard(r: McpRemoteServerItem): string {
  const [statusLabel, badgeColor] = statusMeta(r.status);
  const providerControl = r.providers.length > 1
    ? `<select data-mcp-remote-provider="${escapeHtml(r.id)}" aria-label="Provider host for ${
      escapeHtml(r.name)
    }" style="margin:0;padding:0.08rem 0.4rem;font-size:0.7rem;height:auto;width:auto;">${
      r.providers.map((p) =>
        `<option value="${escapeHtml(p.host_id)}"${
          p.host_id === r.active_host_id ? ' selected' : ''
        }>via ${escapeHtml(p.host_name)}</option>`
      ).join('')
    }</select>`
    : `<span class="rs-chip" style="font-size:0.68rem;padding:0.08rem 0.45rem;">via ${
      escapeHtml(r.active_host_name)
    }</span>`;
  const useBtn = `<button type="button" class="rs-chip${
    r.enabled ? ' active' : ''
  }" data-mcp-remote-toggle="${escapeHtml(r.id)}" data-next="${
    r.enabled ? '0' : '1'
  }" style="font-size:0.72rem;padding:0.15rem 0.55rem;cursor:pointer;flex-shrink:0;">${
    r.enabled ? 'Use here' : 'Muted'
  }</button>`;
  const metaParts = [
    r.attach_default ? 'Auto-attached' : 'Scoped only',
    r.require_approval_count > 0 ? `Approval (${r.require_approval_count})` : '',
    r.needs_reconnect
      ? `Reconnect required on ${r.active_host_name}`
      : `Tokens stay on ${r.active_host_name}`,
  ].filter(Boolean).join(' · ');
  return `<div style="padding:0.6rem 0.7rem;border:1px solid var(--rs-border);border-radius:0.55rem;margin-bottom:0.45rem;display:flex;flex-direction:column;gap:0.35rem;${
    r.enabled ? '' : 'opacity:0.68;'
  }">` +
    `<div style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;">` +
    `<div style="min-width:0;display:flex;flex-wrap:wrap;align-items:center;gap:0.35rem;">` +
    `<strong>${escapeHtml(r.name)}</strong>${providerControl}` +
    `<span style="font-size:0.72rem;color:${badgeColor};font-weight:600;">· ${statusLabel}</span></div>` +
    `${useBtn}</div>` +
    `<div class="rs-muted" style="font-size:0.72rem;">${escapeHtml(metaParts)}</div></div>`;
}

export function renderCatalogMcpRow(
  c: McpCatalogItem,
  installed: boolean,
  remote: McpRemoteServerItem | undefined,
): string {
  const actionHtml = installed
    ? `<button type="button" class="outline secondary rs-sm-btn" disabled style="margin:0;padding:0.25rem 0.6rem;font-size:0.74rem;flex-shrink:0;">Added</button>`
    : remote
    ? `<div style="display:flex;align-items:center;gap:0.35rem;flex-shrink:0;"><span class="rs-chip" style="font-size:0.68rem;padding:0.1rem 0.45rem;">Shared via ${
      escapeHtml(remote.active_host_name)
    }</span><button type="button" class="outline secondary rs-sm-btn" data-mcp-add="${
      escapeHtml(c.id)
    }" style="margin:0;padding:0.2rem 0.5rem;font-size:0.72rem;">Add local</button></div>`
    : `<button type="button" class="rs-sm-btn" data-mcp-add="${
      escapeHtml(c.id)
    }" style="margin:0;padding:0.25rem 0.6rem;font-size:0.74rem;flex-shrink:0;">${
      c.auth_mode === 'oauth2' ? 'Add & Connect' : 'Add'
    }</button>`;
  return `<div style="padding:0.55rem 0.65rem;border:1px solid var(--rs-border);border-radius:0.5rem;margin-bottom:0.4rem;display:flex;align-items:center;justify-content:space-between;gap:0.6rem;">` +
    `<div style="min-width:0;"><strong>${escapeHtml(c.name)}</strong> ` +
    `<span class="rs-chip" style="font-size:0.66rem;padding:0.05rem 0.35rem;">${
      escapeHtml(c.category)
    }</span>` +
    `<div class="rs-muted" style="font-size:0.75rem;">${escapeHtml(c.description)}</div></div>` +
    `${actionHtml}</div>`;
}
