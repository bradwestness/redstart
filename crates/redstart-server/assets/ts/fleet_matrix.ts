/** Cross-OS Build/Verify Matrix dialog: multi-host OS/arch selection, live polling, logs & artifacts. */
import { apiGet, apiPost } from '@rs/api';
import { $, escapeHtml, lucideSvg } from '@rs/dom';
import { buildRemoteJumpUrl, isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import { appHooks, state } from '@rs/state';
import { formatOsArchLabel, type TeleportTargetHost } from '@rs/worktree_teleport';

export interface MatrixCommandPreset {
  label: string;
  command: string;
}

export interface MatrixTargetsPayload {
  self_host_id: string;
  repo_name?: string | null;
  branch?: string | null;
  is_dirty: boolean;
  hosts: TeleportTargetHost[];
  presets: MatrixCommandPreset[];
}

export interface PulledMatrixArtifact {
  rel_path: string;
  local_path?: string | null;
  bytes: number;
  sha256?: string | null;
  verified: boolean;
  error?: string | null;
}

export interface MatrixLegResult {
  leg_id: string;
  label: string;
  host_id: string;
  host_name: string;
  host_web_url: string;
  is_self: boolean;
  os: string;
  arch: string;
  mode: string;
  command?: string | null;
  prompt?: string | null;
  status: 'queued' | 'teleporting' | 'running' | 'passed' | 'failed';
  exit_code?: number | null;
  timed_out: boolean;
  duration_ms: number;
  stdout_tail: string;
  stderr_tail: string;
  error?: string | null;
  worktree_path?: string | null;
  worktree_cleaned: boolean;
  branch?: string | null;
  bundle_bytes: number;
  artifacts: PulledMatrixArtifact[];
  session_id?: string | null;
  agent_id?: string | null;
}

export interface MatrixRunSnapshot {
  matrix_id: string;
  repo_name: string;
  branch: string;
  head_sha: string;
  cwd: string;
  status: 'running' | 'passed' | 'failed' | 'partial';
  created_at: number;
  finished_at?: number | null;
  legs: MatrixLegResult[];
}

const POLL_INTERVAL_MS = 1200;

let initialized = false;
let targets: MatrixTargetsPayload | null = null;
let selectedHostIds = new Set<string>();
let activeRun: MatrixRunSnapshot | null = null;
let pollTimer: number | null = null;
let submitting = false;

export function parseArtifactPathsInput(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0)
    .slice(0, 8);
}

export function formatMatrixDuration(ms: number): string {
  if (!ms || ms < 1000) return `${Math.max(0, ms)}ms`;
  const secs = ms / 1000;
  return secs < 60 ? `${secs.toFixed(1)}s` : `${Math.floor(secs / 60)}m ${Math.round(secs % 60)}s`;
}

let pollGeneration = 0;
let pollConsecutiveErrors = 0;
const MAX_POLL_RETRIES = 3;

function stopPolling(): void {
  pollGeneration += 1;
  pollConsecutiveErrors = 0;
  if (pollTimer !== null) {
    globalThis.clearTimeout(pollTimer);
    pollTimer = null;
  }
}

function scheduleNextPoll(matrixId: string, gen: number): void {
  if (gen !== pollGeneration) return;
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  if (!dlg?.open || activeRun?.matrix_id !== matrixId || activeRun.status !== 'running') return;
  pollTimer = globalThis.setTimeout(() => {
    pollTimer = null;
    void pollActiveMatrixRun(matrixId, gen);
  }, POLL_INTERVAL_MS);
}
function setStatus(text: string, isErr = false): void {
  const el = $('rs-matrix-status');
  if (!el) return;
  el.textContent = text;
  el.hidden = !text;
  el.classList.toggle('rs-err-text', isErr);
}

function renderHostAndPresetControls(): void {
  const hostsEl = $('rs-matrix-hosts');
  if (hostsEl) {
    hostsEl.innerHTML = '';
    const hosts = targets?.hosts ?? [];
    for (const h of hosts) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip' + (selectedHostIds.has(h.host_id) ? ' active' : '');
      const dot = h.online ? 'rs-host-dot-online' : 'rs-host-dot-offline';
      const osArch = formatOsArchLabel(h.os, h.arch);
      b.innerHTML = `<span class="${dot}"></span>${
        escapeHtml(h.host_name + (h.is_self ? ' (this)' : ''))
      } <span class="rs-muted">(${escapeHtml(osArch)})</span>`;
      b.onclick = () => {
        if (submitting) return;
        if (selectedHostIds.has(h.host_id)) selectedHostIds.delete(h.host_id);
        else selectedHostIds.add(h.host_id);
        renderHostAndPresetControls();
      };
      hostsEl.appendChild(b);
    }
  }

  const presetsWrap = $('rs-matrix-presets-wrap');
  const presetsEl = $('rs-matrix-presets');
  const presets = targets?.presets ?? [];
  const currentCmd = ($<HTMLInputElement>('rs-matrix-cmd-input')?.value ?? '').trim();
  if (presetsWrap && presetsEl) {
    presetsWrap.hidden = presets.length === 0;
    presetsEl.innerHTML = '';
    for (const p of presets) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'rs-chip' + (currentCmd === p.command ? ' active' : '');
      b.textContent = p.label;
      b.title = p.command;
      b.onclick = () => {
        const inp = $<HTMLInputElement>('rs-matrix-cmd-input');
        if (inp) inp.value = p.command;
        renderHostAndPresetControls();
      };
      presetsEl.appendChild(b);
    }
  }

  const runBtn = $<HTMLButtonElement>('rs-matrix-submit');
  if (runBtn) {
    runBtn.disabled = submitting || selectedHostIds.size === 0 || !targets?.repo_name;
    runBtn.textContent = submitting
      ? 'Starting…'
      : `Run across ${selectedHostIds.size} host${selectedHostIds.size === 1 ? '' : 's'}`;
  }
}

function renderMatrixRunResults(): void {
  const wrap = $('rs-matrix-results');
  if (!wrap) return;
  if (!activeRun) {
    wrap.hidden = true;
    wrap.innerHTML = '';
    return;
  }
  wrap.hidden = false;
  const run = activeRun;
  const headerHtml = `<div class="rs-matrix-run-hdr">` +
    `<strong>${escapeHtml(run.repo_name)}</strong> ` +
    `<span class="rs-mono rs-muted">${escapeHtml(run.branch)} @ ${
      escapeHtml(run.head_sha.slice(0, 8))
    }</span>` +
    `<span class="rs-matrix-pill is-${escapeHtml(run.status)}">${
      escapeHtml(run.status.toUpperCase())
    }</span></div>`;

  const legsHtml = run.legs.map((leg) => {
    const kb = leg.bundle_bytes > 0
      ? `${Math.max(1, Math.round(leg.bundle_bytes / 1024))} KiB`
      : '0 B delta';
    const dur = leg.duration_ms > 0 ? ` · ${formatMatrixDuration(leg.duration_ms)}` : '';
    const exitStr = leg.exit_code !== null && leg.exit_code !== undefined
      ? ` · exit ${leg.exit_code}`
      : '';
    const errHtml = leg.error
      ? `<div class="rs-err-text" style="font-size:0.76rem;margin-top:0.25rem;">${
        escapeHtml(leg.error)
      }</div>`
      : '';
    const logs = [leg.stdout_tail, leg.stderr_tail].filter((s) => s.trim().length > 0).join(
      '\n--- stderr ---\n',
    );
    const logHtml = logs
      ? `<details class="rs-matrix-log"><summary>Output (${logs.length} chars)</summary><pre class="rs-mono">${
        escapeHtml(logs)
      }</pre></details>`
      : '';
    const artsHtml = leg.artifacts.length
      ? `<div class="rs-matrix-arts">${
        leg.artifacts.map((a) =>
          `<span class="rs-matrix-art${a.verified ? ' is-ok' : ' is-err'}" title="${
            escapeHtml(a.local_path || a.error || a.rel_path)
          }">${a.verified ? lucideSvg('check', 12) : lucideSvg('x', 12)}<span>${
            escapeHtml(a.rel_path)
          } · ${
            a.verified
              ? `SHA-256 (${Math.max(1, Math.round(a.bytes / 1024))} KiB)`
              : escapeHtml(a.error || 'failed')
          }</span></span>`
        ).join('')
      }</div>`
      : '';
    const openWtBtn = leg.worktree_path && !leg.worktree_cleaned &&
        (leg.status === 'failed' || leg.status === 'passed')
      ? `<button type="button" class="rs-matrix-open-btn" data-matrix-open-leg="${
        escapeHtml(leg.leg_id)
      }">${lucideSvg('gitBranch', 13)}<span>Open session in worktree</span></button>`
      : '';
    return `<div class="rs-matrix-leg">` +
      `<div class="rs-matrix-leg-top">` +
      `<div><strong>${escapeHtml(leg.host_name)}</strong> ` +
      `<span class="rs-muted">${escapeHtml(formatOsArchLabel(leg.os, leg.arch))}</span></div>` +
      `<span class="rs-matrix-pill is-${escapeHtml(leg.status)}">${
        escapeHtml(leg.status.toUpperCase())
      }</span></div>` +
      `<div class="rs-muted rs-mono" style="font-size:0.72rem;">${
        escapeHtml((leg.command || leg.prompt || '').slice(0, 120))
      } · ${escapeHtml(kb + dur + exitStr)}</div>` +
      `${errHtml}${artsHtml}${logHtml}` +
      `${openWtBtn ? `<div style="margin-top:0.35rem;">${openWtBtn}</div>` : ''}` +
      `</div>`;
  }).join('');

  wrap.innerHTML = headerHtml + legsHtml;
  wrap.querySelectorAll<HTMLButtonElement>('button[data-matrix-open-leg]').forEach((btn) => {
    btn.onclick = () => {
      const leg = activeRun?.legs.find((l) => l.leg_id === btn.dataset.matrixOpenLeg);
      if (leg) void openSessionInMatrixWorktree(leg);
    };
  });
}

async function openSessionInMatrixWorktree(leg: MatrixLegResult): Promise<void> {
  if (!leg.worktree_path) return;
  try {
    if (leg.session_id) {
      if (leg.is_self) {
        await appHooks.jumpToAgentSession(leg.agent_id ?? null, {
          sessionId: leg.session_id,
          cwd: leg.worktree_path,
        });
        $<HTMLDialogElement>('rs-matrix-dialog')?.close();
        return;
      }
      const url = buildRemoteJumpUrl(leg.host_web_url, leg.session_id, leg.agent_id ?? undefined);
      if (url && isSafeHostJumpUrl(url)) {
        globalThis.location.assign(url);
        return;
      }
    }
    const launched = await apiPost<{
      is_self: boolean;
      session_id: string;
      agent_id: string;
      host_web_url: string;
    }>('/api/fleet/launch', {
      host_id: leg.host_id,
      cwd: leg.worktree_path,
      agent_id: leg.agent_id ?? null,
    });
    if (!launched) return;
    if (launched.is_self) {
      await appHooks.jumpToAgentSession(launched.agent_id, {
        sessionId: launched.session_id,
        cwd: leg.worktree_path,
      });
      $<HTMLDialogElement>('rs-matrix-dialog')?.close();
      return;
    }
    const url = buildRemoteJumpUrl(launched.host_web_url, launched.session_id, launched.agent_id);
    if (url && isSafeHostJumpUrl(url)) globalThis.location.assign(url);
  } catch (err) {
    setStatus(err instanceof Error ? err.message : 'Failed opening worktree session.', true);
  }
}

async function pollActiveMatrixRun(expectedMatrixId: string, gen: number): Promise<void> {
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  if (gen !== pollGeneration || !dlg?.open || activeRun?.matrix_id !== expectedMatrixId) return;
  try {
    const latest = await apiGet<MatrixRunSnapshot>(
      `/api/fleet/matrix/${encodeURIComponent(expectedMatrixId)}`,
    );
    if (gen !== pollGeneration || !dlg.open || activeRun?.matrix_id !== expectedMatrixId) return;
    pollConsecutiveErrors = 0;
    activeRun = latest;
    renderMatrixRunResults();
    if (latest.status === 'running') {
      scheduleNextPoll(expectedMatrixId, gen);
    } else {
      stopPolling();
    }
  } catch (err) {
    if (gen !== pollGeneration || !dlg.open) return;
    pollConsecutiveErrors += 1;
    if (pollConsecutiveErrors <= MAX_POLL_RETRIES) {
      scheduleNextPoll(expectedMatrixId, gen);
    } else {
      stopPolling();
      setStatus(
        err instanceof Error ? `Matrix poll lost: ${err.message}` : 'Matrix poll connection lost.',
        true,
      );
    }
  }
}

function startPollingIfRunning(): void {
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  if (!dlg?.open || !activeRun || activeRun.status !== 'running') return;
  stopPolling();
  const gen = pollGeneration;
  scheduleNextPoll(activeRun.matrix_id, gen);
}

export async function openMatrixDialog(cwdOverride?: string | null): Promise<void> {
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  if (!dlg) return;
  stopPolling();
  const openGen = pollGeneration;
  const cwd = (cwdOverride ?? state.cwd ?? '').trim();
  setStatus('Loading fleet OS/arch targets…');
  if (!dlg.open) dlg.showModal();
  renderMatrixRunResults();
  startPollingIfRunning();
  try {
    const qs = cwd ? `?cwd=${encodeURIComponent(cwd)}` : '';
    const data = await apiGet<MatrixTargetsPayload>(`/api/fleet/matrix/targets${qs}`);
    if (!dlg.open) return;
    targets = data;
    selectedHostIds = new Set(data.hosts.filter((h) => h.online).map((h) => h.host_id));
    if (selectedHostIds.size === 0 && data.hosts[0]) {
      selectedHostIds.add(data.hosts[0].host_id);
    }
    const cmdInput = $<HTMLInputElement>('rs-matrix-cmd-input');
    if (cmdInput && !cmdInput.value.trim() && data.presets[0]) {
      cmdInput.value = data.presets[0].command;
    }
    setStatus(
      data.repo_name ? '' : 'Current workspace is not a Git repository — open a Git repo first.',
      !data.repo_name,
    );
    renderHostAndPresetControls();
    renderMatrixRunResults();
    if (openGen === pollGeneration) startPollingIfRunning();
  } catch (err) {
    if (!dlg.open) return;
    setStatus(err instanceof Error ? err.message : 'Failed loading matrix targets.', true);
  }
}

async function submitMatrixRun(ev: Event): Promise<void> {
  ev.preventDefault();
  if (submitting || !targets) return;
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  const cwd = (state.cwd || '').trim();
  const cmd = ($<HTMLInputElement>('rs-matrix-cmd-input')?.value ?? '').trim();
  const artifacts = parseArtifactPathsInput(
    $<HTMLInputElement>('rs-matrix-artifacts-input')?.value ?? '',
  );
  const includeWip = $<HTMLInputElement>('rs-matrix-wip-cb')?.checked ?? true;
  const keepWorktree = $<HTMLInputElement>('rs-matrix-keep-cb')?.checked ?? false;
  if (!cwd || !cmd || selectedHostIds.size === 0) {
    setStatus('Select at least one host and enter a build/test command.', true);
    return;
  }

  submitting = true;
  renderHostAndPresetControls();
  setStatus('Teleporting worktrees and starting parallel verification…');
  stopPolling();
  const submitGen = pollGeneration;

  try {
    const legs = [...selectedHostIds].map((hostId) => ({
      host: hostId,
      command: cmd,
      artifact_paths: artifacts,
    }));
    const run = await apiPost<MatrixRunSnapshot>('/api/fleet/matrix', {
      cwd,
      legs,
      include_wip: includeWip,
      keep_worktree: keepWorktree,
    });
    activeRun = run;
    if (!dlg?.open || submitGen !== pollGeneration) return;
    setStatus('');
    renderMatrixRunResults();
    startPollingIfRunning();
  } catch (err) {
    if (!dlg?.open || submitGen !== pollGeneration) return;
    setStatus(err instanceof Error ? err.message : 'Failed starting matrix verification.', true);
  } finally {
    submitting = false;
    renderHostAndPresetControls();
  }
}

export function initFleetMatrixUi(): void {
  if (initialized || typeof document === 'undefined') return;
  initialized = true;
  const dlg = $<HTMLDialogElement>('rs-matrix-dialog');
  dlg?.addEventListener('close', () => stopPolling());
  $('rs-matrix-close')?.addEventListener('click', () => dlg?.close());
  $('rs-matrix-cancel')?.addEventListener('click', () => dlg?.close());
  $('rs-matrix-cmd-input')?.addEventListener('input', () => renderHostAndPresetControls());
  $('rs-matrix-form')?.addEventListener('submit', (ev) => void submitMatrixRun(ev));
  $('rs-matrix-btn')?.addEventListener('click', () => void openMatrixDialog());
}
