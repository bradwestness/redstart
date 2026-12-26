/**
 * Visual Session Tree & Live DAG Agent Hub modal controller (`Alt+A` / `#rs-agent-hub-btn`).
 *
 * Thin HTMX + delegated-event controller over server-rendered `/partials/agent-hub` and JSON
 * action endpoints (`/api/agent-hub/*`, `/api/runs/*`).
 */

import { authHeaders } from '@rs/api';
import { $, getBasePrefix, getErrorMessage } from '@rs/dom';
import { buildRemoteJumpUrl, isSafeHostJumpUrl } from '@rs/multi_host_scopes';
import { appHooks, state } from '@rs/state';

export type AgentHubFilterKey = 'all' | 'active' | 'dag' | 'forks';
export type AgentHubScopeKey = 'all' | 'local';

let bound = false;
let activeFilter: AgentHubFilterKey = 'all';
let activeScope: AgentHubScopeKey = 'all';
let loadSeq = 0;
let actionSeq = 0;
const inFlightActions = new Set<string>();
const inFlightSteers = new Set<string>();

function baseUrl(path: string): string {
  return `${getBasePrefix()}${path}`;
}

export function buildAgentHubPartialUrl(
  filter: AgentHubFilterKey,
  sessionId?: string | null,
  scope: AgentHubScopeKey = activeScope,
): string {
  const qs = new URLSearchParams();
  qs.set('filter', filter);
  qs.set('scope', scope);
  if (sessionId && sessionId.trim()) qs.set('session_id', sessionId.trim());
  return baseUrl(`/partials/agent-hub?${qs.toString()}`);
}

export function updateAgentHubBadge(activeCount: number): void {
  const badge = $('rs-agent-hub-badge');
  if (!badge) return;
  if (activeCount > 0) {
    badge.textContent = activeCount > 99 ? '99+' : String(activeCount);
    badge.hidden = false;
  } else {
    badge.textContent = '';
    badge.hidden = true;
  }
}

function setHubFeedback(message: string | null, isError = false): void {
  const el = $('rs-agent-hub-feedback');
  if (!el) return;
  if (!message) {
    el.hidden = true;
    el.textContent = '';
    el.classList.remove('is-error');
    return;
  }
  el.hidden = false;
  el.textContent = message;
  el.classList.toggle('is-error', isError);
}

export function renderAgentHubLoadingShimmer(): string {
  const rows: ReadonlyArray<[number, number]> = [
    [44, 62],
    [56, 48],
    [38, 70],
    [50, 54],
  ];
  const rowHtml = rows.map(([titleW, metaW]) =>
    '<div class="rs-hub-shimmer-row">' +
    '<div class="rs-hub-shimmer-rail"><span class="rs-shimmer-dot"></span><span class="rs-hub-shimmer-track"></span></div>' +
    '<div class="rs-hub-shimmer-body">' +
    `<div class="rs-hub-shimmer-top"><span class="rs-shimmer-pill" style="width:3.6rem;height:1.05rem;"></span>` +
    `<span class="rs-shimmer-line" style="width:${titleW}%;height:0.78rem;"></span>` +
    `<span class="rs-shimmer-pill" style="width:3.8rem;height:1.05rem;margin-left:auto;"></span></div>` +
    `<span class="rs-shimmer-line" style="width:${metaW}%;height:0.64rem;"></span>` +
    '<div class="rs-hub-shimmer-actions"><span class="rs-shimmer-pill" style="width:3.4rem;height:1.2rem;"></span>' +
    '<span class="rs-shimmer-pill" style="width:3.2rem;height:1.2rem;"></span></div>' +
    '</div></div>'
  ).join('');
  return '<div class="rs-hub-shimmer" role="status" aria-label="Loading Agent Hub">' +
    '<div class="rs-hub-shimmer-filters">' +
    '<span class="rs-shimmer-pill" style="width:4.4rem;"></span>' +
    '<span class="rs-shimmer-pill" style="width:4.8rem;"></span>' +
    '<span class="rs-shimmer-pill" style="width:4.2rem;"></span>' +
    '<span class="rs-shimmer-pill" style="width:4.4rem;"></span>' +
    `</div>${rowHtml}</div>`;
}

export async function refreshAgentHubPartial(
  filter: AgentHubFilterKey = activeFilter,
  scope: AgentHubScopeKey = activeScope,
): Promise<boolean> {
  activeFilter = filter;
  activeScope = scope;
  const body = $('rs-agent-hub-body');
  if (!body) return false;
  const seq = ++loadSeq;
  const hasContent = Boolean(body.querySelector?.('.rs-agent-hub-content'));
  if (!hasContent) {
    body.innerHTML = renderAgentHubLoadingShimmer();
  }
  body.classList?.add('is-loading');
  try {
    const resp = await fetch(buildAgentHubPartialUrl(filter, state.sessionId, scope), {
      method: 'GET',
      credentials: 'same-origin',
      headers: { Accept: 'text/html', ...authHeaders() },
    });
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const html = await resp.text();
    if (seq !== loadSeq) return false;
    body.innerHTML = html;
    const root = body.querySelector<HTMLElement>('.rs-agent-hub-content');
    const activeCount = Number.parseInt(root?.dataset.activeCount ?? '0', 10);
    if (Number.isFinite(activeCount) && scope === 'all') updateAgentHubBadge(activeCount);
    return true;
  } catch (err) {
    if (seq === loadSeq) {
      setHubFeedback(`Failed to load Agent Hub: ${getErrorMessage(err)}`, true);
    }
    return false;
  } finally {
    if (seq === loadSeq) body.classList?.remove('is-loading');
  }
}

export async function refreshAgentHubBadgeCount(): Promise<void> {
  try {
    const resp = await fetch(baseUrl('/api/agent-hub?filter=active&scope=all'), {
      method: 'GET',
      credentials: 'same-origin',
      headers: { Accept: 'application/json', ...authHeaders() },
    });
    if (!resp.ok) return;
    const data = (await resp.json()) as { counts?: { active?: number } };
    const count = data.counts?.active;
    if (typeof count === 'number' && Number.isFinite(count)) {
      updateAgentHubBadge(count);
    }
  } catch {
    // ignore transient offline errors
  }
}

export function openAgentHub(): void {
  actionSeq++;
  const dlg = $<HTMLDialogElement>('rs-agent-hub-dialog');
  if (!dlg) return;
  setHubFeedback(null);
  if (!dlg.open) {
    if (typeof dlg.showModal === 'function') dlg.showModal();
    else dlg.setAttribute('open', '');
  }
  void refreshAgentHubPartial(activeFilter);
}

export function closeAgentHub(): void {
  actionSeq++;
  loadSeq++;
  const dlg = $<HTMLDialogElement>('rs-agent-hub-dialog');
  if (!dlg) return;
  if (typeof dlg.close === 'function') dlg.close();
  else dlg.removeAttribute('open');
}

function isHubDialogStillOpen(): boolean {
  const dlg = $<HTMLDialogElement>('rs-agent-hub-dialog');
  return !dlg || dlg.open;
}

function actionDedupKey(action: string, ds: DOMStringMap): string | null {
  if (action === 'fork') {
    const sid = (ds.sessionId || '').trim();
    return sid ? `fork:${sid}` : null;
  }
  if (action === 'wake-dag') {
    const rid = (ds.runId || '').trim();
    return rid ? `wake-dag:${rid}` : null;
  }
  if (action === 'rewind-retry') {
    const rid = (ds.runId || '').trim();
    return rid ? `rewind-retry:${rid}` : null;
  }
  if (action === 'cancel') {
    const sid = (ds.sessionId || '').trim();
    const rid = (ds.runId || '').trim();
    return sid || rid ? `cancel:${rid}:${sid}` : null;
  }
  return null;
}

function setControlBusy(el: HTMLElement | null | undefined, busy: boolean): void {
  if (!el) return;
  if ('disabled' in el) (el as HTMLButtonElement).disabled = busy;
  if (busy) el.setAttribute('aria-busy', 'true');
  else el.removeAttribute('aria-busy');
}

async function postJsonAction(
  path: string,
  body?: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const resp = await fetch(baseUrl(path), {
    method: 'POST',
    credentials: 'same-origin',
    headers: {
      ...(body ? { 'Content-Type': 'application/json' } : {}),
      Accept: 'application/json',
      ...authHeaders(),
    },
    ...(body ? { body: JSON.stringify(body) } : {}),
  });
  const payload = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
  if (!resp.ok) {
    const msg = typeof payload.error === 'string' ? payload.error : `HTTP ${resp.status}`;
    throw new Error(msg);
  }
  return payload;
}

export async function handleAgentHubAction(
  action: string,
  ds: DOMStringMap,
  triggerEl?: HTMLElement | null,
): Promise<boolean> {
  if (action === 'jump') {
    const sid = (ds.sessionId || '').trim();
    if (!sid) return false;
    const agentId = (ds.agentId || '').trim() || null;
    const isRemote = ds.isSelf === '0';
    const hostWebUrl = (ds.hostWebUrl || '').trim();
    setHubFeedback(null);
    if (isRemote && hostWebUrl) {
      const targetUrl = buildRemoteJumpUrl(hostWebUrl, sid, agentId ?? undefined);
      if (isSafeHostJumpUrl(targetUrl)) {
        closeAgentHub();
        globalThis.location.assign(targetUrl);
        return true;
      }
      setHubFeedback('Remote host URL is not reachable over HTTPS or loopback.', true);
      return false;
    }
    closeAgentHub();
    try {
      await appHooks.jumpToAgentSession(agentId, { sessionId: sid });
      return true;
    } catch (err) {
      setHubFeedback(`Action failed: ${getErrorMessage(err)}`, true);
      return false;
    }
  }
  if (action === 'toggle-steer') {
    const nodeId = ds.nodeId || '';
    const body = $('rs-agent-hub-body');
    const form = body?.querySelector<HTMLFormElement>(
      `form[data-hub-steer-form="${CSS.escape ? CSS.escape(nodeId) : nodeId}"]`,
    );
    if (form) {
      form.hidden = !form.hidden;
      if (!form.hidden) form.querySelector<HTMLInputElement>('.rs-hub-steer-input')?.focus();
    }
    return true;
  }

  const dedupKey = actionDedupKey(action, ds);
  if (!dedupKey || inFlightActions.has(dedupKey)) return false;
  inFlightActions.add(dedupKey);
  setControlBusy(triggerEl, true);
  setHubFeedback(null);

  const remoteHostId = (ds.hostId || '').trim() || undefined;
  try {
    if (action === 'fork') {
      const sid = (ds.sessionId || '').trim();
      const myActionSeq = ++actionSeq;
      const res = await postJsonAction('/api/agent-hub/fork', {
        session_id: sid,
        agent_id: (ds.agentId || '').trim() || undefined,
        cwd: (ds.cwd || '').trim() || undefined,
        host_id: remoteHostId,
      });
      if (myActionSeq !== actionSeq) return true;
      const newSid = typeof res.session_id === 'string' ? res.session_id : '';
      const newAgent = typeof res.agent_id === 'string' ? res.agent_id : null;
      setHubFeedback(newSid ? `Forked session ${newSid.slice(0, 12)}` : 'Session forked');
      if (isHubDialogStillOpen()) await refreshAgentHubPartial(activeFilter, activeScope);
      if (myActionSeq !== actionSeq) return true;
      if (newSid) {
        const hostWebUrl = (ds.hostWebUrl || '').trim();
        if (ds.isSelf === '0' && hostWebUrl) {
          const targetUrl = buildRemoteJumpUrl(hostWebUrl, newSid, newAgent ?? undefined);
          if (isSafeHostJumpUrl(targetUrl)) {
            closeAgentHub();
            globalThis.location.assign(targetUrl);
          }
          return true;
        }
        closeAgentHub();
        await appHooks.jumpToAgentSession(newAgent, { sessionId: newSid });
      }
      return true;
    }
    if (action === 'wake-dag') {
      const rid = (ds.runId || '').trim();
      if (remoteHostId) {
        await postJsonAction('/api/agent-hub/run-action', {
          host_id: remoteHostId,
          run_id: rid,
          action: 'wake-dag',
        });
      } else {
        await postJsonAction(`/api/runs/${encodeURIComponent(rid)}/wake-dag`);
      }
      setHubFeedback('Resumed waiting task early.');
      if (isHubDialogStillOpen()) await refreshAgentHubPartial(activeFilter, activeScope);
      return true;
    }
    if (action === 'rewind-retry') {
      const rid = (ds.runId || '').trim();
      if (remoteHostId) {
        await postJsonAction('/api/agent-hub/run-action', {
          host_id: remoteHostId,
          run_id: rid,
          action: 'rewind-retry',
        });
      } else {
        await postJsonAction(`/api/runs/${encodeURIComponent(rid)}/rewind-retry`);
      }
      setHubFeedback('Rewound checkpoint and retried run.');
      if (isHubDialogStillOpen()) await refreshAgentHubPartial(activeFilter, activeScope);
      return true;
    }
    if (action === 'cancel') {
      const sid = (ds.sessionId || '').trim() || undefined;
      const rid = (ds.runId || '').trim() || undefined;
      const agentId = (ds.agentId || '').trim() || undefined;
      await postJsonAction('/api/agent-hub/cancel', {
        session_id: sid,
        run_id: rid,
        agent_id: agentId,
        host_id: remoteHostId,
      });
      setHubFeedback('Cancellation requested.');
      if (isHubDialogStillOpen()) await refreshAgentHubPartial(activeFilter, activeScope);
      return true;
    }
  } catch (err) {
    setHubFeedback(`Action failed: ${getErrorMessage(err)}`, true);
    if (
      (action === 'cancel' || action === 'wake-dag' || action === 'rewind-retry') &&
      isHubDialogStillOpen()
    ) {
      void refreshAgentHubPartial(activeFilter);
    }
    return false;
  } finally {
    inFlightActions.delete(dedupKey);
    setControlBusy(triggerEl, false);
  }
  return false;
}

export async function submitAgentHubSteer(form: HTMLFormElement): Promise<boolean> {
  const input = form.querySelector<HTMLInputElement>('.rs-hub-steer-input');
  const text = input?.value.trim() ?? '';
  const sid = (form.dataset.sessionId || '').trim();
  if (!sid || !text) return false;
  const steerKey = (form.dataset.hubSteerForm || '').trim() || sid;
  if (form.dataset.submitting === 'true' || inFlightSteers.has(steerKey)) return false;
  const submitBtn = form.querySelector<HTMLButtonElement>('button[type="submit"]');
  form.dataset.submitting = 'true';
  inFlightSteers.add(steerKey);
  setControlBusy(submitBtn, true);
  setHubFeedback(null);
  try {
    const res = await postJsonAction('/api/agent-hub/steer', {
      session_id: sid,
      agent_id: (form.dataset.agentId || '').trim() || undefined,
      cwd: (form.dataset.cwd || '').trim() || undefined,
      host_id: (form.dataset.hostId || '').trim() || undefined,
      text,
    });
    if (input) input.value = '';
    form.hidden = true;
    const mode = res.mode === 'steered' ? 'Steer delivered.' : 'Follow-up queued.';
    setHubFeedback(mode);
    if (isHubDialogStillOpen()) await refreshAgentHubPartial(activeFilter, activeScope);
    return true;
  } catch (err) {
    setHubFeedback(`Steer failed: ${getErrorMessage(err)}`, true);
    return false;
  } finally {
    delete form.dataset.submitting;
    inFlightSteers.delete(steerKey);
    setControlBusy(submitBtn, false);
  }
}

export function isAgentHubShortcut(ev: KeyboardEvent): boolean {
  if (ev.isComposing || ev.ctrlKey || ev.metaKey || ev.shiftKey || !ev.altKey) return false;
  return ev.code === 'KeyA' || ev.key.toLowerCase() === 'a';
}

export function bindAgentHubEvents(): void {
  if (bound || typeof document === 'undefined') return;
  bound = true;

  $('rs-agent-hub-btn')?.addEventListener('click', () => openAgentHub());
  $('rs-agent-hub-close-btn')?.addEventListener('click', () => closeAgentHub());
  $('rs-agent-hub-refresh-btn')?.addEventListener('click', () => {
    void refreshAgentHubPartial(activeFilter);
  });

  const dlg = $<HTMLDialogElement>('rs-agent-hub-dialog');
  dlg?.addEventListener('click', (ev: MouseEvent) => {
    if (ev.target === dlg) closeAgentHub();
  });
  dlg?.addEventListener('close', () => {
    actionSeq++;
    loadSeq++;
  });

  const body = $('rs-agent-hub-body');
  body?.addEventListener('click', (ev: MouseEvent) => {
    const target = ev.target as HTMLElement | null;
    const scopeBtn = target?.closest<HTMLElement>('[data-hub-scope]');
    if (scopeBtn) {
      const nextScope: AgentHubScopeKey = scopeBtn.dataset.hubScope === 'local' ? 'local' : 'all';
      void refreshAgentHubPartial(activeFilter, nextScope);
      return;
    }
    const filterBtn = target?.closest<HTMLElement>('[data-hub-filter]');
    if (filterBtn) {
      const next = (filterBtn.dataset.hubFilter || 'all') as AgentHubFilterKey;
      void refreshAgentHubPartial(next, activeScope);
      return;
    }
    const actBtn = target?.closest<HTMLElement>('[data-hub-action]');
    if (actBtn) {
      const action = actBtn.dataset.hubAction || '';
      void handleAgentHubAction(action, actBtn.dataset, actBtn);
    }
  });
  body?.addEventListener('submit', (ev: Event) => {
    const form = (ev.target as HTMLElement | null)?.closest<HTMLFormElement>(
      '[data-hub-steer-form]',
    );
    if (!form) return;
    ev.preventDefault();
    void submitAgentHubSteer(form);
  });

  document.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (!isAgentHubShortcut(ev)) return;
    ev.preventDefault();
    const dialog = $<HTMLDialogElement>('rs-agent-hub-dialog');
    if (dialog?.open) closeAgentHub();
    else openAgentHub();
  });

  void refreshAgentHubBadgeCount();
}

export function resetAgentHubForTest(): void {
  bound = false;
  activeFilter = 'all';
  activeScope = 'all';
  loadSeq = 0;
  actionSeq = 0;
  inFlightActions.clear();
  inFlightSteers.clear();
}
