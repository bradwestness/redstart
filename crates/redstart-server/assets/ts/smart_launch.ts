/** Stage 3: Smart host-agnostic `+ New` session launcher (Repo + Agent + Host auto-recommendation). */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml, getErrorMessage, getShellEl, isRecord } from '@rs/dom';
import { loadDirSuggestions } from '@rs/config_popover';
import { buildRemoteJumpUrl, isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import { appHooks, showTransientNotice, state } from '@rs/state';

export interface LaunchAgentSummary {
  id: string;
  name: string;
  running: boolean;
  is_default: boolean;
  remote_host_id?: string | null;
  remote_host_name?: string | null;
  remote_agent_id?: string | null;
}

export interface LaunchHostInfo {
  host_id: string;
  host_name: string;
  is_self: boolean;
  role: string;
  os: string;
  arch: string;
  online: boolean;
  can_wake: boolean;
  web_url: string;
  ws_url: string;
  default_cwd?: string | null;
  agents: LaunchAgentSummary[];
}

export interface RepoHostLocation {
  host_id: string;
  host_name: string;
  is_self: boolean;
  path: string;
  branch?: string | null;
  online: boolean;
  can_wake: boolean;
  role: string;
  score: number;
  agents: string[];
}

export interface UnifiedLaunchRepo {
  key: string;
  name: string;
  git_remote_url?: string | null;
  recommended_host_id: string;
  locations: RepoHostLocation[];
}

export interface LaunchTargetsPayload {
  self_host_id: string;
  self_host_name: string;
  has_multiple_hosts: boolean;
  hosts: LaunchHostInfo[];
  repos: UnifiedLaunchRepo[];
}

interface FleetLaunchResult {
  is_self: boolean;
  host_id: string;
  host_name: string;
  host_web_url: string;
  host_ws_url: string;
  agent_id: string;
  session_id?: string | null;
  cwd: string;
  waking: boolean;
}

let cachedTargets: LaunchTargetsPayload | null = null;
let fetchSeq = 0;
let selectedHostId: string | null = null;
let selectedAgentId: string | null = null;
let selectedRepoKey: string | null = null;
let launchBusy = false;
let customDirUserToggled = false;
const boundCustomDirEls = new WeakSet<HTMLElement>();

export function resetSmartLaunchForTest(): void {
  cachedTargets = null;
  fetchSeq = 0;
  selectedHostId = null;
  selectedAgentId = null;
  selectedRepoKey = null;
  launchBusy = false;
  customDirUserToggled = false;
}

export function parseLaunchTargetsPayload(raw: unknown): LaunchTargetsPayload | null {
  if (!isRecord(raw) || !Array.isArray(raw.hosts)) return null;
  const hosts: LaunchHostInfo[] = raw.hosts.filter(isRecord).map((h) => ({
    host_id: typeof h.host_id === 'string' ? h.host_id : '',
    host_name: typeof h.host_name === 'string' ? h.host_name : '',
    is_self: h.is_self === true,
    role: typeof h.role === 'string' ? h.role : 'host',
    os: typeof h.os === 'string' ? h.os : '',
    arch: typeof h.arch === 'string' ? h.arch : '',
    online: h.online === true,
    can_wake: h.can_wake === true,
    web_url: typeof h.web_url === 'string' ? h.web_url : '',
    ws_url: typeof h.ws_url === 'string' ? h.ws_url : '',
    default_cwd: typeof h.default_cwd === 'string' ? h.default_cwd : null,
    agents: Array.isArray(h.agents)
      ? h.agents.filter(isRecord).map((a) => ({
        id: typeof a.id === 'string' ? a.id : '',
        name: typeof a.name === 'string' ? a.name : (typeof a.id === 'string' ? a.id : ''),
        running: a.running === true,
        is_default: a.is_default === true,
        remote_host_id: typeof a.remote_host_id === 'string' ? a.remote_host_id : null,
        remote_host_name: typeof a.remote_host_name === 'string' ? a.remote_host_name : null,
        remote_agent_id: typeof a.remote_agent_id === 'string' ? a.remote_agent_id : null,
      })).filter((a) => Boolean(a.id))
      : [],
  })).filter((h) => Boolean(h.host_id));

  const repos: UnifiedLaunchRepo[] = Array.isArray(raw.repos)
    ? raw.repos.filter(isRecord).map((r) => ({
      key: typeof r.key === 'string' ? r.key : '',
      name: typeof r.name === 'string' ? r.name : '',
      git_remote_url: typeof r.git_remote_url === 'string' ? r.git_remote_url : null,
      recommended_host_id: typeof r.recommended_host_id === 'string' ? r.recommended_host_id : '',
      locations: Array.isArray(r.locations)
        ? r.locations.filter(isRecord).map((l) => ({
          host_id: typeof l.host_id === 'string' ? l.host_id : '',
          host_name: typeof l.host_name === 'string' ? l.host_name : '',
          is_self: l.is_self === true,
          path: typeof l.path === 'string' ? l.path : '',
          branch: typeof l.branch === 'string' ? l.branch : null,
          online: l.online === true,
          can_wake: l.can_wake === true,
          role: typeof l.role === 'string' ? l.role : 'host',
          score: typeof l.score === 'number' ? l.score : 0,
          agents: Array.isArray(l.agents)
            ? l.agents.filter((x): x is string => typeof x === 'string')
            : [],
        })).filter((l) => Boolean(l.host_id && l.path))
        : [],
    })).filter((r) => Boolean(r.key && r.locations.length))
    : [];

  return {
    self_host_id: typeof raw.self_host_id === 'string' ? raw.self_host_id : '',
    self_host_name: typeof raw.self_host_name === 'string' ? raw.self_host_name : '',
    has_multiple_hosts: raw.has_multiple_hosts === true || hosts.length > 1,
    hosts,
    repos,
  };
}

export function pickRecommendedHostForRepo(
  repo: UnifiedLaunchRepo,
  preferredAgentId: string | null,
): RepoHostLocation | null {
  if (!repo.locations.length) return null;
  const ranked = [...repo.locations].sort((a, b) => {
    const hasPrefA = preferredAgentId && a.agents.includes(preferredAgentId) ? 25 : 0;
    const hasPrefB = preferredAgentId && b.agents.includes(preferredAgentId) ? 25 : 0;
    return (b.score + hasPrefB) - (a.score + hasPrefA);
  });
  return ranked[0] ?? null;
}

function getSelectedHost(): LaunchHostInfo | null {
  if (!cachedTargets) return null;
  return cachedTargets.hosts.find((h) => h.host_id === selectedHostId) ??
    cachedTargets.hosts.find((h) => h.is_self) ??
    cachedTargets.hosts[0] ??
    null;
}

export function getSelectedLaunchAgentId(): string | null {
  return selectedAgentId;
}

function syncDialogForSelectedHost(): void {
  const host = getSelectedHost();
  const isSelf = !host || host.is_self;
  const browser = $('rs-dir-browser');
  if (browser) browser.hidden = !isSelf;
  const recentWrap = $('rs-recent-cwds-wrap');
  if (recentWrap && !isSelf) recentWrap.hidden = true;
  const wtSection = $('rs-worktree-section');
  if (wtSection) wtSection.hidden = !isSelf;
  const wtCb = $<HTMLInputElement>('rs-wt-toggle-cb');
  if (!isSelf && wtCb?.checked) {
    wtCb.checked = false;
    wtCb.dispatchEvent(new Event('change'));
  }
  const submitBtn = $('rs-new-session-form')?.querySelector<HTMLButtonElement>(
    'button[type="submit"]',
  );
  if (submitBtn && !launchBusy) {
    if (isSelf) {
      submitBtn.textContent = wtCb?.checked ? 'Create Worktree & Start' : 'Start Session';
    } else if (host && !host.online && host.can_wake) {
      submitBtn.textContent = `Wake & Start on ${host.host_name}`;
    } else if (host) {
      submitBtn.textContent = `Start on ${host.host_name}`;
    }
  }
}

function renderSmartLauncherControls(): void {
  const targets = cachedTargets;
  const reposWrap = $('rs-smart-repos-wrap');
  const reposEl = $('rs-smart-repos');
  if (reposWrap && reposEl) {
    const repos = targets?.repos ?? [];
    reposWrap.hidden = repos.length === 0;
    reposEl.innerHTML = '';
    for (const repo of repos.slice(0, 10)) {
      const b = document.createElement('button');
      b.className = 'rs-chip' + (selectedRepoKey === repo.key ? ' active' : '');
      const hostHint = targets?.has_multiple_hosts && repo.locations.length > 0
        ? ` · ${repo.locations.map((l) => l.host_name).slice(0, 2).join(', ')}`
        : '';
      b.textContent = `${repo.name}${hostHint}`;
      b.title = repo.git_remote_url || repo.locations[0]?.path || repo.name;
      b.onclick = () => {
        selectedRepoKey = repo.key;
        const best = pickRecommendedHostForRepo(repo, selectedAgentId);
        if (best) {
          selectedHostId = best.host_id;
          const inp = $<HTMLInputElement>('rs-new-cwd-input');
          if (inp) {
            inp.value = best.path;
            inp.dispatchEvent(new Event('change'));
          }
          if (best.is_self) loadDirSuggestions(best.path);
        }
        renderSmartLauncherControls();
      };
      reposEl.appendChild(b);
    }
  }

  const host = getSelectedHost();
  const agents: LaunchAgentSummary[] = host?.agents.length
    ? host.agents
    : state.agents.map((a) => ({
      id: a.id,
      name: a.label ?? a.name ?? a.id,
      running: false,
      is_default: a.id === state.activeAgentId,
      remote_host_id: a.remote_host_id ?? null,
      remote_host_name: a.remote_host_name ?? null,
      remote_agent_id: a.remote_agent_id ?? null,
    }));
  if (!selectedAgentId || (agents.length > 0 && !agents.some((a) => a.id === selectedAgentId))) {
    selectedAgentId = agents.find((a) => a.id === state.activeAgentId)?.id ??
      agents.find((a) => a.is_default)?.id ??
      agents[0]?.id ??
      state.activeAgentId ??
      null;
  }

  const agentsWrap = $('rs-smart-agents-wrap');
  const agentsEl = $('rs-smart-agents');
  if (agentsWrap && agentsEl) {
    agentsWrap.hidden = agents.length <= 1;
    agentsEl.innerHTML = '';
    for (const a of agents) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip' + (selectedAgentId === a.id ? ' active' : '');
      b.textContent = a.remote_host_name ? `${a.name} · via ${a.remote_host_name}` : a.name;
      b.onclick = () => {
        selectedAgentId = a.id;
        renderSmartLauncherControls();
      };
      agentsEl.appendChild(b);
    }
  }

  const hostsWrap = $('rs-smart-hosts-wrap');
  const hostsEl = $('rs-smart-hosts');
  if (hostsWrap && hostsEl) {
    const showHosts = Boolean(targets && targets.hosts.length > 1);
    hostsWrap.hidden = !showHosts;
    hostsEl.innerHTML = '';
    if (showHosts && targets) {
      for (const h of targets.hosts) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'rs-chip' + (selectedHostId === h.host_id ? ' active' : '');
        const dot = h.online
          ? '<span class="rs-host-dot-online"></span>'
          : '<span class="rs-host-dot-offline"></span>';
        const suffix = h.is_self ? ' (this)' : (!h.online && h.can_wake ? ' · Wake' : '');
        b.innerHTML = `${dot}${escapeHtml(h.host_name)}${escapeHtml(suffix)}`;
        b.onclick = () => {
          selectedHostId = h.host_id;
          const activeRepo = selectedRepoKey
            ? targets.repos.find((r) => r.key === selectedRepoKey)
            : null;
          const loc = activeRepo?.locations.find((l) => l.host_id === h.host_id);
          const inp = $<HTMLInputElement>('rs-new-cwd-input');
          if (inp && loc) {
            inp.value = loc.path;
            inp.dispatchEvent(new Event('change'));
          } else if (inp && h.default_cwd && !h.is_self) {
            inp.value = h.default_cwd;
          }
          if (h.is_self && inp) loadDirSuggestions(inp.value);
          renderSmartLauncherControls();
        };
        hostsEl.appendChild(b);
      }
    }
  }
  syncDialogForSelectedHost();
}

function bindCustomDirToggle(): HTMLDetailsElement | null {
  const el = $<HTMLDetailsElement>('rs-new-session-custom-dir');
  if (!el) return null;
  if (!boundCustomDirEls.has(el)) {
    boundCustomDirEls.add(el);
    const summary = el.querySelector('summary');
    summary?.addEventListener('click', () => {
      customDirUserToggled = true;
    });
  }
  return el;
}

export function prepareSmartLaunchOnOpen(): void {
  selectedRepoKey = null;
  selectedAgentId = state.activeAgentId;
  selectedHostId = cachedTargets?.self_host_id ?? null;
  customDirUserToggled = false;
  const customDirDetails = bindCustomDirToggle();
  if (customDirDetails) {
    customDirDetails.open = !cachedTargets || cachedTargets.repos.length === 0;
  }
  renderSmartLauncherControls();
  const seq = ++fetchSeq;
  void apiGet<unknown>('/api/fleet/launch-targets')
    .then((raw) => {
      if (seq !== fetchSeq) return;
      const parsed = parseLaunchTargetsPayload(raw);
      if (!parsed) return;
      cachedTargets = parsed;
      const selfAgents = parsed.hosts.find((h) => h.is_self)?.agents ?? [];
      if (selfAgents.length > 0) {
        state.agents = selfAgents.map((a) => ({
          id: a.id,
          label: a.name,
          name: a.name,
          remote_host_id: a.remote_host_id ?? undefined,
          remote_host_name: a.remote_host_name ?? undefined,
          remote_agent_id: a.remote_agent_id ?? undefined,
        }));
      }
      if (!selectedHostId) selectedHostId = parsed.self_host_id;
      if (customDirDetails && !customDirUserToggled) {
        customDirDetails.open = parsed.repos.length === 0;
      }
      renderSmartLauncherControls();
    })
    .catch(() => {
      if (seq !== fetchSeq) return;
      if (customDirDetails && !customDirUserToggled && !cachedTargets) {
        customDirDetails.open = true;
      }
    });
}

/** Handles Smart Launch submission when targeting a different agent or sibling host. */
export async function handleSmartLaunchSubmit(
  rawCwd: string,
  closeDialog: () => void,
): Promise<boolean> {
  const host = getSelectedHost();
  const isSelf = !host || host.is_self;
  const isWorktree = Boolean($<HTMLInputElement>('rs-wt-toggle-cb')?.checked);
  const targetAgent = selectedAgentId || state.activeAgentId || undefined;
  if (isSelf && (isWorktree || !targetAgent || targetAgent === state.activeAgentId)) {
    return false;
  }
  if (launchBusy) return true;
  launchBusy = true;
  const submitBtn = $('rs-new-session-form')?.querySelector<HTMLButtonElement>(
    'button[type="submit"]',
  );
  if (submitBtn) {
    submitBtn.disabled = true;
    submitBtn.textContent = isSelf ? 'Starting…' : `Starting on ${host?.host_name ?? 'host'}…`;
  }
  try {
    const res = await apiPost<FleetLaunchResult>('/api/fleet/launch', {
      host_id: isSelf ? undefined : host?.host_id,
      agent_id: targetAgent,
      cwd: rawCwd || undefined,
      wake_if_offline: true,
    });
    closeDialog();
    getShellEl()?.classList.remove('show-mobile-sidebar');
    if (!res) return true;
    if (res.waking) {
      showTransientNotice(`Sent Wake-on-LAN to ${res.host_name}. Retry once online.`, 5000);
      return true;
    }
    if (res.is_self && res.session_id) {
      await appHooks.jumpToAgentSession(res.agent_id, {
        sessionId: res.session_id,
        cwd: res.cwd,
      });
      return true;
    }
    if (!res.is_self && res.session_id) {
      const jumpUrl = buildRemoteJumpUrl(res.host_web_url, res.session_id, res.agent_id);
      if (isSafeHostJumpUrl(jumpUrl)) {
        globalThis.location.assign(jumpUrl);
      }
      return true;
    }
    return true;
  } catch (err) {
    showTransientNotice(getErrorMessage(err, 'Failed to launch session'), 4500);
    return true;
  } finally {
    launchBusy = false;
    if (submitBtn) submitBtn.disabled = false;
    syncDialogForSelectedHost();
  }
}
