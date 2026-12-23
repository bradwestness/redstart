/** Pure parsing, filtering, and metadata formatting helpers for the Stage 3 unified menu. */
import { escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import type { ActiveTurnInfo } from '@rs/types';

export const DEFAULT_RECENT_NON_LIVE_LIMIT = 5;
export type UnifiedFilterTab = 'recent' | 'all' | 'pinned';

export interface UnifiedSessionRecord {
  host_id: string;
  host_name: string;
  host_web_url: string;
  host_ws_url: string;
  is_self: boolean;
  agent_id: string;
  agent_label: string;
  session_id: string;
  title?: string | null;
  cwd?: string | null;
  updated_at: number;
  pinned: boolean;
  archived: boolean;
  active_turn?: ActiveTurnInfo | null;
  live_state?: string | null;
  message_count?: number | null;
  revision_count?: number | null;
}

export interface FleetSessionHostSummary {
  host_id: string;
  host_name: string;
  is_self: boolean;
  reachable: boolean;
}

export interface FleetSessionAgentSummary {
  id: string;
  label: string;
}

export interface FleetSessionHostError {
  host_id: string;
  host_name: string;
  error: string;
}

export interface FleetSessionsPayload {
  self_host_id: string;
  self_host_name: string;
  catalog_rev?: number;
  host_count: number;
  reachable_hosts: number;
  has_multiple_hosts: boolean;
  hosts: FleetSessionHostSummary[];
  agents: FleetSessionAgentSummary[];
  sessions: UnifiedSessionRecord[];
  errors: FleetSessionHostError[];
}

export interface UnifiedMenuFilters {
  tab: UnifiedFilterTab;
  hostId: string | null;
  agentId: string | null;
  includeArchived: boolean;
}

const sanitizeAgentSlug = (raw: string): string =>
  raw.toLowerCase().replace(/^[^a-z0-9]+/, '').replace(/[^a-z0-9]+/g, '-').slice(0, 20)
    .replace(/-+$/, '') || 'agent';

export function matchesAgentFilter(itemAgentId: string, filterAgentId: string): boolean {
  if (itemAgentId === filterAgentId) return true;
  const parts = itemAgentId.split('_');
  return parts.length === 4 && parts[0] === 'remote' &&
    parts[2] === sanitizeAgentSlug(filterAgentId);
}

function dedupeFilterAgents(
  rawAgents: readonly FleetSessionAgentSummary[],
): FleetSessionAgentSummary[] {
  const seenIds = new Set<string>();
  const seenLabels = new Set<string>();
  return rawAgents.filter((a) => {
    const lbl = a.label.trim().toLowerCase();
    if (!a.id || a.id.startsWith('remote_') || seenIds.has(a.id) || (lbl && seenLabels.has(lbl))) {
      return false;
    }
    seenIds.add(a.id);
    if (lbl) seenLabels.add(lbl);
    return true;
  });
}

export const countActiveAdvancedFilters = (f: UnifiedMenuFilters): number =>
  Number(Boolean(f.hostId)) + Number(Boolean(f.agentId)) + Number(f.includeArchived);

function parseSessionItem(raw: unknown): UnifiedSessionRecord | null {
  if (!isRecord(raw) || typeof raw.session_id !== 'string' || !raw.session_id.trim()) return null;
  const turn = isRecord(raw.active_turn) && typeof raw.active_turn.label === 'string'
    ? {
      agent_id: typeof raw.active_turn.agent_id === 'string'
        ? raw.active_turn.agent_id
        : (typeof raw.agent_id === 'string' ? raw.agent_id : ''),
      session_id: typeof raw.active_turn.session_id === 'string'
        ? raw.active_turn.session_id
        : raw.session_id,
      label: raw.active_turn.label,
      started_at: typeof raw.active_turn.started_at === 'number'
        ? raw.active_turn.started_at
        : undefined,
    }
    : null;
  return {
    host_id: typeof raw.host_id === 'string' ? raw.host_id : '',
    host_name: typeof raw.host_name === 'string' ? raw.host_name : '',
    host_web_url: typeof raw.host_web_url === 'string' ? raw.host_web_url : '',
    host_ws_url: typeof raw.host_ws_url === 'string' ? raw.host_ws_url : '',
    is_self: raw.is_self === true,
    agent_id: typeof raw.agent_id === 'string' ? raw.agent_id : '',
    agent_label: typeof raw.agent_label === 'string'
      ? raw.agent_label
      : (typeof raw.agent_id === 'string' ? raw.agent_id : ''),
    session_id: raw.session_id,
    title: typeof raw.title === 'string' ? raw.title : null,
    cwd: typeof raw.cwd === 'string' ? raw.cwd : null,
    updated_at: typeof raw.updated_at === 'number' ? raw.updated_at : 0,
    pinned: raw.pinned === true,
    archived: raw.archived === true,
    active_turn: turn,
    live_state: typeof raw.live_state === 'string' ? raw.live_state : null,
    message_count: typeof raw.message_count === 'number' ? raw.message_count : null,
    revision_count: typeof raw.revision_count === 'number' ? raw.revision_count : null,
  };
}

export function parseFleetSessionsPayload(raw: unknown): FleetSessionsPayload | null {
  if (!isRecord(raw) || !Array.isArray(raw.sessions)) return null;
  const hosts: FleetSessionHostSummary[] = Array.isArray(raw.hosts)
    ? raw.hosts.filter(isRecord).map((h) => ({
      host_id: typeof h.host_id === 'string' ? h.host_id : '',
      host_name: typeof h.host_name === 'string' ? h.host_name : '',
      is_self: h.is_self === true,
      reachable: h.reachable !== false,
    })).filter((h) => Boolean(h.host_id))
    : [];
  const agents: FleetSessionAgentSummary[] = Array.isArray(raw.agents)
    ? dedupeFilterAgents(
      raw.agents.filter(isRecord).map((a) => ({
        id: typeof a.id === 'string' ? a.id : '',
        label: typeof a.label === 'string' ? a.label : (typeof a.id === 'string' ? a.id : ''),
      })),
    )
    : [];
  const sessions = raw.sessions.map(parseSessionItem).filter(
    (s): s is UnifiedSessionRecord => s !== null,
  );
  const errors: FleetSessionHostError[] = Array.isArray(raw.errors)
    ? raw.errors.filter(isRecord).map((e) => ({
      host_id: typeof e.host_id === 'string' ? e.host_id : '',
      host_name: typeof e.host_name === 'string' ? e.host_name : '',
      error: typeof e.error === 'string' ? e.error : '',
    })).filter((e) => Boolean(e.host_name || e.host_id) && Boolean(e.error))
    : [];
  return {
    self_host_id: typeof raw.self_host_id === 'string' ? raw.self_host_id : '',
    self_host_name: typeof raw.self_host_name === 'string' ? raw.self_host_name : '',
    catalog_rev: typeof raw.catalog_rev === 'number' ? raw.catalog_rev : 0,
    host_count: typeof raw.host_count === 'number' ? raw.host_count : Math.max(1, hosts.length),
    reachable_hosts: typeof raw.reachable_hosts === 'number' ? raw.reachable_hosts : 1,
    has_multiple_hosts: raw.has_multiple_hosts === true || hosts.length > 1,
    hosts,
    agents,
    sessions,
    errors,
  };
}

export const UNIFIED_TAB_STORAGE_KEY = 'rs_unified_menu_tab';

export function normalizeUnifiedFilterTab(raw: unknown): UnifiedFilterTab {
  return raw === 'all' || raw === 'pinned' ? raw : 'recent';
}

export function readStoredUnifiedTab(): UnifiedFilterTab {
  try {
    return normalizeUnifiedFilterTab(globalThis.localStorage?.getItem(UNIFIED_TAB_STORAGE_KEY));
  } catch {
    return 'recent';
  }
}

export function writeStoredUnifiedTab(tab: UnifiedFilterTab): void {
  try {
    globalThis.localStorage?.setItem(UNIFIED_TAB_STORAGE_KEY, normalizeUnifiedFilterTab(tab));
  } catch {
    // Ignore storage quota or private-browsing failures.
  }
}

/** 3-tier live priority rank: 2 = active turn, 1 = live local/external process, 0 = idle. */
export function unifiedSessionLiveRank(item: UnifiedSessionRecord): number {
  if (item.active_turn || item.live_state === 'active_turn') return 2;
  if (item.live_state === 'live_local' || item.live_state === 'live_external') return 1;
  return 0;
}

export function isUnifiedSessionLive(item: UnifiedSessionRecord): boolean {
  return unifiedSessionLiveRank(item) > 0;
}

/** Orders sessions live-first (active turn > live process > idle), then pinned, then recency. */
export function sortUnifiedSessions(
  items: readonly UnifiedSessionRecord[],
): UnifiedSessionRecord[] {
  return [...items].sort((a, b) => {
    const rankDiff = unifiedSessionLiveRank(b) - unifiedSessionLiveRank(a);
    if (rankDiff !== 0) return rankDiff;
    const pinDiff = Number(b.pinned) - Number(a.pinned);
    if (pinDiff !== 0) return pinDiff;
    const tsDiff = (b.updated_at || 0) - (a.updated_at || 0);
    if (tsDiff !== 0) return tsDiff;
    return a.session_id.localeCompare(b.session_id);
  });
}

/** Splits sorted sessions into Live and Recent groups for subtle section dividers in `Recent`/`All`. */
export function partitionUnifiedLiveRecent(
  items: readonly UnifiedSessionRecord[],
  tab: UnifiedFilterTab,
): { showDividers: boolean; live: UnifiedSessionRecord[]; recent: UnifiedSessionRecord[] } {
  const live: UnifiedSessionRecord[] = [];
  const recent: UnifiedSessionRecord[] = [];
  for (const item of items) {
    if (isUnifiedSessionLive(item)) live.push(item);
    else recent.push(item);
  }
  return {
    showDividers: (tab === 'recent' || tab === 'all') && live.length > 0 && recent.length > 0,
    live,
    recent,
  };
}

export interface UnifiedRecentContextOptions {
  activeSessionId?: string | null;
  activeAgentId?: string | null;
  recentLimit?: number;
}

export function filterUnifiedSessions(
  items: readonly UnifiedSessionRecord[],
  f: UnifiedMenuFilters,
  rawQuery: string,
  searchSnippets?: Readonly<Record<string, string>>,
  ctx?: UnifiedRecentContextOptions,
): UnifiedSessionRecord[] {
  const q = rawQuery.trim().toLowerCase();
  const matched = items.filter((item) => {
    if (!f.includeArchived && item.archived) return false;
    if (f.tab === 'pinned' && !item.pinned) return false;
    if (f.hostId && item.host_id !== f.hostId) return false;
    if (f.agentId && !matchesAgentFilter(item.agent_id, f.agentId)) return false;
    if (q) {
      if (item.is_self && Boolean(searchSnippets?.[item.session_id])) return true;
      const hay = [
        item.title ?? '',
        item.cwd ?? '',
        item.host_name,
        item.agent_label,
        item.agent_id,
        item.session_id,
      ].join(' ').toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
  if (f.tab === 'recent' && !q) {
    const limit = Math.max(0, ctx?.recentLimit ?? DEFAULT_RECENT_NON_LIVE_LIMIT);
    const live = sortUnifiedSessions(matched.filter(isUnifiedSessionLive));
    const nonLive = matched.filter((it) => !isUnifiedSessionLive(it)).sort((a, b) => {
      const tsDiff = (b.updated_at || 0) - (a.updated_at || 0);
      return tsDiff !== 0 ? tsDiff : a.session_id.localeCompare(b.session_id);
    });
    const activeSid = (ctx?.activeSessionId ?? '').trim();
    const activeAid = (ctx?.activeAgentId ?? '').trim();
    const extraActive = activeSid
      ? nonLive.slice(limit).find((it) =>
        it.is_self && it.session_id === activeSid &&
        (!activeAid || !it.agent_id || it.agent_id === activeAid)
      )
      : undefined;
    const capped = nonLive.slice(0, limit);
    if (extraActive) capped.push(extraActive);
    return [...live, ...capped];
  }
  return sortUnifiedSessions(matched);
}

export function formatShortAge(epochSecs: number, nowMs: number = Date.now()): string {
  if (!epochSecs || epochSecs <= 0) return '';
  const diffSecs = Math.max(0, Math.floor(nowMs / 1000) - epochSecs);
  if (diffSecs < 60) return 'now';
  if (diffSecs < 3600) return `${Math.floor(diffSecs / 60)}m`;
  if (diffSecs < 86_400) return `${Math.floor(diffSecs / 3600)}h`;
  return `${Math.floor(diffSecs / 86_400)}d`;
}

export function folderNameFromCwd(cwd: string | null | undefined): string {
  const clean = (cwd || '').trim().replace(/[\\/]+$/, '');
  if (!clean) return '';
  const parts = clean.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || clean;
}

const RAW_UUID_TITLE_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Returns a clean human-readable session title, replacing raw UUIDs or blanks with folder/fallback. */
export function formatUnifiedSessionTitle(
  title: string | null | undefined,
  cwd: string | null | undefined,
  sessionId: string,
): string {
  const trimmed = (title || '').trim();
  if (trimmed && !RAW_UUID_TITLE_RE.test(trimmed)) return trimmed;
  const folder = folderNameFromCwd(cwd);
  if (folder) return folder;
  const sid = sessionId.trim();
  if (sid && !RAW_UUID_TITLE_RE.test(sid)) return sid;
  return 'Untitled session';
}

export function formatUnifiedMetaParts(
  item: UnifiedSessionRecord,
  showHost: boolean,
  showAgent: boolean,
  nowMs: number = Date.now(),
): { agent?: string; host?: string; folder?: string; age?: string } {
  const folder = folderNameFromCwd(item.cwd);
  const age = formatShortAge(item.updated_at, nowMs);
  return {
    agent: showAgent ? (item.agent_label || item.agent_id) : undefined,
    host: showHost ? item.host_name : undefined,
    folder: folder || undefined,
    age: age || undefined,
  };
}

function toEpochSecs(raw: unknown): number {
  if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) {
    return raw > 1e12 ? Math.floor(raw / 1000) : Math.floor(raw);
  }
  if (typeof raw === 'string' && raw) {
    const parsed = Date.parse(raw);
    if (Number.isFinite(parsed) && parsed > 0) return Math.floor(parsed / 1000);
  }
  return 0;
}

export function resolveLocalSessionUpdatedAt(
  sessionUpdatedAt: unknown,
  metaUpdatedAt: unknown,
  recencyScoreMs: number,
): number {
  const fromSession = toEpochSecs(sessionUpdatedAt);
  if (fromSession > 0) return fromSession;
  const fromMeta = toEpochSecs(metaUpdatedAt);
  if (fromMeta > 0) return fromMeta;
  if (Number.isFinite(recencyScoreMs) && recencyScoreMs > 0) {
    return Math.floor(recencyScoreMs / 1000);
  }
  return Math.floor(Date.now() / 1000);
}

export interface UnifiedRowRenderOptions {
  isActive: boolean;
  showHost: boolean;
  showAgent: boolean;
  snippet: string;
}

export function renderUnifiedErrorsInnerHtml(errors: readonly FleetSessionHostError[]): string {
  return errors.map((e) => {
    const host = e.host_name || e.host_id;
    const full = `${host}: ${e.error}`;
    return `<div class="rs-unified-error-row" title="${escapeHtml(full)}">${
      lucideSvg('alertTriangle', 13)
    }<span><strong>${escapeHtml(host)}</strong> · ${escapeHtml(e.error)}</span></div>`;
  }).join('');
}

export function renderUnifiedErrorsHtml(errors: readonly FleetSessionHostError[]): string {
  if (!errors.length) return '';
  return `<div class="rs-unified-errors" role="status">${
    renderUnifiedErrorsInnerHtml(errors)
  }</div>`;
}

export interface UnifiedRowParts {
  key: string;
  liveRank: number;
  liveTitle: string;
  titleText: string;
  submetaHtml: string;
  snippet: string;
  actionsHtml: string;
  innerHtml: string;
}

export function unifiedRowKey(
  item: Pick<UnifiedSessionRecord, 'host_id' | 'agent_id' | 'session_id'>,
): string {
  return `${item.host_id}\0${item.agent_id}\0${item.session_id}`;
}

export function buildUnifiedRowParts(
  item: UnifiedSessionRecord,
  opts: UnifiedRowRenderOptions,
): UnifiedRowParts {
  const { showHost, showAgent, snippet } = opts;
  const liveRank = unifiedSessionLiveRank(item);
  const liveTitle = liveRank === 2
    ? 'Running'
    : liveRank === 1
    ? (item.live_state === 'live_external' ? 'Live · CLI' : 'Live')
    : '';
  const titleText = formatUnifiedSessionTitle(item.title, item.cwd, item.session_id);
  const title = escapeHtml(titleText);
  const parts = formatUnifiedMetaParts(item, showHost, showAgent);
  const metaBits: string[] = [];
  if (parts.agent) {
    metaBits.push(`<span class="rs-session-agent-tag">${escapeHtml(parts.agent)}</span>`);
  }
  if (parts.host) {
    metaBits.push(`<span class="rs-session-host-tag rs-mono">${escapeHtml(parts.host)}</span>`);
  }
  if (parts.folder) metaBits.push(`<span class="rs-mono">${escapeHtml(parts.folder)}</span>`);
  if (parts.age) metaBits.push(`<span>${escapeHtml(parts.age)}</span>`);
  const submetaHtml = metaBits.join('<span class="rs-meta-sep">·</span>');
  const pinPrefix = item.pinned
    ? `<span class="rs-pin-mark" title="Pinned">${lucideSvg('pin', 12)}</span>`
    : '';
  const liveDot = liveRank === 2
    ? '<span class="rs-live-dot" title="Running"></span>'
    : liveRank === 1
    ? `<span class="rs-live-dot is-live-ok" title="${liveTitle}"></span>`
    : '';
  const miniBtn = (act: string, label: string, icon: string, cls = ''): string =>
    `<button type="button" class="rs-mini-icon-btn${cls}" data-action="${act}" title="${label}" aria-label="${label}">${icon}</button>`;
  const handoffBtn = (showAgent || showHost)
    ? miniBtn('handoff', 'Switch agent — continue in this workspace', lucideSvg('bot', 13))
    : '';
  const teleportBtn = showHost && item.cwd
    ? miniBtn('teleport', 'Move to host — copy worktree', lucideSvg('monitorUp', 13))
    : '';
  const localOnlyActions = item.is_self
    ? `<button type="button" class="rs-mini-icon-btn rs-wt-clean-btn" data-action="cleanup-worktree" hidden></button>${handoffBtn}${teleportBtn}`
    : '';
  const pinLabel = item.pinned ? 'Unpin session' : 'Pin session';
  const archLabel = item.archived ? 'Restore session' : 'Archive session';
  const actionsHtml = localOnlyActions +
    miniBtn('pin', pinLabel, lucideSvg('pin', 14), item.pinned ? ' active' : '') +
    miniBtn('archive', archLabel, lucideSvg(item.archived ? 'archiveRestore' : 'archive', 14));
  const snippetHtml = snippet ? `<div class="rs-session-snippet">${escapeHtml(snippet)}</div>` : '';
  const innerHtml = `<div class="rs-session-meta">` +
    `<div class="rs-session-title">${liveDot}${pinPrefix}<span class="rs-session-title-text">${title}</span></div>` +
    `<div class="rs-session-submeta">${submetaHtml}</div>` +
    `<div class="rs-session-wt" hidden></div>${snippetHtml}</div>` +
    `<div class="rs-row-actions">${actionsHtml}</div>`;
  return {
    key: unifiedRowKey(item),
    liveRank,
    liveTitle,
    titleText,
    submetaHtml,
    snippet,
    actionsHtml,
    innerHtml,
  };
}

export function renderUnifiedRowHtml(
  item: UnifiedSessionRecord,
  opts: UnifiedRowRenderOptions,
): string {
  const { innerHtml } = buildUnifiedRowParts(item, opts);
  return (
    `<div class="rs-session-row${opts.isActive ? ' active' : ''}" tabindex="0" data-unified="1"` +
    ` data-host-id="${escapeHtml(item.host_id)}"` +
    ` data-session-id="${escapeHtml(item.session_id)}" data-agent-id="${
      escapeHtml(item.agent_id)
    }"` +
    ` data-is-self="${item.is_self ? '1' : '0'}" data-pinned="${item.pinned ? '1' : '0'}"` +
    ` data-archived="${item.archived ? '1' : '0'}" data-host-url="${
      escapeHtml(item.host_web_url)
    }"` +
    ` data-cwd="${escapeHtml(item.cwd ?? '')}">${innerHtml}</div>`
  );
}
