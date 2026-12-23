/** v2 Mid-Session Handoff ("Continue with another agent...") modal controller. */
import { apiGet, apiPost } from '@rs/api';
import { $, getErrorMessage, isRecord } from '@rs/dom';
import { saveDraft } from '@rs/plan';
import { appHooks, showTransientNotice, state } from '@rs/state';
import type { AgentDescriptor } from '@rs/types';

export interface SessionHandoffContext {
  sessionId: string;
  sourceAgentId: string | null;
  cwd: string | null;
}

export interface SessionHandoffResult {
  session_id: string;
  agent_id: string;
  agent_label: string;
  cwd: string;
  title: string;
  handoff_parent_id: string;
  remote_host_id?: string | null;
  remote_host_name?: string | null;
  seeded: boolean;
  seed_prompt?: string;
}

let activeCtx: SessionHandoffContext | null = null;
let selectedTargetAgentId: string | null = null;
let handoffBusy = false;
let handoffBound = false;
let dialogGeneration = 0;

export function formatAgentChoiceLabel(a: AgentDescriptor): string {
  const base = (a.label || a.name || a.id).trim();
  const via = a.remote_host_name?.trim();
  return via ? `${base} · via ${via}` : base;
}

export function parseSessionHandoffResult(raw: unknown): SessionHandoffResult | null {
  if (!isRecord(raw)) return null;
  const session_id = typeof raw.session_id === 'string' ? raw.session_id.trim() : '';
  const agent_id = typeof raw.agent_id === 'string' ? raw.agent_id.trim() : '';
  if (!session_id || !agent_id) return null;
  return {
    session_id,
    agent_id,
    agent_label: typeof raw.agent_label === 'string' && raw.agent_label.trim()
      ? raw.agent_label.trim()
      : agent_id,
    cwd: typeof raw.cwd === 'string' ? raw.cwd : '',
    title: typeof raw.title === 'string' ? raw.title : '',
    handoff_parent_id: typeof raw.handoff_parent_id === 'string' ? raw.handoff_parent_id : '',
    remote_host_id: typeof raw.remote_host_id === 'string' ? raw.remote_host_id : null,
    remote_host_name: typeof raw.remote_host_name === 'string' ? raw.remote_host_name : null,
    seeded: raw.seeded === true,
    seed_prompt: typeof raw.seed_prompt === 'string' ? raw.seed_prompt : undefined,
  };
}

function setStatus(msg: string | null): void {
  const el = $('rs-handoff-status');
  if (!el) return;
  el.textContent = msg ?? '';
  el.hidden = !msg;
}

function renderTargetChips(): void {
  const hostEl = $('rs-handoff-agents');
  const submitBtn = $<HTMLButtonElement>('rs-handoff-submit');
  if (!hostEl) return;
  const sourceId = activeCtx?.sourceAgentId ?? state.activeAgentId;
  const choices = state.agents.filter((a) => a.id !== sourceId);
  const effective = choices.length > 0 ? choices : state.agents;
  if (
    !selectedTargetAgentId ||
    !effective.some((a) => a.id === selectedTargetAgentId)
  ) {
    selectedTargetAgentId = effective[0]?.id ?? null;
  }
  hostEl.innerHTML = '';
  const localChoices = effective.filter((a) => !a.remote_host_id && !a.remote_host_name);
  const remoteChoices = effective.filter((a) => Boolean(a.remote_host_id || a.remote_host_name));
  const appendGroup = (label: string | null, items: readonly AgentDescriptor[]): void => {
    if (items.length === 0) return;
    const container = document.createElement('div');
    container.className = 'rs-handoff-group';
    if (label) {
      const hdr = document.createElement('div');
      hdr.className = 'rs-handoff-group-lbl';
      hdr.textContent = label;
      container.appendChild(hdr);
    }
    const row = document.createElement('div');
    row.className = 'rs-chips';
    for (const agent of items) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'rs-chip' + (selectedTargetAgentId === agent.id ? ' active' : '');
      btn.textContent = formatAgentChoiceLabel(agent);
      btn.disabled = handoffBusy;
      btn.onclick = () => {
        selectedTargetAgentId = agent.id;
        renderTargetChips();
      };
      row.appendChild(btn);
    }
    container.appendChild(row);
    hostEl.appendChild(container);
  };
  if (localChoices.length > 0 && remoteChoices.length > 0) {
    appendGroup('This Host', localChoices);
    appendGroup('Remote Peers', remoteChoices);
  } else {
    appendGroup(null, effective);
  }
  if (submitBtn) submitBtn.disabled = handoffBusy || !selectedTargetAgentId;
}

async function refreshAgentCatalogForHandoff(): Promise<void> {
  try {
    // Trigger launch-targets first so newly online peer agents sync into Host A's registry.
    await apiGet<unknown>('/api/fleet/launch-targets').catch(() => null);
    const raw = await apiGet<unknown>('/agents');
    if (isRecord(raw) && Array.isArray(raw.agents)) {
      const parsed: AgentDescriptor[] = raw.agents
        .filter((i): i is Record<string, unknown> & { id: string } =>
          isRecord(i) && typeof i.id === 'string' && Boolean(i.id)
        )
        .map((i) => ({
          id: i.id,
          label: typeof i.label === 'string' ? i.label : undefined,
          name: typeof i.name === 'string' ? i.name : undefined,
          remote_host_id: typeof i.remote_host_id === 'string' ? i.remote_host_id : undefined,
          remote_host_name: typeof i.remote_host_name === 'string' ? i.remote_host_name : undefined,
          remote_agent_id: typeof i.remote_agent_id === 'string' ? i.remote_agent_id : undefined,
        }));
      if (parsed.length > 0) state.agents = parsed;
    }
  } catch {
    // Keep existing cached agent list.
  }
}
export async function openHandoffDialog(ctx?: Partial<SessionHandoffContext>): Promise<void> {
  const sid = (ctx?.sessionId || state.sessionId || '').trim();
  if (!sid) {
    showTransientNotice('Open a session first before handing it off to another agent.');
    return;
  }
  const gen = ++dialogGeneration;
  activeCtx = {
    sessionId: sid,
    sourceAgentId: ctx?.sourceAgentId ?? state.activeAgentId,
    cwd: ctx?.cwd ?? state.cwd,
  };
  selectedTargetAgentId = null;
  handoffBusy = false;

  const dlg = $<HTMLDialogElement>('rs-handoff-dialog');
  const metaEl = $('rs-handoff-source-meta');
  const noteInput = $<HTMLTextAreaElement>('rs-handoff-note-input');
  if (metaEl) {
    const cwdDisplay = activeCtx.cwd || 'workspace';
    metaEl.textContent = `Workspace stays on this host (${cwdDisplay})`;
  }
  if (noteInput) noteInput.value = '';
  setStatus(null);
  renderTargetChips();
  if (dlg && !dlg.open) dlg.showModal();

  await refreshAgentCatalogForHandoff();
  if (gen !== dialogGeneration || (dlg && !dlg.open)) return;
  renderTargetChips();
}

async function submitHandoffForm(): Promise<void> {
  if (handoffBusy || !activeCtx || !selectedTargetAgentId) return;
  const gen = dialogGeneration;
  const reqCtx = activeCtx;
  const targetId = selectedTargetAgentId;
  handoffBusy = true;
  renderTargetChips();
  setStatus('Creating handoff session and transferring context...');
  const note = $<HTMLTextAreaElement>('rs-handoff-note-input')?.value.trim() || undefined;
  try {
    const raw = await apiPost<unknown>(
      `/api/sessions/${encodeURIComponent(reqCtx.sessionId)}/handoff`,
      {
        target_agent_id: targetId,
        source_agent_id: reqCtx.sourceAgentId,
        cwd: reqCtx.cwd,
        note,
        auto_send: true,
      },
    );
    if (gen !== dialogGeneration) return;
    const res = parseSessionHandoffResult(raw);
    if (!res) throw new Error('Invalid handoff response from server');
    handoffBusy = false;
    $<HTMLDialogElement>('rs-handoff-dialog')?.close();
    const via = res.remote_host_name ? ` (via ${res.remote_host_name})` : '';
    if (!res.seeded && res.seed_prompt) {
      saveDraft(res.session_id, {
        text: res.seed_prompt,
        images: [],
        files: [],
        agentId: res.agent_id,
      });
    }
    await appHooks.jumpToAgentSession(res.agent_id, {
      sessionId: res.session_id,
      cwd: res.cwd,
      title: res.title,
    });
    if (res.seeded) {
      showTransientNotice(`Handed off session to ${res.agent_label}${via}`);
    } else {
      showTransientNotice(
        `Created session on ${res.agent_label}${via}, but auto-send failed — review and send the drafted prompt.`,
        6000,
      );
    }
  } catch (err) {
    if (gen !== dialogGeneration) return;
    setStatus(`Handoff failed: ${getErrorMessage(err, 'request failed')}`);
  } finally {
    if (gen === dialogGeneration) {
      handoffBusy = false;
      renderTargetChips();
    }
  }
}

export function initSessionHandoffUi(): void {
  if (handoffBound || typeof document === 'undefined') return;
  handoffBound = true;
  const dlg = $<HTMLDialogElement>('rs-handoff-dialog');
  const close = (): void => {
    if (!handoffBusy) dlg?.close();
  };
  $('rs-handoff-btn')?.addEventListener('click', () => void openHandoffDialog());
  $('rs-handoff-close')?.addEventListener('click', close);
  $('rs-handoff-cancel')?.addEventListener('click', close);
  dlg?.addEventListener('cancel', (ev: Event) => {
    if (handoffBusy) ev.preventDefault();
  });
  dlg?.addEventListener('close', () => {
    dialogGeneration += 1;
    handoffBusy = false;
  });
  dlg?.addEventListener('click', (ev: MouseEvent) => {
    if (ev.target === dlg) close();
  });
  $('rs-handoff-form')?.addEventListener('submit', (ev: Event) => {
    ev.preventDefault();
    void submitHandoffForm();
  });
}

export function resetSessionHandoffForTest(): void {
  activeCtx = null;
  selectedTargetAgentId = null;
  handoffBusy = false;
  handoffBound = false;
  dialogGeneration = 0;
}
