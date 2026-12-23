/** Plan checklist bar, jump-to-latest badge, active-turn polling, drafts, and session cache. */
import { apiGet } from '@rs/api';
import { $, escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import { cancelPendingInteractiveForSession } from '@rs/interactive_state';
import * as ss from '@rs/session_store';
import { appHooks, state } from '@rs/state';
import { notifyTurnReady } from '@rs/tab_status';
import { captureTimelineAnchor } from '@rs/tool_groups';
import type { ActiveTurnInfo, PlanStep, SessionDraft } from '@rs/types';

export interface PlanStepEntry extends PlanStep {
  title: string;
}

const PLAN_BAR_HTML =
  '<div class="rs-plan-hdr" id="rs-plan-toggle"><span class="rs-plan-chev"></span><strong class="rs-mono rs-plan-count" style="flex-shrink:0;"></strong><span class="rs-plan-summary" style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;"></span></div><div class="rs-plan-progress-track"><div class="rs-plan-progress-fill"></div></div><div class="rs-plan-steps" hidden></div>';
const CHECKLIST_TITLE_RE = /update_steps|update_plan|todo_write|todowrite|write_todos/i;
const TERMINAL_STATUS_RE = /^(done|completed|skipped|failed|cancell?ed)$/i;
const ACTIVE_STATUS_RE = /^(in[_-]progress|active)$/i;
const delegatedPlanBars = new WeakSet<HTMLElement>();
let planEventsBound = false;

const planStepLabel = (step: PlanStep): string => String(step.title || step.content || '');

const isActivePlanStatus = (status: unknown): boolean =>
  ACTIVE_STATUS_RE.test(String(status || ''));

function hasClosest(target: EventTarget | null, selector: string): boolean {
  return isRecord(target) && typeof target.closest === 'function' &&
    Boolean(target.closest.call(target, selector));
}

function clearActiveTurnsTimer(): void {
  if (state.activeTurnsTimer === null) return;
  clearTimeout(state.activeTurnsTimer);
  state.activeTurnsTimer = null;
}

function renderPlanStepRow(step: PlanStep): string {
  const st = String(step.status || '').toLowerCase();
  const isDone = st === 'done' || st === 'completed';
  const isSkipped = st === 'skipped';
  const isCancelled = st === 'cancelled' || st === 'canceled';
  const isActive = isActivePlanStatus(st);
  const [icon, size, cls, color, mt]: [string, number, string, string, string] = isDone
    ? ['check', 13, '', 'color:var(--rs-ok-text);', '0.12rem']
    : isActive
    ? ['chevronRight', 13, '', 'color:var(--rs-accent);', '0.12rem']
    : st === 'failed' || isCancelled
    ? ['x', 13, '', 'color:var(--rs-err-text);', '0.12rem']
    : isSkipped
    ? ['minus', 13, ' class="rs-muted"', '', '0.12rem']
    : ['circle', 11, ' class="rs-muted"', '', '0.18rem'];
  const rowCls = isDone || isSkipped || isCancelled
    ? 'rs-plan-step done'
    : (isActive ? 'rs-plan-step active' : 'rs-plan-step');
  return `<div class="${rowCls}"><span${cls} style="${color}display:inline-flex;align-items:center;margin-top:${mt};flex-shrink:0;">${
    lucideSvg(icon, size)
  }</span><span>${escapeHtml(planStepLabel(step))}</span></div>`;
}

export function updateJumpLatestBtn(): void {
  const btn = $<HTMLButtonElement>('rs-jump-latest-btn');
  if (!btn) return;
  const visible = !state.isPinnedToBottom;
  btn.classList.toggle('is-visible', visible);
  btn.disabled = !visible;
  btn.tabIndex = visible ? 0 : -1;
  btn.setAttribute('aria-hidden', visible ? 'false' : 'true');
  if (!visible) return;
  const label = state.unseenUpdates > 0
    ? `View latest ${state.unseenUpdates === 1 ? 'update' : `${state.unseenUpdates} updates`}`
    : 'Jump to latest';
  btn.innerHTML = `${lucideSvg('arrowDown', 14)}<span>${escapeHtml(label)}</span>`;
}

export function noteUnseenUpdate(): void {
  if (!state.isReplaying && !state.isPinnedToBottom) {
    state.unseenUpdates += 1;
    updateJumpLatestBtn();
  }
}

export function extractPlanStepsFromObj(rawObj: unknown): PlanStepEntry[] | null {
  if (!isRecord(rawObj)) return null;
  const arr = rawObj.steps || rawObj.todos || rawObj.plan || rawObj.entries;
  if (!Array.isArray(arr)) return null;
  const steps: PlanStepEntry[] = [];
  for (const item of arr) {
    if (!isRecord(item)) continue;
    const rawText = item.title || item.content || item.step || item.description;
    const title = rawText ? String(rawText).trim() : '';
    if (!title) continue;
    const status = String(item.status || 'pending').toLowerCase();
    const priority = typeof item.priority === 'string' && item.priority ? item.priority : undefined;
    steps.push(
      priority ? { title, content: title, status, priority } : { title, content: title, status },
    );
  }
  return steps.length ? steps : null;
}

export function isChecklistToolTitle(title: unknown): boolean {
  return CHECKLIST_TITLE_RE.test(String(title || ''));
}

function ensurePlanBarStructure(bar: HTMLElement | null) {
  if (!bar) return null;
  if (!delegatedPlanBars.has(bar)) {
    delegatedPlanBars.add(bar);
    bar.addEventListener('click', (ev: Event) => {
      if (hasClosest(ev.target, '.rs-plan-hdr')) {
        state.planExpanded = !state.planExpanded;
        renderPlanBar();
      }
    });
  }
  if (!bar.querySelector('.rs-plan-hdr')) bar.innerHTML = PLAN_BAR_HTML;
  return {
    chev: bar.querySelector<HTMLElement>('.rs-plan-chev'),
    count: bar.querySelector<HTMLElement>('.rs-plan-count'),
    summary: bar.querySelector<HTMLElement>('.rs-plan-summary'),
    fill: bar.querySelector<HTMLElement>('.rs-plan-progress-fill'),
    stepsEl: bar.querySelector<HTMLElement>('.rs-plan-steps'),
  };
}

export function isTerminalPlanStatus(status: unknown): boolean {
  return TERMINAL_STATUS_RE.test(String(status || ''));
}

export function finalizePlanSteps<T extends PlanStep>(
  steps: readonly T[] | null | undefined,
  stopReason?: string | null,
): T[] {
  if (!Array.isArray(steps) || !steps.length) return [];
  const low = String(stopReason || '').toLowerCase();
  if (low === 'cancelled' || low === 'canceled' || low === 'error') {
    return steps.map((s) =>
      isTerminalPlanStatus(s.status) ? { ...s } : { ...s, status: 'cancelled' }
    );
  }
  if (steps.some((s) => !s.status || s.status.toLowerCase() === 'pending')) {
    return steps.map((s) => ({ ...s }));
  }
  return steps.map((
    s,
  ) => (isActivePlanStatus(s.status) ? { ...s, status: 'completed' } : { ...s }));
}

export function reconcilePlanSteps(
  replayedPlan: readonly PlanStep[] | null | undefined,
  persistedPlan: readonly PlanStep[] | null | undefined,
  hasActiveTurn: boolean,
): PlanStep[] {
  const rep = Array.isArray(replayedPlan) ? replayedPlan : [];
  const per = Array.isArray(persistedPlan) ? persistedPlan : [];
  let chosen: readonly PlanStep[] = per.length ? per : rep;
  if (rep.length && per.length) {
    const repResolved = rep.filter((s) => isTerminalPlanStatus(s.status)).length;
    const perResolved = per.filter((s) => isTerminalPlanStatus(s.status)).length;
    chosen = perResolved >= repResolved ? per : rep;
  }
  return hasActiveTurn ? chosen.map((s) => ({ ...s })) : finalizePlanSteps(chosen, 'end_turn');
}

export function renderPlanBar(): void {
  const bar = $('rs-plan-bar');
  const chip = $('rs-plan-chip');
  const steps = state.planSteps || [];
  if (!steps.length) {
    if (bar) bar.hidden = true;
    if (chip) {
      chip.hidden = true;
      chip.textContent = '';
    }
    return;
  }
  const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
  const allResolved = steps.every((s) => isTerminalPlanStatus(s.status));
  const allDone = done === steps.length;
  const showBar = state.planVisibleOverride !== null
    ? state.planVisibleOverride
    : Boolean(state.isGenerating) && !allResolved;
  if (chip) {
    chip.hidden = false;
    chip.className = `rs-plan-chip rs-mono${allDone ? ' done' : ''}${showBar ? ' active' : ''}`;
    chip.innerHTML = `${
      allDone ? lucideSvg('check', 12) : ''
    }<span>Plan ${done}/${steps.length}</span>`;
    chip.title = showBar ? 'Hide plan card' : 'Show plan card';
    chip.onclick = () => {
      state.planVisibleOverride = !showBar;
      renderPlanBar();
    };
  }
  if (!bar) return;
  bar.hidden = !showBar;
  if (!showBar) return;
  const parts = ensurePlanBarStructure(bar);
  if (!parts) return;
  const { chev, count, summary, fill, stepsEl } = parts;
  const active = steps.find((s) => isActivePlanStatus(s.status)) ||
    steps.find((s) => !isTerminalPlanStatus(s.status));
  const accent = allDone ? 'var(--rs-ok-text)' : 'var(--rs-accent)';
  const chevHtml = lucideSvg(state.planExpanded ? 'chevronDown' : 'chevronRight', 14);
  if (chev && chev.innerHTML !== chevHtml) chev.innerHTML = chevHtml;
  if (count) {
    const countText = `Plan ${done}/${steps.length}`;
    if (count.textContent !== countText) count.textContent = countText;
    count.style.color = accent;
  }
  if (summary) {
    const summaryText = active
      ? `· ${planStepLabel(active)}`
      : (allDone ? '· All steps complete' : '· Plan finished');
    if (summary.textContent !== summaryText) summary.textContent = summaryText;
    summary.className = active ? 'rs-plan-summary rs-muted' : 'rs-plan-summary';
    summary.style.color = active ? '' : (allDone ? 'var(--rs-ok-text)' : 'var(--rs-muted)');
    summary.style.fontWeight = active ? '' : '500';
  }
  if (fill) {
    fill.style.width = `${Math.round((done / steps.length) * 100)}%`;
    fill.style.background = accent;
  }
  if (stepsEl) {
    stepsEl.hidden = !state.planExpanded;
    if (state.planExpanded) {
      const stepsHtml = steps.map(renderPlanStepRow).join('');
      if (stepsEl.innerHTML !== stepsHtml) stepsEl.innerHTML = stepsHtml;
    }
  }
}

export function applyPlanSteps(nextSteps: readonly PlanStep[]): void {
  const prevIncomplete = (state.planSteps || []).some((s) => !isTerminalPlanStatus(s.status));
  const nextIncomplete = nextSteps.some((s) => !isTerminalPlanStatus(s.status));
  state.planSteps = nextSteps.slice();
  if (nextIncomplete !== prevIncomplete) state.planVisibleOverride = null;
  renderPlanBar();
}

export function updateAgentChipActivity(): void {
  const wrap = $('rs-agent-chips');
  if (!wrap) return;
  const busyAgents = new Set<string>();
  for (const t of state.activeTurns.values()) if (t && t.agent_id) busyAgents.add(t.agent_id);
  wrap.querySelectorAll<HTMLButtonElement>('button[data-agent-id]').forEach((btn) => {
    const aid = btn.dataset.agentId ?? '';
    const busy = Boolean(aid) && busyAgents.has(aid);
    let dot = btn.querySelector<HTMLElement>('.rs-chip-live-dot');
    if (busy && !dot) {
      dot = document.createElement('span');
      dot.className = 'rs-chip-live-dot';
      dot.title = 'Agent is working in background';
      btn.appendChild(dot);
    } else if (!busy && dot) {
      dot.remove();
    }
  });
}

function makeTurn(
  sid: string,
  label?: string | null,
  agentId?: string | null,
  startedAt?: number,
): ActiveTurnInfo {
  return {
    agent_id: agentId || state.activeAgentId || '',
    session_id: sid,
    label: label || 'Working…',
    started_at: startedAt || Math.floor(Date.now() / 1000),
  };
}

export function scheduleActiveTurnsPoll(): void {
  const open = state.ws && state.ws.readyState === WebSocket.OPEN;
  if (
    !open || (!state.activeTurns.size && !state.localPromptSessions.size && !state.isGenerating)
  ) {
    return clearActiveTurnsTimer();
  }
  if (state.activeTurnsTimer !== null) return;
  state.activeTurnsTimer = setTimeout(() => {
    state.activeTurnsTimer = null;
    void syncActiveTurns();
  }, 4000);
}

function notifyTurnsChanged(): void {
  updateAgentChipActivity();
  if (!state.isReplaying) appHooks.renderSessions();
  appHooks.syncTabStatus();
}

export function setSessionActiveTurn(
  sid: string | null | undefined,
  label?: string | null,
  agentId?: string | null,
): void {
  if (!sid) return;
  const prev = state.activeTurns.get(sid);
  const next = makeTurn(sid, label || prev?.label, agentId || prev?.agent_id, prev?.started_at);
  state.clearedActiveTurnsAt.delete(sid);
  if (!prev || prev.label !== next.label || prev.agent_id !== next.agent_id) {
    ss.dispatchSessionAction({ type: 'active_turns_changed' });
    state.activeTurns.set(sid, next);
    notifyTurnsChanged();
  }
  scheduleActiveTurnsPoll();
}

export function clearSessionActiveTurn(
  sid: string | null | undefined,
  token: number | null = null,
): void {
  if (!sid) return;
  const localTok = state.localPromptSessions.get(sid);
  if (token != null && localTok !== undefined && localTok !== token) return;
  const nextRev = ss.dispatchSessionAction({ type: 'active_turns_changed' }).activeTurnsRev;
  state.activeTurns.delete(sid);
  if (token == null || localTok === token) state.localPromptSessions.delete(sid);
  state.clearedActiveTurnsAt.set(sid, nextRev);
  notifyTurnsChanged();
  scheduleActiveTurnsPoll();
}

export function syncActiveTurns(): Promise<void> {
  const ws = state.ws;
  if (!ws || ws.readyState !== WebSocket.OPEN) return Promise.resolve(clearActiveTurnsTimer());
  const reqRev = ss.dispatchSessionAction({ type: 'active_turns_changed' }).activeTurnsRev;
  return ss.sessionEffects.runLatest(ss.EFFECT_SLOTS.ACTIVE_TURNS, async (ctx) => {
    try {
      const turns = await apiGet<ActiveTurnInfo[]>('/api/active-turns', { signal: ctx.signal });
      if (
        !ctx.isCurrent() || reqRev !== ss.getSessionStoreState().activeTurnsRev ||
        state.ws !== ws || ws.readyState !== WebSocket.OPEN || !Array.isArray(turns)
      ) return;
      const nextMap = new Map<string, ActiveTurnInfo>();
      for (const t of turns) if (t && t.session_id) nextMap.set(t.session_id, t);
      for (const sid of state.localPromptSessions.keys()) {
        if (!nextMap.has(sid)) nextMap.set(sid, state.activeTurns.get(sid) || makeTurn(sid));
      }
      const firstSync = !ss.getSessionStoreState().activeTurnsSynced;
      state.activeTurns = nextMap;
      ss.dispatchSessionAction({ type: 'active_turns_synced' });
      for (const sid of nextMap.keys()) state.clearedActiveTurnsAt.delete(sid);
      const sig = Array.from(nextMap.values())
        .map((t) => `${t.agent_id || ''}:${t.session_id}:${t.label || ''}`).sort().join('|');
      updateAgentChipActivity();
      if (sig !== state.lastActiveTurnsSig || firstSync) {
        state.lastActiveTurnsSig = sig;
        if (!state.isReplaying) appHooks.renderSessions();
      }
      const curSid = state.sessionId;
      if (curSid && !state.isReplaying) {
        const wasGen = state.isGenerating;
        const match = nextMap.get(curSid);
        const hasPendingInput = Boolean(
          state.pendingPermissions.get(curSid)?.length ||
            state.pendingElicitations.get(curSid)?.length,
        );
        if (match) {
          appHooks.setLiveActivity(match.label || 'Working…');
          if (!wasGen && !state.localPromptSessions.has(curSid)) {
            void appHooks.refreshCurrentSessionSnapshotSilently();
          }
        } else if (!state.localPromptSessions.has(curSid) && !hasPendingInput) {
          appHooks.setLiveActivity(null);
          if (wasGen) {
            void appHooks.refreshCurrentSessionSnapshotSilently();
            notifyTurnReady(curSid, 'end_turn');
            void appHooks.drainPromptQueue(curSid);
          }
        }
      }
      appHooks.syncTabStatus();
      scheduleActiveTurnsPoll();
    } catch {
      const wsOpen = state.ws === ws && ws.readyState === WebSocket.OPEN;
      if (ctx.isCurrent() && wsOpen) scheduleActiveTurnsPoll();
    }
  });
}

const MAX_DRAFTS = 20;

export function saveDraft(sessionId: string, draft: SessionDraft): void {
  if (!sessionId) return;
  if (!draft.text.trim() && !draft.images.length && !draft.files.length) {
    state.drafts.delete(sessionId);
    return;
  }
  const agentId = draft.agentId !== undefined ? draft.agentId : state.activeAgentId;
  state.drafts.delete(sessionId);
  state.drafts.set(sessionId, { ...draft, agentId });
  while (state.drafts.size > MAX_DRAFTS) {
    const oldest = state.drafts.keys().next().value;
    if (oldest === undefined) break;
    state.drafts.delete(oldest);
  }
}

export function saveCurrentDraft(): void {
  if (!state.sessionId) return;
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  const text = inp ? inp.value : '';
  const images = state.pendingImages.slice();
  const files = state.pendingFiles.slice();
  saveDraft(state.sessionId, { text, images, files, agentId: state.activeAgentId });
}

export function restoreDraft(sessionId: string | null | undefined): void {
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  const raw = (sessionId && state.drafts.get(sessionId)) || null;
  const draft = raw &&
      (raw.agentId == null || !state.activeAgentId || raw.agentId === state.activeAgentId)
    ? raw
    : null;
  if (inp) inp.value = draft ? draft.text : '';
  state.pendingImages = draft ? draft.images.slice() : [];
  state.pendingFiles = draft && Array.isArray(draft.files) ? draft.files.slice() : [];
  appHooks.renderPendingAttachments();
  appHooks.renderSlashPopup();
  appHooks.renderPromptQueue();
  appHooks.syncComposerActionButton();
}

export function finishTurnForSession(sid: string | null | undefined, stopReason?: string): void {
  // Active local dispatchPrompt() owns cleanup for `sid` (avoids stale turn_finished races).
  if (sid && state.localPromptSessions.has(sid)) return;
  const wasActive = Boolean(
    sid && (state.activeTurns.has(sid) || (sid === state.sessionId && state.isGenerating)),
  );
  if (sid) {
    cancelPendingInteractiveForSession(sid);
    clearSessionActiveTurn(sid);
  }
  if (sid && sid === state.sessionId) {
    appHooks.ttsFlush();
    if (state.planSteps.length) {
      state.planSteps = finalizePlanSteps(state.planSteps, stopReason || 'end_turn');
    }
    appHooks.setLiveActivity(null);
    renderPlanBar();
    void appHooks.refreshCurrentSessionSnapshotSilently();
  }
  if (wasActive && sid) notifyTurnReady(sid, stopReason);
  void syncActiveTurns();
  void appHooks.refreshSessions();
  void appHooks.refreshInspector();
}

export function saveSessionCache(): void {
  const sid = state.sessionId;
  if (!sid || !state.items.length || state.isReplaying) return;
  const el = $('rs-timeline');
  state.sessionCache.delete(sid);
  state.sessionCache.set(sid, {
    items: state.items.map((it) => ({ ...it })),
    planSteps: (state.planSteps || []).map((s) => ({ ...s })),
    configOptions: (state.configOptions || []).slice(),
    usage: state.usage ? { ...state.usage } : null,
    scrollTop: el ? el.scrollTop : 0,
    scrollAnchor: !state.isPinnedToBottom && el ? captureTimelineAnchor(el) : null,
    isPinnedToBottom: state.isPinnedToBottom,
    expandedDetails: Array.from(state.expandedDetails),
    expandedTopLevelDetails: Array.from(state.expandedTopLevelDetails),
  });
  while (state.sessionCache.size > 15) {
    const oldest = state.sessionCache.keys().next().value;
    if (oldest === undefined) break;
    state.sessionCache.delete(oldest);
  }
}

export function bindPlanEvents(): void {
  if (planEventsBound || typeof document === 'undefined') return;
  planEventsBound = true;
  document.addEventListener('visibilitychange', () => {
    if (document.hidden || !state.ws || state.ws.readyState !== WebSocket.OPEN) return;
    void syncActiveTurns();
    void appHooks.refreshSessions();
    if (state.sessionId && !state.isReplaying) {
      void appHooks.refreshCurrentSessionSnapshotSilently();
    }
  });
}

Object.assign(appHooks, {
  renderPlanBar,
  updateJumpLatestBtn,
  updateAgentChipActivity,
  setSessionActiveTurn,
  syncActiveTurns,
  saveCurrentDraft,
  restoreDraft,
  saveSessionCache,
});
