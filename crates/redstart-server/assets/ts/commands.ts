/** Local Redstart slash command registry, parser, and execution handlers. */
import { rpcCall } from '@rs/api';
import { $, getErrorMessage, isRecord } from '@rs/dom';
import { getDefaultMcp } from '@rs/history';
import { cancelPendingInteractiveForSession } from '@rs/interactive_state';
import { clearSessionActiveTurn } from '@rs/plan';
import { refreshSessions, upsertLocalSession } from '@rs/sessions';
import { openPrivateShell } from '@rs/pty_terminal';
import { openHandoffDialog } from '@rs/session_handoff';
import { appHooks, normalizeConfigOption, state } from '@rs/state';
import { syncTabStatus } from '@rs/tab_status';
import { setLiveActivity } from '@rs/timeline';
import type {
  ConfigOption,
  ConfigOptionChoice,
  ConfigOptionGroup,
  SlashCommandEntry,
} from '@rs/types';
import { openUsagePopover } from '@rs/usage';

export type LocalSlashAction =
  | 'clear'
  | 'new'
  | 'usage'
  | 'diff'
  | 'status'
  | 'rename'
  | 'export'
  | 'model'
  | 'pin'
  | 'fork'
  | 'handoff'
  | 'shell'
  | 'tasks';
export interface LocalSlashCommandDef {
  name: string;
  description: string;
}
export interface ParsedLocalSlashCommand {
  action: LocalSlashAction;
  arg: string;
  head: string;
}
interface ContinueBannerElement extends HTMLElement {
  _rsHideTimer?: ReturnType<typeof setTimeout>;
}

export const LOCAL_SLASH_COMMANDS: readonly LocalSlashCommandDef[] = [
  { name: '/clear', description: 'Archive current session and start a fresh one' },
  { name: '/new', description: 'Start a fresh session in this directory (or /new <path>)' },
  { name: '/usage', description: 'Inspect context window, token breakdown, and account quota' },
  { name: '/diff', description: 'Open workspace Git changes and diffs' },
  { name: '/status', description: 'Open host telemetry (CPU, RAM, disk, GPUs)' },
  { name: '/rename', description: 'Rename the current session (/rename <title>)' },
  { name: '/export', description: 'Download current session as Markdown' },
  { name: '/model', description: 'Focus model picker or switch (/model <name>)' },
  { name: '/pin', description: 'Pin or unpin the current session' },
  { name: '/fork', description: 'Fork the current session into a new branch' },
  { name: '/handoff', description: 'Continue this session with another local or remote agent' },
  { name: '/shell', description: 'Open end-to-end encrypted, agent-blind Private Shell' },
  { name: '/tasks', description: 'Open scheduled tasks' },
];

export const LOCAL_SLASH_ALIASES: Readonly<Record<string, LocalSlashAction>> = Object.freeze({
  '/clear': 'clear',
  '/new': 'new',
  '/usage': 'usage',
  '/cost': 'usage',
  '/context': 'usage',
  '/diff': 'diff',
  '/status': 'status',
  '/rename': 'rename',
  '/export': 'export',
  '/model': 'model',
  '/pin': 'pin',
  '/fork': 'fork',
  '/handoff': 'handoff',
  '/shell': 'shell',
  '/pty': 'shell',
  '/terminal': 'shell',
  '/tasks': 'tasks',
  '/schedules': 'tasks',
});

function flattenConfigChoices(
  options: ReadonlyArray<ConfigOptionChoice | ConfigOptionGroup> | undefined,
): ConfigOptionChoice[] {
  if (!Array.isArray(options)) return [];
  const out: ConfigOptionChoice[] = [];
  for (const item of options) {
    if ('options' in item && Array.isArray(item.options)) out.push(...item.options);
    else out.push(item);
  }
  return out;
}

export function getMergedSlashCommands(): SlashCommandEntry[] {
  const seen = new Set<string>();
  const merged: SlashCommandEntry[] = [];
  for (const cmd of [...LOCAL_SLASH_COMMANDS, ...(state.slashCommands || [])]) {
    if (!cmd || !cmd.name) continue;
    const key = cmd.name.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      merged.push(cmd);
    }
  }
  return merged;
}

export function parseLocalSlashCommand(rawText: string): ParsedLocalSlashCommand | null {
  const trimmed = String(rawText || '').trim();
  if (!trimmed.startsWith('/')) return null;
  const spaceIdx = trimmed.search(/\s/);
  const head = (spaceIdx >= 0 ? trimmed.slice(0, spaceIdx) : trimmed).toLowerCase();
  if (!Object.prototype.hasOwnProperty.call(LOCAL_SLASH_ALIASES, head)) return null;
  const action = LOCAL_SLASH_ALIASES[head];
  if (!action) return null;
  const arg = spaceIdx >= 0 ? trimmed.slice(spaceIdx + 1).trim() : '';
  return { action, arg, head };
}

export function showLocalCommandNote(msg: string): void {
  const banner = $<ContinueBannerElement>('rs-continue-banner');
  const msgEl = $('rs-continue-msg');
  const btn = $('rs-continue-btn');
  if (!banner || !msgEl) return;
  msgEl.textContent = msg;
  if (btn) btn.hidden = true;
  banner.hidden = false;
  if (banner._rsHideTimer !== undefined) clearTimeout(banner._rsHideTimer);
  banner._rsHideTimer = setTimeout(() => {
    if (btn) btn.hidden = false;
    if (state.ws?.readyState === WebSocket.OPEN) banner.hidden = true;
  }, 3200);
}

export function openInspectorTabFromCommand(tab: string): void {
  appHooks.openWorkspaceInspector(true);
  appHooks.switchInspectorTab(tab);
}

export async function handleModelCommand(arg: string): Promise<void> {
  const modelOpt = (state.configOptions || []).find(
    (o) =>
      String(o.category || '').toLowerCase() === 'model' ||
      String(o.id || '').toLowerCase() === 'model' ||
      String(o.name || '').toLowerCase().includes('model'),
  );
  const choices = flattenConfigChoices(modelOpt?.options);
  if (!modelOpt || !choices.length) {
    showLocalCommandNote('This agent does not expose selectable models.');
    return;
  }
  if (!arg) {
    appHooks.openConfigPopover(String(modelOpt.id));
    return;
  }
  const q = arg.toLowerCase();
  const match = choices.find((c) => c.value.toLowerCase() === q || c.name.toLowerCase() === q) ||
    choices.find((c) => c.value.toLowerCase().includes(q) || c.name.toLowerCase().includes(q));
  if (!match) {
    showLocalCommandNote(`No model matching "${arg}".`);
    return;
  }
  if (!state.sessionId) return;
  try {
    const r = await rpcCall<unknown>('session/set_config_option', {
      sessionId: state.sessionId,
      configId: modelOpt.id,
      value: match.value,
    });
    if (isRecord(r) && Array.isArray(r.configOptions)) {
      state.configOptions = r.configOptions
        .map(normalizeConfigOption)
        .filter((opt): opt is ConfigOption => opt !== null);
      appHooks.renderConfigOptions();
    }
    showLocalCommandNote(`Switched model to ${match.name || match.value}`);
  } catch (err) {
    showLocalCommandNote(`Couldn't switch model: ${getErrorMessage(err)}`);
  }
}

export async function executeLocalSlashCommand(rawText: string): Promise<boolean> {
  const parsed = parseLocalSlashCommand(rawText);
  if (!parsed) return false;
  const { action, arg } = parsed;

  switch (action) {
    case 'clear': {
      const oldSid = state.sessionId;
      const hasHistory = Boolean(oldSid && state.items.length > 0);
      const hasPending = Boolean(
        oldSid && ((state.pendingPermissions.get(oldSid)?.length ?? 0) > 0 ||
          (state.pendingElicitations.get(oldSid)?.length ?? 0) > 0),
      );
      if (oldSid && (state.isGenerating || state.activeTurns.has(oldSid) || hasPending)) {
        if (state.ws && state.ws.readyState === WebSocket.OPEN) {
          state.ws.send(
            JSON.stringify({
              jsonrpc: '2.0',
              method: 'session/cancel',
              params: { sessionId: oldSid },
            }),
          );
        }
        cancelPendingInteractiveForSession(oldSid);
        clearSessionActiveTurn(oldSid);
        setLiveActivity(null);
      } else if (oldSid) {
        cancelPendingInteractiveForSession(oldSid);
      }
      if (hasHistory && oldSid) {
        await appHooks.updateMeta(oldSid, { archived: true }).catch(() => {});
      }
      await appHooks.startNewSession(state.cwd);
      return true;
    }
    case 'new':
      await appHooks.startNewSession(arg || state.cwd);
      return true;
    case 'usage':
      openUsagePopover(false);
      return true;
    case 'diff':
      openInspectorTabFromCommand('changes');
      return true;
    case 'status':
      openInspectorTabFromCommand('host');
      return true;
    case 'rename': {
      if (!state.sessionId) return true;
      if (!arg) {
        showLocalCommandNote('Usage: /rename <new session title>');
        return true;
      }
      try {
        await appHooks.updateMeta(state.sessionId, { title: arg });
        upsertLocalSession(state.sessionId, { title: arg }, false);
        const titleEl = $('rs-session-title');
        if (titleEl) titleEl.textContent = arg;
        syncTabStatus();
      } catch (err) {
        showLocalCommandNote(`Couldn't rename session: ${getErrorMessage(err)}`);
      }
      return true;
    }
    case 'export':
      appHooks.exportCurrentSessionMarkdown();
      return true;
    case 'model':
      await handleModelCommand(arg);
      return true;
    case 'pin': {
      if (!state.sessionId) return true;
      const nextPinned = !state.meta[state.sessionId]?.pinned;
      await appHooks.updateMeta(state.sessionId, { pinned: nextPinned })
        .then(() =>
          showLocalCommandNote(nextPinned ? 'Pinned current session.' : 'Unpinned current session.')
        )
        .catch(() => {});
      return true;
    }
    case 'fork': {
      if (!state.sessionId) return true;
      try {
        const res = await rpcCall<unknown>('session/fork', {
          sessionId: state.sessionId,
          cwd: state.cwd,
          mcpServers: getDefaultMcp(),
        });
        const newId = isRecord(res)
          ? (typeof res.sessionId === 'string' && res.sessionId) ||
            (typeof res.id === 'string' && res.id) || ''
          : '';
        if (newId) {
          upsertLocalSession(newId, { cwd: state.cwd, title: null }, true);
          await refreshSessions();
          const forked = state.sessions.find((s) => s.sessionId === newId) || {
            sessionId: newId,
            cwd: state.cwd,
          };
          await appHooks.selectSession(forked);
        }
      } catch (err) {
        showLocalCommandNote(`Fork unavailable for this agent: ${getErrorMessage(err)}`);
      }
      return true;
    }
    case 'handoff': {
      void openHandoffDialog();
      return true;
    }
    case 'shell': {
      openPrivateShell(arg ? { cwd: arg } : undefined);
      return true;
    }
    case 'tasks': {
      const tasksBtn = $<HTMLButtonElement>('rs-side-schedules-btn');
      if (tasksBtn) tasksBtn.click();
      return true;
    }
  }
}

appHooks.getMergedSlashCommands = getMergedSlashCommands;
