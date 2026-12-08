/** Web UI controller for the MCP OAuth 2.1 Hub, Well-Known Catalog, and one-tap reconnect. */
import * as api from '@rs/api';
import { $, escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { showTransientNotice } from '@rs/state';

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

let hubInitialized = false;
let cachedCatalog: McpCatalogItem[] = [];
let cachedServers: McpHubServerItem[] = [];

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
  })).filter((s) => s.id.length > 0);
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

function setHubFeedback(msg: string, isError = false): void {
  const el = $('rs-mcp-hub-feedback');
  if (!el) return;
  el.textContent = msg;
  el.style.color = isError ? '#f87171' : 'var(--rs-muted)';
  el.hidden = !msg;
}

function selectHubTab(tab: 'servers' | 'catalog' | 'custom'): void {
  $('rs-mcp-hub-tabs')?.querySelectorAll<HTMLElement>('[data-mcp-tab]').forEach((btn) => {
    btn.classList.toggle('active', btn.dataset.mcpTab === tab);
  });
  for (const name of ['servers', 'catalog', 'custom'] as const) {
    const panel = $(`rs-mcp-hub-panel-${name}`);
    if (panel) panel.hidden = name !== tab;
  }
}

export async function startMcpOAuth(serverId: string, serverName?: string): Promise<void> {
  setHubFeedback(`Starting OAuth 2.1 discovery for ${serverName || serverId}…`);
  try {
    const cbBase = globalThis.location?.origin
      ? `${globalThis.location.origin}${getBasePrefix()}`
      : undefined;
    const res = await api.apiPost<unknown>(
      `/api/mcp-hub/servers/${encodeURIComponent(serverId)}/oauth/start`,
      { callback_base_url: cbBase },
    );
    const url = isRecord(res) && typeof res.authorize_url === 'string' ? res.authorize_url : '';
    if (!url || !/^https?:\/\//i.test(url)) {
      throw new Error('Server did not return a valid authorization URL');
    }
    globalThis.open(url, '_blank', 'noopener,noreferrer');
    setHubFeedback(
      `Opened ${serverName || serverId} sign-in tab. Complete authorization there to connect.`,
    );
  } catch (err) {
    const msg = getErrorMessage(err, 'OAuth start failed');
    setHubFeedback(msg, true);
    showTransientNotice(`MCP OAuth failed: ${msg}`);
  }
}

export async function refreshMcpHub(): Promise<void> {
  try {
    const [srvResp, catResp] = await Promise.all([
      api.apiGet<unknown>('/api/mcp-hub/servers'),
      api.apiGet<unknown>('/api/mcp-hub/catalog'),
    ]);
    cachedServers = parseMcpHubServers(srvResp);
    const overlaps: McpOverlapItem[] = isRecord(srvResp) && Array.isArray(srvResp.overlaps)
      ? srvResp.overlaps.filter(isRecord).map((o) => ({
        server_id: String(o.server_id ?? ''),
        server_name: String(o.server_name ?? ''),
        source_agent: String(o.source_agent ?? ''),
        config_path: String(o.config_path ?? ''),
        local_entry_name: String(o.local_entry_name ?? ''),
        hint: String(o.hint ?? ''),
      }))
      : [];
    cachedCatalog = isRecord(catResp) && Array.isArray(catResp.catalog)
      ? catResp.catalog.filter(isRecord).map((c) => ({
        id: String(c.id ?? ''),
        name: String(c.name ?? ''),
        category: String(c.category ?? ''),
        description: String(c.description ?? ''),
        transport: String(c.transport ?? 'http'),
        endpoint_url: typeof c.endpoint_url === 'string' ? c.endpoint_url : undefined,
        stdio_command: typeof c.stdio_command === 'string' ? c.stdio_command : undefined,
        auth_mode: String(c.auth_mode ?? 'oauth2'),
        default_scopes: typeof c.default_scopes === 'string' ? c.default_scopes : undefined,
      }))
      : [];
    renderOverlaps(overlaps);
    renderServerList(cachedServers);
    const q = $<HTMLInputElement>('rs-mcp-hub-catalog-search')?.value ?? '';
    renderCatalogList(filterMcpCatalog(cachedCatalog, q));
  } catch (err) {
    setHubFeedback(getErrorMessage(err, 'Failed loading MCP Hub'), true);
  }
}

function renderOverlaps(overlaps: readonly McpOverlapItem[]): void {
  const el = $('rs-mcp-hub-overlaps');
  if (!el) return;
  if (!overlaps.length) {
    el.hidden = true;
    el.innerHTML = '';
    return;
  }
  el.hidden = false;
  el.innerHTML = overlaps.map((o) =>
    `<div style="padding:0.45rem 0.65rem;border-radius:0.45rem;border:1px solid rgba(251,191,36,0.4);background:rgba(251,191,36,0.08);font-size:0.76rem;margin-bottom:0.35rem;">` +
    `${lucideSvg('alertTriangle', 13)} <strong>${escapeHtml(o.server_name)}</strong>: ${
      escapeHtml(o.hint)
    }</div>`
  ).join('');
}

function renderServerList(servers: readonly McpHubServerItem[]): void {
  const el = $('rs-mcp-hub-list');
  if (!el) return;
  if (!servers.length) {
    el.innerHTML =
      '<div class="rs-muted" style="font-size:0.82rem;">No external MCP servers connected yet. Pick a preset from <strong>Well-Known Catalog</strong> or add a custom server.</div>';
    return;
  }
  el.innerHTML = servers.map((s) => {
    const statusLabel = s.status === 'connected'
      ? 'Connected'
      : s.status === 'auth_expired'
      ? 'Reconnect required'
      : s.status === 'ready'
      ? 'Ready'
      : 'Needs auth';
    const badgeColor = s.status === 'connected' || s.status === 'ready'
      ? '#4ade80'
      : s.status === 'auth_expired'
      ? '#f87171'
      : '#fbbf24';
    const connectBtn = s.auth_mode === 'oauth2'
      ? `<button type="button" class="rs-sm-btn" data-mcp-oauth="${
        escapeHtml(s.id)
      }" data-mcp-label="${
        escapeHtml(s.name)
      }" style="margin:0;padding:0.2rem 0.55rem;font-size:0.74rem;">${
        s.needs_reconnect ? `Reconnect ${escapeHtml(s.name)}` : 'Re-auth'
      }</button>`
      : '';
    const detail = s.endpoint_url || s.stdio_command || '';
    const pills = [
      s.attach_default ? 'Default attach' : 'Scoped only',
      s.share_with_fleet ? 'Fleet shared' : 'Local host',
      s.require_approval.length ? `Approval (${s.require_approval.length})` : '',
    ].filter(Boolean).map((p) =>
      `<span class="rs-chip" style="font-size:0.68rem;padding:0.08rem 0.42rem;">${
        escapeHtml(p)
      }</span>`
    ).join('');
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
      `<div style="display:flex;flex-wrap:wrap;gap:0.3rem;">${pills}</div>` +
      (s.last_error
        ? `<div style="font-size:0.72rem;color:#f87171;">${escapeHtml(s.last_error)}</div>`
        : '') +
      `</div>`;
  }).join('');

  el.querySelectorAll<HTMLButtonElement>('[data-mcp-oauth]').forEach((btn) => {
    btn.onclick = () => void startMcpOAuth(btn.dataset.mcpOauth || '', btn.dataset.mcpLabel);
  });
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-del]').forEach((btn) => {
    btn.onclick = async () => {
      const id = btn.dataset.mcpDel || '';
      if (!id) return;
      try {
        const res = await fetch(
          `${getBasePrefix()}/api/mcp-hub/servers/${encodeURIComponent(id)}`,
          { method: 'DELETE', headers: api.authHeaders() },
        );
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        setHubFeedback(`Removed ${id}`);
        await refreshMcpHub();
      } catch (err) {
        setHubFeedback(getErrorMessage(err, 'Failed deleting server'), true);
      }
    };
  });
}

function renderCatalogList(items: readonly McpCatalogItem[]): void {
  const el = $('rs-mcp-hub-catalog-list');
  if (!el) return;
  if (!items.length) {
    el.innerHTML =
      '<div class="rs-muted" style="font-size:0.8rem;">No matching presets. Use the <strong>Add Custom</strong> tab for any MCP URL.</div>';
    return;
  }
  el.innerHTML = items.map((c) => {
    const installed = isCatalogEntryInstalled(cachedServers, c.id);
    const btn = installed
      ? `<button type="button" class="outline secondary rs-sm-btn" disabled style="margin:0;padding:0.25rem 0.6rem;font-size:0.74rem;flex-shrink:0;">Added</button>`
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
      `${btn}</div>`;
  }).join('');

  el.querySelectorAll<HTMLButtonElement>('[data-mcp-add]').forEach((btn) => {
    btn.onclick = async () => {
      const entry = cachedCatalog.find((c) => c.id === btn.dataset.mcpAdd);
      if (!entry || isCatalogEntryInstalled(cachedServers, entry.id)) return;
      try {
        await api.apiPost('/api/mcp-hub/servers', {
          id: entry.id,
          name: entry.name,
          catalog_id: entry.id,
          transport: entry.transport,
          endpoint_url: entry.endpoint_url,
          stdio_command: entry.stdio_command,
          auth_mode: entry.auth_mode,
          oauth_scopes: entry.default_scopes,
          attach_default: true,
        });
        await refreshMcpHub();
        selectHubTab('servers');
        if (entry.auth_mode === 'oauth2') {
          await startMcpOAuth(entry.id, entry.name);
        } else {
          setHubFeedback(`Added ${entry.name}`);
        }
      } catch (err) {
        setHubFeedback(getErrorMessage(err, 'Failed adding preset'), true);
      }
    };
  });
}

export function openMcpHubDialog(tab: 'servers' | 'catalog' | 'custom' = 'servers'): void {
  const dlg = $<HTMLDialogElement>('rs-mcp-hub-dialog');
  if (!dlg) return;
  selectHubTab(tab);
  setHubFeedback('');
  if (!dlg.open) dlg.showModal();
  void refreshMcpHub();
}

export function handleMcpHubPhoneAction(params: Record<string, unknown>): boolean {
  const action = typeof params.action === 'string' ? params.action : '';
  if (action === 'refresh_mcp_hub') {
    const dlg = $<HTMLDialogElement>('rs-mcp-hub-dialog');
    if (dlg?.open) void refreshMcpHub();
    return true;
  }
  if (action === 'mcp_reconnect_needed') {
    const id = typeof params.server_id === 'string' ? params.server_id : '';
    const name = typeof params.server_name === 'string' && params.server_name
      ? params.server_name
      : id;
    if (id) {
      showTransientNotice(`MCP auth expired for ${name} — open MCP Hub to reconnect.`, 6000);
      const dlg = $<HTMLDialogElement>('rs-mcp-hub-dialog');
      if (dlg?.open) void refreshMcpHub();
    }
    return true;
  }
  return false;
}

export function initMcpHub(): void {
  if (hubInitialized || typeof document === 'undefined') return;
  hubInitialized = true;
  $('rs-mcp-hub-btn')?.addEventListener('click', () => openMcpHubDialog('servers'));
  $('rs-mcp-hub-refresh')?.addEventListener('click', () => void refreshMcpHub());
  $('rs-mcp-hub-close')?.addEventListener('click', () => {
    const dlg = $<HTMLDialogElement>('rs-mcp-hub-dialog');
    if (dlg?.open) dlg.close();
  });
  $('rs-mcp-hub-tabs')?.querySelectorAll<HTMLElement>('[data-mcp-tab]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const t = btn.dataset.mcpTab;
      if (t === 'servers' || t === 'catalog' || t === 'custom') selectHubTab(t);
    });
  });
  $('rs-mcp-hub-catalog-search')?.addEventListener('input', (ev) => {
    const q = (ev.target as HTMLInputElement).value;
    renderCatalogList(filterMcpCatalog(cachedCatalog, q));
  });
  $('rs-mcp-hub-custom-form')?.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const name = $<HTMLInputElement>('rs-mcp-name')?.value.trim() ?? '';
    const modeRaw = $<HTMLSelectElement>('rs-mcp-auth-mode')?.value ?? 'http:oauth2';
    const [transport, authMode] = modeRaw.split(':');
    const endpoint = $<HTMLInputElement>('rs-mcp-endpoint')?.value.trim() ?? '';
    const secret = $<HTMLInputElement>('rs-mcp-secret')?.value.trim() ?? '';
    const approvalRaw = $<HTMLInputElement>('rs-mcp-approval')?.value ?? '';
    const attachDefault = $<HTMLInputElement>('rs-mcp-attach-default')?.checked ?? true;
    const shareFleet = $<HTMLInputElement>('rs-mcp-share-fleet')?.checked ?? false;
    const requireApproval = approvalRaw.split(',').map((s) => s.trim()).filter(Boolean);
    try {
      const saved = await api.apiPost<unknown>('/api/mcp-hub/servers', {
        name,
        transport,
        endpoint_url: transport === 'http' ? endpoint : undefined,
        stdio_command: transport === 'stdio' ? endpoint : undefined,
        auth_mode: authMode,
        oauth_client_id: authMode === 'oauth2' && secret ? secret : undefined,
        bearer_token: authMode === 'bearer' && secret ? secret : undefined,
        attach_default: attachDefault,
        share_with_fleet: shareFleet,
        require_approval: requireApproval,
      });
      await refreshMcpHub();
      selectHubTab('servers');
      if (authMode === 'oauth2' && isRecord(saved) && typeof saved.id === 'string') {
        await startMcpOAuth(saved.id, name);
      } else {
        setHubFeedback(`Saved ${name}`);
      }
    } catch (err) {
      setHubFeedback(getErrorMessage(err, 'Failed saving MCP server'), true);
    }
  });
}
