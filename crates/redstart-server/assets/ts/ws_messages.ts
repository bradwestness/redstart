/** WebSocket JSON-RPC message dispatcher and session/update timeline reducer. */
import { apiGet, formatRpcErrorMessage } from '@rs/api';
import { type CatalogSessionDelta, handleCatalogChangedPush } from '@rs/catalog_rev';
import { renderConfigOptions } from '@rs/config_popover';
import { $, isRecord } from '@rs/dom';
import * as elicitation from '@rs/elicitation';
import { unmarkInteractiveResolved } from '@rs/interactive_state';
import { renderSlashPopup } from '@rs/mentions';
import * as phase3 from '@rs/phase3';
import * as plan from '@rs/plan';
import * as queue from '@rs/queue';
import { dispatchSessionAction } from '@rs/session_store';
import { refreshSessions, upsertLocalSession } from '@rs/sessions';
import {
  appHooks,
  applyCurrentModeUpdate,
  normalizeConfigOption,
  scheduleRenderTimeline,
  state,
} from '@rs/state';
import { getSessionDisplayTitle, notifyBrowserAttention, syncTabStatus } from '@rs/tab_status';
import { setLiveActivity, tryFeedStreamingAgentChunk } from '@rs/timeline';
import { recordLiveTurnTelemetry } from '@rs/turn_telemetry';
import { applyUserChunkToTimeline } from '@rs/user_attachments';
import { extractToolDetail, isAskQuestionTitle, parseAskQuestionTool } from '@rs/tools';
import type {
  ConfigOption,
  PermissionOption,
  PermissionTimelineItem,
  PlanStep,
  SessionCacheEntry,
  TimelineItem,
  ToolTimelineItem,
  ToolUiCard,
} from '@rs/types';
import { applyUsageFromResult, applyUsageUpdate } from '@rs/usage';

export interface ToolUpdatePayload {
  detail: string;
  rawObj: Record<string, unknown> | null;
  uiCard: ToolUiCard | null;
  planFromTool: PlanStep[] | null;
  hideChecklist: boolean;
}

const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const isToolUiCard = (v: unknown): v is ToolUiCard => isRecord(v);
const isReqId = (v: unknown): v is string | number =>
  typeof v === 'string' || typeof v === 'number';
const activeItems = (): TimelineItem[] =>
  state.isReplaying && Array.isArray(state.replayBuffer) ? state.replayBuffer : state.items;
const toolActivityLabel = (status: string, titleHint: string): string => {
  const st = (status || 'in_progress').toLowerCase();
  return st === 'completed' || st === 'failed' || st === 'error'
    ? 'Working…'
    : `Running ${String(titleHint || 'tool').slice(0, 32)}…`;
};

function parsePermissionOptions(raw: unknown): PermissionOption[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter(isRecord).map((o) => {
    const optionId = isReqId(o.optionId) ? String(o.optionId) : '';
    const name = str(o.name) || optionId;
    return typeof o.kind === 'string' ? { optionId, name, kind: o.kind } : { optionId, name };
  });
}

function appendAgentChunk(
  items: TimelineItem[],
  field: 'body' | 'thought',
  text: string,
  trackReplay: boolean,
): boolean {
  const last = items[items.length - 1];
  if (last && last.type === 'agent') {
    last[field] += text;
    if (trackReplay) (last[field === 'body' ? '_chunks' : '_thoughtChunks'] ??= []).push(text);
    return false;
  }
  const chunkProp = trackReplay
    ? (field === 'body' ? { _chunks: [text] } : { _thoughtChunks: [text] })
    : {};
  items.push({
    type: 'agent',
    thought: field === 'thought' ? text : '',
    body: field === 'body' ? text : '',
    ...chunkProp,
  });
  return true;
}

export function extractToolUpdatePayload(u: unknown): ToolUpdatePayload {
  const rec = isRecord(u) ? u : {};
  const detail = extractToolDetail(rec);
  const rawInput = isRecord(rec.rawInput) && Object.keys(rec.rawInput).length ? rec.rawInput : null;
  const rawOutput = isRecord(rec.rawOutput) && Object.keys(rec.rawOutput).length
    ? rec.rawOutput
    : null;
  const rawObj = rawInput ?? rawOutput;
  const rsMeta = isRecord(rec._meta) && isRecord(rec._meta.redstart) ? rec._meta.redstart : null;
  const uiCard = rsMeta && isToolUiCard(rsMeta.toolCard) ? rsMeta.toolCard : null;
  const planFromTool = uiCard?.cardType === 'checklist' && Array.isArray(uiCard.steps) &&
      uiCard.steps.length
    ? uiCard.steps.map((s) => {
      const content = String(s.content ?? '');
      return { title: content, content, status: String(s.status ?? '') };
    })
    : plan.extractPlanStepsFromObj(rawObj);
  const hideChecklist = Boolean(
    uiCard?.hideFromTimeline || plan.isChecklistToolTitle(str(rec.title)),
  );
  return { detail, rawObj, uiCard, planFromTool, hideChecklist };
}

function handleToolCallUpdate(
  kind: string,
  u: Record<string, unknown>,
  items: TimelineItem[] | null,
  bgCache: SessionCacheEntry | null,
  bgSid: string | null,
): void {
  const payload = extractToolUpdatePayload(u);
  const uStatus = str(u.status);
  const uTitle = str(u.title);
  const uKind = str(u.kind);
  const toolCallId = str(u.toolCallId);
  if (
    kind === 'tool_call_update' && !uStatus && !uTitle && !uKind && !payload.detail &&
    !payload.rawObj
  ) return;
  const existing = items?.find((i): i is ToolTimelineItem =>
    i.type === 'tool' && i.toolCallId === toolCallId
  );
  if (bgSid) {
    if (uStatus || uTitle) {
      plan.setSessionActiveTurn(
        bgSid,
        toolActivityLabel(uStatus, uTitle || existing?.title || 'tool'),
        state.activeAgentId,
      );
    }
    if (payload.planFromTool && bgCache) bgCache.planSteps = payload.planFromTool;
    if (payload.hideChecklist || payload.uiCard?.hideFromTimeline || !items) return;
  } else {
    if (payload.planFromTool) {
      if (state.isReplaying) state.replayPlanSteps = payload.planFromTool;
      else plan.applyPlanSteps(payload.planFromTool);
    }
    if (payload.hideChecklist || payload.uiCard?.hideFromTimeline) {
      if (!state.isReplaying && payload.planFromTool) setLiveActivity('Working…');
      return;
    }
  }
  if (!items || items.some((i) => i.type === 'subagent' && i.subagentId === toolCallId)) return;
  if (!bgSid && !state.isReplaying && (uStatus || uTitle)) {
    const label = toolActivityLabel(uStatus, uTitle || existing?.title || 'tool');
    setLiveActivity(label);
    if (state.sessionId) plan.setSessionActiveTurn(state.sessionId, label, state.activeAgentId);
  }
  if (existing) {
    if (uTitle) existing.title = uTitle;
    if (uKind) existing.kind = uKind;
    if (uStatus) existing.status = uStatus;
    if (payload.detail) existing.detail = payload.detail;
    if (payload.rawObj) existing.rawObj = payload.rawObj;
    if (payload.uiCard) existing.uiCard = payload.uiCard;
  } else {
    items.push({
      type: 'tool',
      toolCallId,
      title: uTitle || 'Tool call',
      kind: uKind,
      status: uStatus || 'in_progress',
      detail: payload.detail,
      rawObj: payload.rawObj,
      uiCard: payload.uiCard,
    });
    if (!bgSid) plan.noteUnseenUpdate();
  }
  if (!bgSid) scheduleRenderTimeline();
}

function handleRpcResponse(msg: Record<string, unknown>): void {
  const pending = typeof msg.id === 'number' ? state.pendingRpc.get(msg.id) : undefined;
  if (pending && typeof msg.id === 'number') {
    state.pendingRpc.delete(msg.id);
    if (!pending.sessionId || pending.sessionId === state.sessionId) {
      applyUsageFromResult(msg.result);
    }
    if (msg.error) pending.reject(new Error(formatRpcErrorMessage(msg.error)));
    else pending.resolve(msg.result);
    return;
  }
  if (!isRecord(msg.result)) return;
  const res = msg.result;
  const explicitSid = str(res.sessionId) || null;
  const matchesCurrent = Boolean(
    state.sessionId && (explicitSid === state.sessionId ||
      (!explicitSid && !state.localPromptSessions.has(state.sessionId) &&
        state.activeTurns.size === 1 && state.activeTurns.has(state.sessionId))),
  );
  if (matchesCurrent) applyUsageFromResult(res);
  const stopReason = str(res.stopReason);
  if (stopReason && stopReason !== 'queued' && stopReason !== 'steered') {
    if (explicitSid) plan.finishTurnForSession(explicitSid, stopReason);
    else if (matchesCurrent) plan.finishTurnForSession(state.sessionId, stopReason);
    else {
      void plan.syncActiveTurns();
      void refreshSessions();
      void appHooks.refreshInspector();
    }
  }
}

function handlePhoneAction(params: Record<string, unknown>): void {
  const action = str(params.action);
  if (action === 'attention_changed') {
    appHooks.refreshAttentionInbox();
    return;
  }
  if (action === 'notify') {
    notifyBrowserAttention(
      str(params.title) || 'Redstart',
      str(params.body),
      str(params.sessionId) || null,
      { agentId: str(params.agentId) || null },
    );
    void refreshSessions();
    appHooks.refreshAttentionInbox();
    if ($<HTMLDialogElement>('rs-schedules-dialog')?.open) appHooks.refreshSchedules();
  } else if (action === 'turn_finished') {
    const finishedSid = str(params.sessionId) || null;
    plan.finishTurnForSession(finishedSid, str(params.stopReason) || undefined);
    appHooks.handleAttentionTurnFinished(finishedSid);
  } else if (action === 'turn_telemetry') {
    recordLiveTurnTelemetry(str(params.sessionId) || null, params.telemetry);
  } else if (action === 'active_turns_changed') {
    void plan.syncActiveTurns();
    appHooks.refreshAttentionInbox();
    const targetSid = str(params.sessionId) || null;
    if (targetSid && targetSid === state.sessionId && !state.localPromptSessions.has(targetSid)) {
      void appHooks.refreshCurrentSessionSnapshotSilently();
    }
  } else if (action === 'refresh_sessions') {
    void refreshSessions();
    void plan.syncActiveTurns();
    appHooks.refreshAttentionInbox();
  } else if (action === 'session_catalog_changed') {
    handleCatalogChangedPush(params, {
      activeAgentId: state.activeAgentId,
      upsertLocalSession,
      patchLocalMeta: (delta: CatalogSessionDelta) => {
        const prev = state.meta[delta.session_id];
        state.meta[delta.session_id] = {
          session_id: delta.session_id,
          pinned: delta.pinned ?? prev?.pinned ?? false,
          archived: delta.archived ?? prev?.archived ?? false,
          title: delta.title !== undefined ? delta.title : (prev?.title ?? null),
          cwd: delta.cwd !== undefined ? delta.cwd : (prev?.cwd ?? null),
          updated_at: delta.updated_at ?? prev?.updated_at ?? 0,
        };
        appHooks.renderSessions();
      },
      refreshSessions: (forceUnified) => void refreshSessions(forceUnified),
      syncActiveTurns: () => void plan.syncActiveTurns(),
      refreshAttentionInbox: () => appHooks.refreshAttentionInbox(),
    });
  } else if (action === 'refresh_schedules') {
    if ($<HTMLDialogElement>('rs-schedules-dialog')?.open) appHooks.refreshSchedules();
  } else if (action === 'refresh_queue') {
    const targetSid = str(params.sessionId) || state.sessionId;
    if (targetSid && targetSid === state.sessionId) void queue.fetchSessionQueue(targetSid);
    else if (targetSid) state.promptQueues.delete(targetSid);
  } else if (action === 'queued_dispatched') {
    const targetSid = str(params.sessionId) || null;
    if (!targetSid || targetSid === state.sessionId) {
      dispatchSessionAction({ type: 'ws_live_event' });
    }
    queue.handleQueuedDispatchedAction(params);
  } else if (action === 'steer_failed') {
    queue.handleSteerFailedAction(params);
  } else if (action === 'refresh_state') {
    apiGet('/api/state')
      .then((st) => {
        if (isRecord(st) && typeof st.busy_send_mode === 'string' && st.busy_send_mode) {
          appHooks.applyBusySendModeFromServer(st.busy_send_mode);
        }
      })
      .catch(() => {});
  } else {
    appHooks.handlePhoneBridgeAction(params);
  }
}

function handlePermissionRequest(msg: Record<string, unknown>): void {
  if (!isReqId(msg.id)) return;
  const params = isRecord(msg.params) ? msg.params : null;
  const tc = params && isRecord(params.toolCall) ? params.toolCall : null;
  const tcMeta = tc && isRecord(tc._meta) ? tc._meta : null;
  const tcRawIn = tc && isRecord(tc.rawInput) ? tc.rawInput : null;
  const rawQs = (tcMeta && Array.isArray(tcMeta.qwenQuestions) && tcMeta.qwenQuestions) ||
    (tcRawIn && Array.isArray(tcRawIn.questions) && tcRawIn.questions) || [];
  const permTitle = str(tc?.title) || 'Approve tool?';
  const permSid = str(params?.sessionId) || state.sessionId;
  if (permSid) unmarkInteractiveResolved(permSid, 'p', msg.id);
  let permItem: PermissionTimelineItem = {
    type: 'permission',
    sessionId: permSid,
    requestId: msg.id,
    title: permTitle,
    options: parsePermissionOptions(params?.options),
    questions: parseAskQuestionTool('ask_question', { questions: rawQs }) ?? [],
  };
  if (permSid) {
    const list = state.pendingPermissions.get(permSid) ?? [];
    const existing = list.find((p) => !p.resolved && p.requestId === permItem.requestId);
    if (existing) permItem = existing;
    else {
      list.push(permItem);
      state.pendingPermissions.set(permSid, list);
    }
    plan.setSessionActiveTurn(permSid, 'Waiting for input…', state.activeAgentId);
  }
  const sessionTitle = getSessionDisplayTitle(permSid);
  notifyBrowserAttention(
    sessionTitle ? `Action needed · ${sessionTitle}` : 'Redstart · Needs your input',
    permTitle,
    permSid,
    { kind: 'attention' },
  );
  if (!permSid || permSid === state.sessionId) {
    dispatchSessionAction({ type: 'ws_live_event' });
    const targetItems = activeItems();
    if (
      !targetItems.some((i) =>
        i.type === 'permission' && !i.resolved && i.requestId === permItem.requestId
      )
    ) targetItems.push(permItem);
    if (!state.isReplaying) setLiveActivity('Waiting for input…');
    appHooks.syncComposerActionButton();
    scheduleRenderTimeline();
  }
}

function handleSessionUpdate(sid: string, u: Record<string, unknown>): void {
  const kind = str(u.sessionUpdate);
  const uTitle = str(u.title);
  const uStatus = str(u.status);
  if (
    (kind === 'tool_call' || kind === 'tool_call_update') && isAskQuestionTitle(uTitle) &&
    (!uStatus || uStatus === 'in_progress' || uStatus === 'pending')
  ) {
    const rawIn = isRecord(u.rawInput) ? u.rawInput : null;
    const firstQ = rawIn && Array.isArray(rawIn.questions) ? rawIn.questions[0] : null;
    const qPreview = isRecord(firstQ) && typeof firstQ.question === 'string' && firstQ.question
      ? firstQ.question
      : 'Agent asked a question.';
    const qSid = sid || state.sessionId;
    const qTitle = getSessionDisplayTitle(qSid);
    notifyBrowserAttention(
      qTitle ? `Action needed · ${qTitle}` : 'Redstart · Needs your answer',
      qPreview,
      qSid,
      { kind: 'attention' },
    );
  }
  if (kind === '_redstart_queue_update' && Array.isArray(u.items)) {
    return elicitation.applyPushQueueUpdate(sid, u.items);
  }
  if (
    kind === '_redstart_compaction_update' || kind === 'session_compaction' || kind === 'compaction'
  ) return elicitation.handleCompactionUpdate(sid, u);
  if (kind === '_redstart_subagent_update' || kind === 'subagent_update') {
    return phase3.handleSubagentUpdate(sid, u);
  }
  if (kind === '_redstart_auth_required') return phase3.handleAuthRequiredUpdate(u);
  if (kind === '_redstart_interactive_resolved') {
    return phase3.handleInteractiveResolvedUpdate(sid, u);
  }
  if (kind === 'session_info_update' && uTitle) {
    if (!state.sessionId || sid === state.sessionId) {
      const titleEl = $('rs-session-title');
      if (titleEl) titleEl.textContent = uTitle;
    }
    if (!state.isReplaying) upsertLocalSession(sid, { title: uTitle }, false);
    else {
      const found = state.sessions.find((s) => s.sessionId === sid);
      if (found) found.title = uTitle;
    }
    return syncTabStatus();
  }
  const isBg = Boolean(sid && sid !== state.sessionId);
  if (sid && (state.loadingSessions.get(sid) || 0) > 0 && (isBg || !state.isReplaying)) return;
  const bgCache = isBg ? (state.sessionCache.get(sid) ?? null) : null;
  const items = isBg ? (bgCache?.items ?? null) : activeItems();
  const contentText = isRecord(u.content) ? str(u.content.text) : '';
  if (!isBg) dispatchSessionAction({ type: 'ws_live_event' });
  if (kind === 'user_message_chunk' && items) {
    const res = applyUserChunkToTimeline(items, u.content, true);
    if (res === 'ignored') return;
    if (bgCache) bgCache.planSteps = [];
    else if (res === 'appended') {
      if (state.isReplaying) state.replayPlanSteps = null;
      else {
        state.planSteps = [];
        state.planVisibleOverride = null;
        plan.renderPlanBar();
      }
      plan.noteUnseenUpdate();
    }
    if (!isBg) scheduleRenderTimeline();
  } else if (kind === 'agent_message_chunk' || kind === 'agent_thought_chunk') {
    const isMsg = kind === 'agent_message_chunk';
    if (isMsg && !isBg && isRecord(u._meta) && isRecord(u._meta.usage)) {
      applyUsageUpdate({ ...u._meta.usage, _meta: u._meta });
    }
    if (!contentText) return;
    const activity = isMsg ? 'Responding…' : 'Thinking…';
    if (isBg) plan.setSessionActiveTurn(sid, activity, state.activeAgentId);
    else if (!state.isReplaying) {
      setLiveActivity(activity);
      if (state.sessionId) {
        plan.setSessionActiveTurn(state.sessionId, activity, state.activeAgentId);
      }
      if (isMsg) appHooks.ttsFeedDelta(contentText);
    }
    if (
      items &&
      appendAgentChunk(
        items,
        isMsg ? 'body' : 'thought',
        contentText,
        !isBg && state.isReplaying,
      ) && !isBg
    ) {
      plan.noteUnseenUpdate();
    }
    if (!isBg && !(isMsg && tryFeedStreamingAgentChunk())) scheduleRenderTimeline();
  } else if (kind === 'plan' && Array.isArray(u.entries)) {
    const parsedPlan = plan.extractPlanStepsFromObj({ entries: u.entries });
    if (!parsedPlan) return;
    if (bgCache) bgCache.planSteps = parsedPlan;
    else if (!isBg) {
      if (state.isReplaying) state.replayPlanSteps = parsedPlan;
      else plan.applyPlanSteps(parsedPlan);
    }
  } else if (kind === 'tool_call' || kind === 'tool_call_update') {
    handleToolCallUpdate(kind, u, items, bgCache, isBg ? sid : null);
  } else if (!isBg && kind === 'usage_update') {
    applyUsageUpdate(u);
  } else if (!isBg && kind === 'config_option_update' && Array.isArray(u.configOptions)) {
    const normalizedCfg = u.configOptions
      .map(normalizeConfigOption)
      .filter((o): o is ConfigOption => o !== null);
    if (state.isReplaying) state.replayConfigOptions = normalizedCfg;
    else {
      state.configOptions = normalizedCfg;
      renderConfigOptions();
    }
  } else if (!isBg && kind === 'current_mode_update' && (u.currentModeId || u.modeId)) {
    applyCurrentModeUpdate(u.currentModeId || u.modeId);
  } else if (!isBg && kind === 'available_commands_update' && Array.isArray(u.availableCommands)) {
    state.slashCommands = u.availableCommands.filter(isRecord).map((c) => {
      const rawName = String(c.name || '');
      return {
        name: rawName.startsWith('/') ? rawName : `/${rawName}`,
        description: str(c.description),
      };
    }).filter((c) => c.name.length > 1);
    renderSlashPopup();
  }
}

export function handleWsMessage(raw: unknown): void {
  if (typeof raw !== 'string') return;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return;
  }
  if (!isRecord(parsed)) return;
  if (parsed.method === undefined && parsed.id != null) return handleRpcResponse(parsed);
  if (parsed.method === 'account/rateLimits/updated' && isRecord(parsed.params)) {
    const rl = isRecord(parsed.params.rateLimits) ? parsed.params.rateLimits : null;
    return applyUsageUpdate({ _rateLimit: (rl && (rl.primary || rl)) || parsed.params });
  }
  if (parsed.method === 'redstart/phone_action' && isRecord(parsed.params)) {
    return handlePhoneAction(parsed.params);
  }
  if (elicitation.handleElicitationMessage(parsed)) return;
  if (parsed.method === 'session/request_permission') return handlePermissionRequest(parsed);
  if (parsed.method === 'session/update' && isRecord(parsed.params)) {
    handleSessionUpdate(
      str(parsed.params.sessionId),
      isRecord(parsed.params.update) ? parsed.params.update : {},
    );
  }
}
