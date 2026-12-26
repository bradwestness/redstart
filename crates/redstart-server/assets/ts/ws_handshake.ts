/** Server handshake negotiation, capability checks, and compatibility banner handling. */
import { $, getBasePrefix, getShellEl, isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import type { AgentDescriptor, SavedClientState, ServerHandshake } from '@rs/types';

const MAX_HANDSHAKE_U32 = 0xFFFFFFFF;
const MAX_HANDSHAKE_TOKEN_LEN = 64;
const MAX_HANDSHAKE_HOST_ID_LEN = 128;
const MAX_HANDSHAKE_HOST_NAME_LEN = 128;
const MAX_HANDSHAKE_DNS_LEN = 253;
const MAX_HANDSHAKE_CAPABILITIES = 64;
const SAFE_SERVER_VERSION_RE = /^[A-Za-z0-9._+-]+$/;
const SAFE_CAPABILITY_RE = /^[A-Za-z0-9_./-]+$/;
const SAFE_HOST_ID_RE = /^[A-Za-z0-9._-]+$/;
const ALLOWED_HOST_OS: ReadonlySet<string> = new Set(['linux', 'macos', 'windows', 'freebsd']);

interface BoundButtonElement extends HTMLButtonElement {
  _rsBound?: boolean;
}

const optStr = (v: unknown): string | null => (typeof v === 'string' ? v : null);

export function parseSavedState(raw: unknown): SavedClientState | null {
  if (!isRecord(raw)) return null;
  const lastByAgent: Record<string, string> = {};
  if (isRecord(raw.last_sessions_by_agent)) {
    for (const [k, v] of Object.entries(raw.last_sessions_by_agent)) {
      if (typeof v === 'string' && v) lastByAgent[k] = v;
    }
  }
  return {
    active_agent_id: optStr(raw.active_agent_id),
    active_session_id: optStr(raw.active_session_id),
    active_cwd: optStr(raw.active_cwd),
    busy_send_mode: optStr(raw.busy_send_mode),
    last_sessions_by_agent: lastByAgent,
  };
}

export function parseAgentCatalog(
  raw: unknown,
): { agents: AgentDescriptor[]; defaultAgent: string | null } {
  if (!isRecord(raw)) return { agents: [], defaultAgent: null };
  const agents: AgentDescriptor[] = Array.isArray(raw.agents)
    ? raw.agents
      .filter((i): i is Record<string, unknown> & { id: string } =>
        isRecord(i) && typeof i.id === 'string' && Boolean(i.id)
      )
      .map((i) => ({
        id: i.id,
        label: optStr(i.label) ?? undefined,
        name: optStr(i.name) ?? undefined,
        binary: optStr(i.binary) ?? undefined,
        available: typeof i.available === 'boolean' ? i.available : undefined,
        remote_host_id: optStr(i.remote_host_id) ?? undefined,
        remote_host_name: optStr(i.remote_host_name) ?? undefined,
        remote_agent_id: optStr(i.remote_agent_id) ?? undefined,
      }))
    : [];
  return { agents, defaultAgent: optStr(raw.default) || null };
}

export function resetReplayState(): void {
  state.isReplaying = false;
  state.replayBuffer = null;
  state.replayPlanSteps = null;
  state.replayConfigOptions = null;
  state.replayUsage = null;
}

export function parsePositiveU32(val: unknown, fallback: number): number {
  return typeof val === 'number' && Number.isInteger(val) && val >= 1 && val <= MAX_HANDSHAKE_U32
    ? val
    : fallback;
}

export function sanitizeServerVersion(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > MAX_HANDSHAKE_TOKEN_LEN) return null;
  return SAFE_SERVER_VERSION_RE.test(trimmed) ? trimmed : null;
}

export function sanitizeCapabilities(rawList: unknown): string[] {
  if (!Array.isArray(rawList)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  const limit = Math.min(rawList.length, MAX_HANDSHAKE_CAPABILITIES);
  for (let i = 0; i < limit; i += 1) {
    const item = rawList[i];
    if (typeof item !== 'string') continue;
    const trimmed = item.trim();
    if (!trimmed || trimmed.length > MAX_HANDSHAKE_TOKEN_LEN || !SAFE_CAPABILITY_RE.test(trimmed)) {
      continue;
    }
    if (!seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

export function sanitizeHostOs(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  if (!norm) return null;
  return ALLOWED_HOST_OS.has(norm) ? norm : 'other';
}

function sanitizeBoundedText(raw: unknown, maxLen: number): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > maxLen) return null;
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return null;
  }
  return trimmed;
}

export function parseServerHandshakeFromInit(init: unknown): ServerHandshake {
  const meta = isRecord(init) && isRecord(init._meta) ? init._meta : null;
  const rs = meta && isRecord(meta.redstart) ? meta.redstart : null;
  const rawApi = rs ? parsePositiveU32(rs.apiVersion, 0) : 0;
  const minClient = rs ? parsePositiveU32(rs.minClientApiVersion, 1) : 1;
  const serverVersion = rs ? sanitizeServerVersion(rs.serverVersion) : null;
  const capabilities = rs ? sanitizeCapabilities(rs.capabilities) : [];
  const hostOs = rs ? sanitizeHostOs(rs.hostOs) : null;
  const rawHostId = rs ? sanitizeBoundedText(rs.hostId, MAX_HANDSHAKE_HOST_ID_LEN) : null;
  const hostId = rawHostId && SAFE_HOST_ID_RE.test(rawHostId) ? rawHostId : null;
  const hostName = rs ? sanitizeBoundedText(rs.hostName, MAX_HANDSHAKE_HOST_NAME_LEN) : null;
  const tailnetDnsName = rs ? sanitizeBoundedText(rs.tailnetDnsName, MAX_HANDSHAKE_DNS_LEN) : null;
  return {
    serverVersion,
    apiVersion: rawApi,
    minClientApiVersion: minClient,
    capabilities,
    hostOs,
    hostId,
    hostName,
    tailnetDnsName,
    legacyUnversioned: rawApi === 0,
    hardIncompatible: false,
  };
}

export function isHardIncompatibleServer(): boolean {
  return Boolean(state.serverHandshake?.hardIncompatible);
}

export function buildWebInitializeParams(): Record<string, unknown> {
  const shell = getShellEl();
  const pageVersion = sanitizeServerVersion(shell?.dataset.serverVersion) || '0.1.0';
  const pageApi = parsePositiveU32(
    Number.parseInt(shell?.dataset.apiVersion || '1', 10),
    1,
  );
  return {
    protocolVersion: 1,
    clientCapabilities: { terminal: true, elicitation: { form: {}, url: {} } },
    clientInfo: { name: 'redstart-web', version: pageVersion },
    _meta: {
      redstart: {
        supportedCanonicalVersions: [1],
        clientApiVersion: pageApi,
        minServerApiVersion: 1,
      },
    },
  };
}

export function hasServerCapability(cap: string): boolean {
  return Boolean(
    state.serverHandshake &&
      Array.isArray(state.serverHandshake.capabilities) &&
      state.serverHandshake.capabilities.includes(cap),
  );
}

export type DefaultMcpServer = { type: 'http'; name: string; url: string; headers: never[] };

/** Returns the default loopback `redstart-server` MCP descriptor advertised by this host. */
export function getDefaultMcp(): DefaultMcpServer[] {
  const shellMcp = getShellEl()?.dataset.localMcpUrl?.trim() || '';
  if (/^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(?::\d+)?\//i.test(shellMcp)) {
    return [{ type: 'http', name: 'redstart-server', url: shellMcp, headers: [] }];
  }
  const loc = globalThis.location;
  const url = loc && (loc.hostname === '127.0.0.1' || loc.hostname === 'localhost')
    ? `${loc.origin}${getBasePrefix()}/mcp`
    : 'http://127.0.0.1:9123/mcp';
  return [{ type: 'http', name: 'redstart-server', url, headers: [] }];
}

/** Sends a lightweight host-local viewing-session lease hint when supported by the server. */
export function notifyViewingSession(sessionId: string | null | undefined): void {
  if (!hasServerCapability('client_session_lease')) return;
  const ws = state.ws;
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const sid = typeof sessionId === 'string' ? sessionId.trim() : '';
  try {
    ws.send(JSON.stringify({
      jsonrpc: '2.0',
      method: '_redstart/viewing_session',
      params: sid ? { sessionId: sid } : {},
    }));
  } catch { /* ignore transient send errors */ }
}

export function applyServerHandshakeFromInit(init: unknown): ServerHandshake {
  const shell = getShellEl();
  const hs = parseServerHandshakeFromInit(init);
  const pageVersion = sanitizeServerVersion(shell?.dataset.serverVersion) || '';
  const pageApi = parsePositiveU32(
    Number.parseInt(shell?.dataset.apiVersion || '1', 10),
    1,
  );
  let hard = false;
  let message = '';
  if (!hs.legacyUnversioned && pageApi < hs.minClientApiVersion) {
    hard = true;
    const verPart = hs.serverVersion ? ` v${hs.serverVersion}` : '';
    message =
      `Redstart server${verPart} requires Web UI API v${hs.minClientApiVersion} (loaded tab is v${pageApi}). Reload to update.`;
  } else if (
    !hs.legacyUnversioned &&
    (hs.apiVersion !== pageApi ||
      (pageVersion && hs.serverVersion && hs.serverVersion !== pageVersion))
  ) {
    const verPart = hs.serverVersion ? ` to v${hs.serverVersion}` : '';
    message = `Redstart server updated${verPart}. Reload this tab for the latest UI.`;
  }
  const prevHandshake = state.serverHandshake;
  const prevVersion = prevHandshake?.serverVersion || '';
  const nextVersion = hs.serverVersion || '';
  const versionChanged = Boolean(prevHandshake && prevVersion !== nextVersion);
  hs.hardIncompatible = hard;
  state.serverHandshake = hs;
  if (versionChanged) {
    state.serverUpdateAvailable = false;
    if (!state.serverUpdateBusy) {
      const statusEl = $('rs-server-update-status');
      if (statusEl) statusEl.textContent = 'In-place updates are enabled on this host.';
    }
  }
  appHooks.syncServerSelfUpdateUi();
  if (hard) {
    if (appHooks.isPttActive()) appHooks.stopPtt({ cancel: true });
    const cont = $('rs-continue-banner');
    if (cont) cont.hidden = true;
  }
  appHooks.syncComposerActionButton();
  appHooks.renderPromptQueue();
  const banner = $('rs-compat-banner');
  const msgEl = $('rs-compat-msg');
  const dismissBtn = $<HTMLButtonElement>('rs-compat-dismiss-btn');
  const reloadBtn = $<BoundButtonElement>('rs-compat-reload-btn');
  if (!banner || !msgEl) return hs;
  const key = `${hs.serverVersion || ''}:${hs.apiVersion}:${hs.minClientApiVersion}:${
    hard ? 'hard' : 'soft'
  }`;
  if (!message || (!hard && state.compatBannerDismissedKey === key)) {
    banner.hidden = true;
    return hs;
  }
  msgEl.textContent = message;
  banner.hidden = false;
  if (reloadBtn && !reloadBtn._rsBound) {
    reloadBtn._rsBound = true;
    reloadBtn.addEventListener('click', () => globalThis.location.reload());
  }
  if (dismissBtn) {
    dismissBtn.hidden = hard;
    dismissBtn.onclick = () => {
      state.compatBannerDismissedKey = key;
      banner.hidden = true;
    };
  }
  return hs;
}

appHooks.isHardIncompatibleServer = isHardIncompatibleServer;
appHooks.resetReplayState = resetReplayState;
