/** External CLI session-ownership banner, read-only refresh, and shell-safe resume command copy. */
import { $, lucideSvg } from '@rs/dom';
import { getSessionStoreState } from '@rs/session_store';
import { appHooks, showTransientNotice, state } from '@rs/state';

const MAX_SESSION_ID_LEN = 256;
const SAFE_UNQUOTED_SHELL_RE = /^[A-Za-z0-9._:@/-]+$/;

function hasForbiddenSessionIdChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (
      code <= 0x1f ||
      (code >= 0x7f && code <= 0x9f) ||
      code === 0x061c ||
      code === 0x200e ||
      code === 0x200f ||
      code === 0x2028 ||
      code === 0x2029 ||
      (code >= 0x202a && code <= 0x202e) ||
      (code >= 0x2066 && code <= 0x2069)
    ) {
      return true;
    }
  }
  return false;
}

const dismissedExternalCliSessions = new Set<string>();
const boundBannerEls = new WeakSet<HTMLElement>();
let copyResetTimer: ReturnType<typeof setTimeout> | null = null;
let refreshInFlight = false;

function shellQuoteArg(arg: string): string {
  if (arg.length > 0 && SAFE_UNQUOTED_SHELL_RE.test(arg)) return arg;
  return `'${arg.replace(/'/g, "'\\''")}'`;
}

/**
 * Formats a shell-safe local terminal resume command for `agentId` + `sessionId`.
 * Mirrors `redstart_protocol::cli_resume::format_cli_resume_command` 1-for-1.
 */
export function formatCliResumeCommand(
  agentId: string | null | undefined,
  sessionId: string | null | undefined,
): string | null {
  const rawAgent = (agentId ?? '').trim();
  const sid = (sessionId ?? '').trim();
  if (!rawAgent || !sid || sid.startsWith('-') || Array.from(sid).length > MAX_SESSION_ID_LEN) {
    return null;
  }
  if (hasForbiddenSessionIdChar(sid)) return null;
  const normalized = rawAgent.toLowerCase();
  if (normalized.startsWith('remote_')) return null;

  const quoted = shellQuoteArg(sid);
  switch (normalized) {
    case 'agy':
      return `agy -r ${quoted}`;
    case 'omp':
      return `omp -r ${quoted}`;
    case 'claude':
    case 'claude-agent-acp':
    case 'claude-code-acp':
      return `claude --resume ${quoted}`;
    case 'codex':
    case 'codex-acp':
      return `codex resume ${quoted}`;
    case 'gemini':
      return `gemini --resume ${quoted}`;
    case 'qwen':
      return `qwen --resume ${quoted}`;
    case 'opencode':
      return `opencode -s ${quoted}`;
    case 'goose':
      return `goose session --resume --name ${quoted}`;
    default:
      return null;
  }
}

/** Returns true when `sessionId` is currently flagged `live_external` by the host catalog. */
export function isSessionLiveExternal(sessionId: string | null | undefined): boolean {
  const sid = (sessionId ?? '').trim();
  if (!sid) return false;
  const localMatch = state.sessions.find((s) => s.sessionId === sid);
  if (localMatch && localMatch.liveState !== undefined) {
    return localMatch.liveState === 'live_external';
  }
  const unified = getSessionStoreState().unifiedPayload;
  if (unified) {
    const activeAgent = state.activeAgentId;
    const match = unified.sessions.find((s) =>
      s.is_self &&
      s.session_id === sid &&
      (!activeAgent || !s.agent_id || s.agent_id === activeAgent)
    );
    if (match?.live_state === 'live_external') return true;
  }
  return false;
}

function clearCopyResetTimer(): void {
  if (copyResetTimer !== null) {
    clearTimeout(copyResetTimer);
    copyResetTimer = null;
  }
}

function resetCopyButtonLabel(btn: HTMLButtonElement): void {
  btn.innerHTML = `${lucideSvg('copy', 13)}<span>Copy resume cmd</span>`;
}

function bindBannerOnce(banner: HTMLElement): void {
  if (boundBannerEls.has(banner)) return;
  boundBannerEls.add(banner);

  const refreshBtn = $<HTMLButtonElement>('rs-ext-cli-refresh-btn');
  if (refreshBtn) {
    refreshBtn.addEventListener('click', () => {
      if (refreshInFlight) return;
      refreshInFlight = true;
      refreshBtn.disabled = true;
      void Promise.allSettled([
        Promise.resolve().then(() => appHooks.refreshCurrentSessionSnapshotSilently()),
        Promise.resolve().then(() => appHooks.refreshSessions(true)),
      ]).finally(() => {
        refreshInFlight = false;
        refreshBtn.disabled = false;
        syncExternalCliBanner();
      });
    });
  }

  const copyBtn = $<HTMLButtonElement>('rs-ext-cli-copy-btn');
  if (copyBtn) {
    copyBtn.addEventListener('click', () => {
      const cmd = copyBtn.dataset.resumeCmd || '';
      if (!cmd) return;
      const onCopied = () => {
        if (copyBtn.dataset.resumeCmd !== cmd) return;
        copyBtn.innerHTML = `${lucideSvg('check', 13)}<span>Copied</span>`;
        clearCopyResetTimer();
        copyResetTimer = setTimeout(() => {
          copyResetTimer = null;
          resetCopyButtonLabel(copyBtn);
        }, 1600);
      };
      const onUnavailable = () => showTransientNotice(`Resume command: ${cmd}`, 5000);
      const clip = globalThis.navigator?.clipboard;
      if (clip && typeof clip.writeText === 'function') {
        clip.writeText(cmd).then(onCopied, onUnavailable);
      } else {
        onUnavailable();
      }
    });
  }

  const dismissBtn = $<HTMLButtonElement>('rs-ext-cli-dismiss-btn');
  if (dismissBtn) {
    dismissBtn.addEventListener('click', () => {
      if (state.sessionId) dismissedExternalCliSessions.add(state.sessionId);
      clearCopyResetTimer();
      const btn = $<HTMLButtonElement>('rs-ext-cli-copy-btn');
      if (btn) resetCopyButtonLabel(btn);
      banner.hidden = true;
    });
  }
}

/** Synchronizes `#rs-external-cli-banner` visibility and resume command for the active session. */
export function syncExternalCliBanner(): void {
  const banner = $('rs-external-cli-banner');
  if (!banner) return;
  bindBannerOnce(banner);

  const sid = state.sessionId;
  const shouldShow = Boolean(
    sid &&
      !state.isGenerating &&
      !dismissedExternalCliSessions.has(sid) &&
      !state.localPromptSessions.has(sid) &&
      isSessionLiveExternal(sid),
  );
  const copyBtn = $<HTMLButtonElement>('rs-ext-cli-copy-btn');
  banner.hidden = !shouldShow;
  if (!shouldShow || !sid) {
    clearCopyResetTimer();
    if (copyBtn) resetCopyButtonLabel(copyBtn);
    return;
  }

  if (copyBtn) {
    const cmd = formatCliResumeCommand(state.activeAgentId, sid);
    const nextCmd = cmd ?? '';
    if ((copyBtn.dataset.resumeCmd || '') !== nextCmd) {
      clearCopyResetTimer();
      resetCopyButtonLabel(copyBtn);
    }
    if (cmd) {
      copyBtn.hidden = false;
      copyBtn.dataset.resumeCmd = cmd;
      copyBtn.title = `Copy terminal resume command: ${cmd}`;
    } else {
      copyBtn.hidden = true;
      delete copyBtn.dataset.resumeCmd;
      copyBtn.title = '';
    }
  }
}

export function resetExternalCliBannerForTest(): void {
  dismissedExternalCliSessions.clear();
  clearCopyResetTimer();
  refreshInFlight = false;
}
