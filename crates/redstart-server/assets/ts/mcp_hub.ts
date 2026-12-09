/** Web UI controller for the MCP OAuth 2.1 Hub, Well-Known Catalog, and one-tap reconnect. */
import * as api from '@rs/api';
import { $, escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { showTransientNotice } from '@rs/state';
import {
  filterMcpCatalog,
  isCatalogEntryInstalled,
  type McpCatalogItem,
  type McpHubServerItem,
  type McpOverlapItem,
  type McpRemoteServerItem,
  parseMcpHubServers,
  parseMcpRemoteServers,
  renderCatalogMcpRow,
  renderLocalMcpCard,
  renderRemoteMcpCard,
} from '@rs/mcp_hub_render';
export {
  filterMcpCatalog,
  isCatalogEntryInstalled,
  type McpCatalogItem,
  type McpHubServerItem,
  type McpOverlapItem,
  type McpRemoteProviderItem,
  type McpRemoteServerItem,
  parseMcpHubServers,
  parseMcpRemoteServers,
} from '@rs/mcp_hub_render';

let hubInitialized = false;
let cachedCatalog: McpCatalogItem[] = [];
let cachedServers: McpHubServerItem[] = [];
let cachedRemoteServers: McpRemoteServerItem[] = [];
let refreshSeq = 0;
let customFormBusy = false;
const inFlightCatalogIds = new Set<string>();
let cachedHostName = '';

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
  const seq = ++refreshSeq;
  try {
    const [srvResp, catResp] = await Promise.all([
      api.apiGet<unknown>('/api/mcp-hub/servers'),
      api.apiGet<unknown>('/api/mcp-hub/catalog'),
    ]);
    if (seq !== refreshSeq) return;
    cachedServers = parseMcpHubServers(srvResp);
    cachedRemoteServers = parseMcpRemoteServers(srvResp);
    cachedHostName = isRecord(srvResp) && typeof srvResp.host_name === 'string'
      ? srvResp.host_name
      : '';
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
    updateHubSubtitle();
    renderOverlaps(overlaps);
    renderServerList(cachedServers, cachedRemoteServers);
    const q = $<HTMLInputElement>('rs-mcp-hub-catalog-search')?.value ?? '';
    renderCatalogList(filterMcpCatalog(cachedCatalog, q));
  } catch (err) {
    if (seq === refreshSeq) {
      setHubFeedback(getErrorMessage(err, 'Failed loading MCP Hub'), true);
    }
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

function updateHubSubtitle(): void {
  const el = $('rs-mcp-hub-subtitle');
  if (!el) return;
  const total = cachedServers.filter((s) => s.enabled).length +
    cachedRemoteServers.filter((r) => r.enabled).length;
  const hostPart = cachedHostName ? ` on ${cachedHostName}` : '';
  el.textContent = total > 0
    ? `${total} active${hostPart} · OAuth 2.1 + tailnet shared proxies`
    : 'Central OAuth 2.1 proxy & tailnet shared MCP servers';
}

async function postHubMutation(
  control: HTMLButtonElement | HTMLSelectElement,
  path: string,
  body: unknown,
  okMsg?: string,
): Promise<void> {
  if (control.disabled) return;
  control.disabled = true;
  try {
    await api.apiPost(path, body);
    if (okMsg) setHubFeedback(okMsg);
    await refreshMcpHub();
  } catch (err) {
    setHubFeedback(getErrorMessage(err, 'MCP Hub update failed'), true);
  } finally {
    control.disabled = false;
  }
}

function renderServerList(
  servers: readonly McpHubServerItem[],
  remoteServers: readonly McpRemoteServerItem[],
): void {
  const el = $('rs-mcp-hub-list');
  if (!el) return;
  if (!servers.length && !remoteServers.length) {
    el.innerHTML =
      '<div class="rs-muted" style="font-size:0.82rem;">No external MCP servers connected yet. Pick a preset from <strong>Well-Known Catalog</strong> or add a custom server.</div>';
    return;
  }
  el.innerHTML = servers.map(renderLocalMcpCard).join('') +
    remoteServers.map(renderRemoteMcpCard).join('');
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-oauth]').forEach((btn) => {
    btn.onclick = () => void startMcpOAuth(btn.dataset.mcpOauth || '', btn.dataset.mcpLabel);
  });
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-toggle-share]').forEach((btn) => {
    btn.onclick = () => {
      const id = btn.dataset.mcpToggleShare || '';
      const next = btn.dataset.next === '1';
      if (id) {
        void postHubMutation(
          btn,
          `/api/mcp-hub/servers/${encodeURIComponent(id)}/flags`,
          { share_with_fleet: next },
          next ? `Shared ${id} with tailnet` : `Stopped sharing ${id}`,
        );
      }
    };
  });
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-toggle-attach]').forEach((btn) => {
    btn.onclick = () => {
      const id = btn.dataset.mcpToggleAttach || '';
      if (id) {
        void postHubMutation(btn, `/api/mcp-hub/servers/${encodeURIComponent(id)}/flags`, {
          attach_default: btn.dataset.next === '1',
        });
      }
    };
  });
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-remote-toggle]').forEach((btn) => {
    btn.onclick = () => {
      const id = btn.dataset.mcpRemoteToggle || '';
      const next = btn.dataset.next === '1';
      if (id) {
        void postHubMutation(
          btn,
          `/api/mcp-hub/remote/${encodeURIComponent(id)}`,
          { enabled: next },
          next ? `Enabled ${id} on this host` : `Muted ${id} on this host`,
        );
      }
    };
  });
  el.querySelectorAll<HTMLSelectElement>('[data-mcp-remote-provider]').forEach((sel) => {
    sel.onchange = () => {
      const id = sel.dataset.mcpRemoteProvider || '';
      if (id) {
        void postHubMutation(sel, `/api/mcp-hub/remote/${encodeURIComponent(id)}`, {
          preferred_host_id: sel.value,
        });
      }
    };
  });
  el.querySelectorAll<HTMLButtonElement>('[data-mcp-del]').forEach((btn) => {
    btn.onclick = async () => {
      const id = btn.dataset.mcpDel || '';
      if (!id || btn.disabled) return;
      btn.disabled = true;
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
      } finally {
        btn.disabled = false;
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
    const remote = cachedRemoteServers.find((r) => r.id === c.id);
    return renderCatalogMcpRow(c, installed, remote);
  }).join('');

  el.querySelectorAll<HTMLButtonElement>('[data-mcp-add]').forEach((btn) => {
    btn.onclick = async () => {
      const entry = cachedCatalog.find((c) => c.id === btn.dataset.mcpAdd);
      if (
        !entry || btn.disabled || inFlightCatalogIds.has(entry.id) ||
        isCatalogEntryInstalled(cachedServers, entry.id)
      ) {
        return;
      }
      btn.disabled = true;
      inFlightCatalogIds.add(entry.id);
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
      } finally {
        inFlightCatalogIds.delete(entry.id);
        btn.disabled = false;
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
  const syncShareToggleForTransport = () => {
    const modeRaw = $<HTMLSelectElement>('rs-mcp-auth-mode')?.value ?? 'http:oauth2';
    const isStdio = modeRaw.startsWith('stdio:');
    const shareEl = $<HTMLInputElement>('rs-mcp-share-fleet');
    if (!shareEl) return;
    shareEl.disabled = isStdio;
    if (isStdio) shareEl.checked = false;
    const label = shareEl.closest('label');
    if (label) label.hidden = isStdio;
  };
  $('rs-mcp-auth-mode')?.addEventListener('change', syncShareToggleForTransport);
  syncShareToggleForTransport();
  $('rs-mcp-hub-custom-form')?.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    if (customFormBusy) return;
    const form = ev.currentTarget as HTMLFormElement | null;
    const submitBtn = form?.querySelector<HTMLButtonElement>('button[type="submit"]') ?? null;
    customFormBusy = true;
    if (submitBtn) submitBtn.disabled = true;
    const name = $<HTMLInputElement>('rs-mcp-name')?.value.trim() ?? '';
    const modeRaw = $<HTMLSelectElement>('rs-mcp-auth-mode')?.value ?? 'http:oauth2';
    const [transport, authMode] = modeRaw.split(':');
    const endpoint = $<HTMLInputElement>('rs-mcp-endpoint')?.value.trim() ?? '';
    const secret = $<HTMLInputElement>('rs-mcp-secret')?.value.trim() ?? '';
    const approvalRaw = $<HTMLInputElement>('rs-mcp-approval')?.value ?? '';
    const attachDefault = $<HTMLInputElement>('rs-mcp-attach-default')?.checked ?? true;
    const shareFleet = transport === 'http' &&
      ($<HTMLInputElement>('rs-mcp-share-fleet')?.checked ?? false);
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
    } finally {
      customFormBusy = false;
      if (submitBtn) submitBtn.disabled = false;
    }
  });
}
