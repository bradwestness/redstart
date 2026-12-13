/** Peer-to-peer Worktree Teleport ("Continue on another host") dialog & handoff draft loader. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml } from '@rs/dom';
import { isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import { saveDraft } from '@rs/plan';
import { appHooks, state } from '@rs/state';

export interface TeleportTargetHost {
  host_id: string;
  host_name: string;
  host_web_url: string;
  is_self: boolean;
  online: boolean;
  os: string;
  arch: string;
  has_repo: boolean;
  repo_path?: string | null;
  agents: string[];
}

export interface TeleportTargetsPayload {
  self_host_id: string;
  repo_name?: string | null;
  branch?: string | null;
  is_dirty: boolean;
  hosts: TeleportTargetHost[];
}

export interface TeleportResultPayload {
  host_id: string;
  host_name: string;
  host_web_url: string;
  is_self: boolean;
  agent_id?: string | null;
  session_id?: string | null;
  draft_id?: string | null;
  handoff_prompt?: string | null;
  worktree_path: string;
  branch: string;
  head_sha: string;
  wip_applied: boolean;
  imported_checkpoints: number;
  bundle_bytes: number;
  files_changed_summary?: string | null;
  jump_url?: string | null;
}

interface HandoffDraftResponse {
  draft_id: string;
  session_id: string;
  agent_id?: string | null;
  text: string;
}

export interface OpenTeleportOptions {
  cwd?: string | null;
  sessionId?: string | null;
  sourceAgentId?: string | null;
}

let initialized = false;
let busy = false;
let currentOpts: OpenTeleportOptions = {};
let targetHosts: TeleportTargetHost[] = [];
let selectedHostId: string | null = null;
let selectedAgentId: string | null = null;
let dialogGeneration = 0;
/** Formats OS/arch pairs into concise labels (`macOS · arm64`, `Linux · x86_64`). */
export function formatOsArchLabel(os: string, arch: string): string {
  const cleanOs = os.toLowerCase();
  const osLabel = cleanOs === 'macos'
    ? 'macOS'
    : cleanOs === 'linux'
    ? 'Linux'
    : cleanOs === 'windows'
    ? 'Windows'
    : os || 'Unknown';
  const cleanArch = arch.toLowerCase();
  const archLabel = cleanArch === 'aarch64'
    ? 'arm64'
    : cleanArch === 'x86_64'
    ? 'x86_64'
    : arch || '';
  return archLabel && archLabel !== 'unknown' ? `${osLabel} · ${archLabel}` : osLabel;
}

function getSelectedHost(): TeleportTargetHost | null {
  return targetHosts.find((h) => h.host_id === selectedHostId) ??
    targetHosts.find((h) => !h.is_self && h.online) ??
    targetHosts.find((h) => !h.is_self) ??
    targetHosts[0] ??
    null;
}

function setStatus(text: string, isErr = false): void {
  const el = $('rs-teleport-status');
  if (!el) return;
  el.textContent = text;
  el.hidden = !text;
  el.classList.toggle('rs-err-text', isErr);
}

function renderHostAndAgentChips(): void {
  const hostsEl = $('rs-teleport-hosts');
  if (hostsEl) {
    hostsEl.innerHTML = '';
    if (!targetHosts.length) {
      hostsEl.innerHTML = '<span class="rs-muted">No hosts available.</span>';
    } else {
      for (const host of targetHosts) {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'rs-chip' + (selectedHostId === host.host_id ? ' active' : '');
        const dot = host.online ? 'rs-host-dot-online' : 'rs-host-dot-offline';
        const suffix = host.is_self ? ' (this)' : '';
        const osTag = formatOsArchLabel(host.os, host.arch);
        const repoTag = host.has_repo ? ' · repo ready' : '';
        b.innerHTML = `<span class="${dot}"></span>${escapeHtml(host.host_name + suffix)} ` +
          `<span class="rs-muted">(${escapeHtml(osTag + repoTag)})</span>`;
        b.onclick = () => {
          if (busy) return;
          selectedHostId = host.host_id;
          selectedAgentId = host.agents[0] ?? null;
          renderHostAndAgentChips();
        };
        hostsEl.appendChild(b);
      }
    }
  }
  const singleHint = $('rs-teleport-single-hint');
  if (singleHint) {
    singleHint.hidden = targetHosts.length === 0 || targetHosts.some((h) => !h.is_self);
  }
  const host = getSelectedHost();
  const agents = host?.agents ?? [];
  if (!selectedAgentId || (agents.length > 0 && !agents.includes(selectedAgentId))) {
    selectedAgentId = (state.activeAgentId && agents.includes(state.activeAgentId))
      ? state.activeAgentId
      : (agents[0] ?? null);
  }
  const agentsWrap = $('rs-teleport-agents-wrap');
  const agentsEl = $('rs-teleport-agents');
  if (agentsWrap && agentsEl) {
    agentsWrap.hidden = agents.length <= 1;
    agentsEl.innerHTML = '';
    for (const aid of agents) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip' + (selectedAgentId === aid ? ' active' : '');
      b.textContent = aid;
      b.onclick = () => {
        if (busy) return;
        selectedAgentId = aid;
        renderHostAndAgentChips();
      };
      agentsEl.appendChild(b);
    }
  }

  const submitBtn = $<HTMLButtonElement>('rs-teleport-submit');
  if (submitBtn) {
    submitBtn.disabled = busy || !host;
    submitBtn.textContent = busy
      ? 'Teleporting…'
      : host
      ? `Teleport & Continue on ${host.host_name}`
      : 'Teleport & Continue';
  }
}

export async function openTeleportDialog(opts: OpenTeleportOptions = {}): Promise<void> {
  const dlg = $<HTMLDialogElement>('rs-teleport-dialog');
  if (!dlg) return;
  const gen = ++dialogGeneration;
  currentOpts = {
    cwd: opts.cwd ?? state.cwd ?? null,
    sessionId: opts.sessionId ?? state.sessionId ?? null,
    sourceAgentId: opts.sourceAgentId ?? state.activeAgentId ?? null,
  };
  busy = false;
  targetHosts = [];
  selectedHostId = null;
  selectedAgentId = null;
  setStatus('Loading fleet hosts…');
  const metaEl = $('rs-teleport-source-meta');
  if (metaEl) metaEl.textContent = currentOpts.cwd || 'No workspace selected';
  if (!dlg.open) dlg.showModal();
  try {
    const cwdParam = currentOpts.cwd ? `?cwd=${encodeURIComponent(currentOpts.cwd)}` : '';
    const data = await apiGet<TeleportTargetsPayload>(`/api/fleet/matrix/targets${cwdParam}`);
    if (gen !== dialogGeneration || !dlg.open) return;
    targetHosts = Array.isArray(data.hosts) ? data.hosts : [];
    const preferred = targetHosts.find((h) => !h.is_self && h.online) ??
      targetHosts.find((h) => !h.is_self) ??
      targetHosts[0] ??
      null;
    selectedHostId = preferred?.host_id ?? null;
    selectedAgentId = preferred?.agents[0] ?? null;
    if (metaEl) {
      const repoDesc = data.repo_name
        ? `${data.repo_name} (${data.branch || 'HEAD'}${data.is_dirty ? ' · dirty WIP' : ''})`
        : (currentOpts.cwd || 'Not a Git repository');
      metaEl.textContent = repoDesc;
    }
    setStatus(
      data.repo_name
        ? ''
        : 'Current directory is not a Git repository — open a Git workspace first.',
      !data.repo_name,
    );
    renderHostAndAgentChips();
  } catch (err) {
    if (gen !== dialogGeneration || !dlg.open) return;
    setStatus(err instanceof Error ? err.message : 'Failed loading fleet hosts.', true);
    renderHostAndAgentChips();
  }
}

async function submitTeleport(ev: Event): Promise<void> {
  ev.preventDefault();
  if (busy) return;
  const dlg = $<HTMLDialogElement>('rs-teleport-dialog');
  const gen = dialogGeneration;
  const host = getSelectedHost();
  const cwd = (currentOpts.cwd || state.cwd || '').trim();
  if (!host || !cwd) {
    setStatus('Select a target host and Git workspace first.', true);
    return;
  }
  const includeWip = $<HTMLInputElement>('rs-teleport-wip-cb')?.checked ?? true;
  const includeCheckpoints = $<HTMLInputElement>('rs-teleport-ckpt-cb')?.checked ?? true;
  busy = true;
  renderHostAndAgentChips();
  setStatus(`Packing & teleporting worktree to ${host.host_name}…`);

  try {
    const res = await apiPost<TeleportResultPayload>('/api/fleet/teleport', {
      target_host_id: host.host_id,
      cwd,
      session_id: currentOpts.sessionId || null,
      source_agent_id: currentOpts.sourceAgentId || null,
      target_agent_id: selectedAgentId,
      include_wip: includeWip,
      include_checkpoints: includeCheckpoints,
      handoff_session: true,
    });
    if (gen !== dialogGeneration) return;
    if (!res) {
      setStatus('Empty response from teleport endpoint.', true);
      return;
    }
    dlg?.close();
    if (res.is_self && res.session_id) {
      if (res.handoff_prompt) {
        seedSessionHandoffDraft(res.session_id, res.handoff_prompt, res.agent_id ?? null);
      }
      await appHooks.jumpToAgentSession(res.agent_id ?? null, {
        sessionId: res.session_id,
        cwd: res.worktree_path,
      });
      if (res.handoff_prompt && state.sessionId === res.session_id) {
        applyHandoffDraftText(res.handoff_prompt);
      }
      return;
    }
    if (res.jump_url && isSafeHostJumpUrl(res.jump_url)) {
      globalThis.location.assign(res.jump_url);
      return;
    }
    setStatus(`Teleported to ${res.host_name}: ${res.worktree_path}`);
  } catch (err) {
    if (gen !== dialogGeneration) return;
    setStatus(err instanceof Error ? err.message : 'Worktree teleport failed.', true);
  } finally {
    if (gen === dialogGeneration) {
      busy = false;
      renderHostAndAgentChips();
    }
  }
}

function seedSessionHandoffDraft(
  sessionId: string | null | undefined,
  text: string,
  agentId: string | null = state.activeAgentId,
): void {
  const clean = text.trim();
  if (!clean) return;
  const sid = (sessionId ?? '').trim();
  if (sid) {
    saveDraft(sid, { text: clean, images: [], files: [], agentId });
  }
}

export function applyHandoffDraftText(text: string): void {
  const input = $<HTMLTextAreaElement>('rs-prompt-input');
  if (!input || !text.trim()) return;
  input.value = text;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
  try {
    input.setSelectionRange(text.length, text.length);
  } catch { /* ignore */ }
}

/** Loads `?draft_id=...` into `state.drafts` + composer once on boot after a cross-host teleport jump. */
export async function consumeHandoffDraftFromUrl(params: URLSearchParams): Promise<void> {
  const draftId = params.get('draft_id')?.trim();
  if (!draftId) return;
  const urlSessionId = params.get('session')?.trim() || null;
  try {
    const draft = await apiGet<HandoffDraftResponse>(
      `/api/sessions/handoff-draft/${encodeURIComponent(draftId)}`,
    );
    if (draft.text) {
      const sid = draft.session_id?.trim() || urlSessionId;
      const urlAgentId = params.get('agent')?.trim() || null;
      seedSessionHandoffDraft(sid, draft.text, urlAgentId || state.activeAgentId);
      if (!state.sessionId || state.sessionId === sid) {
        applyHandoffDraftText(draft.text);
      }
    }
  } catch {
    // Expired or invalid draft IDs fail silently.
  } finally {
    try {
      const next = new URL(globalThis.location.href);
      next.searchParams.delete('draft_id');
      globalThis.history?.replaceState?.(null, '', next.toString());
    } catch { /* ignore */ }
  }
}
export function initWorktreeTeleportUi(): void {
  if (initialized || typeof document === 'undefined') return;
  initialized = true;
  const dlg = $<HTMLDialogElement>('rs-teleport-dialog');
  dlg?.addEventListener('close', () => {
    dialogGeneration += 1;
    busy = false;
  });
  $('rs-teleport-close')?.addEventListener('click', () => dlg?.close());
  $('rs-teleport-cancel')?.addEventListener('click', () => dlg?.close());
  $('rs-teleport-form')?.addEventListener('submit', (ev) => void submitTeleport(ev));
  $('rs-teleport-btn')?.addEventListener('click', () => void openTeleportDialog());
}
