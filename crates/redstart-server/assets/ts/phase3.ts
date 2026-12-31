/** Agent authentication UI, subagent progress cards, and interactive snapshot hydration. */
import { rpcCall } from '@rs/api';
import { $, escapeHtml, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import {
  parseElicitationRequestFrame,
  removePendingElicitation,
  trackPendingElicitation,
} from '@rs/elicitation';
import {
  isInteractiveResolved,
  markInteractiveItemsResolvedForSession,
  markInteractiveResolved,
  resumeWaitingActivityIfIdle,
} from '@rs/interactive_state';
import { dispatchSessionAction } from '@rs/session_store';
import { findMatchingSubagentToolIndex } from '@rs/snapshot_subagents';
import { appHooks, scheduleRenderTimeline, state } from '@rs/state';
import { clearSessionNeedsInput, notifyBrowserAttention, syncTabStatus } from '@rs/tab_status';
import { renderTimeline } from '@rs/timeline';
import { bindDetailsToggle, parseAskQuestionTool } from '@rs/tools';
import type {
  AuthMethodInfo,
  AuthRequiredTimelineItem,
  ElicitationTimelineItem,
  PendingInteractiveIdSnapshot,
  PermissionOption,
  PermissionTimelineItem,
  SubagentTimelineItem,
  TimelineItem,
} from '@rs/types';

type ReqId = string | number;
type OpenInteractive = ElicitationTimelineItem | PermissionTimelineItem;

const FLEX_ROW = 'display:flex;align-items:center;';
let authCardSeq = 1;

const asRec = (v: unknown): Record<string, unknown> | null => (isRecord(v) ? v : null);
const isReqId = (v: unknown): v is ReqId => typeof v === 'string' || typeof v === 'number';
const str = (v: unknown, fb = ''): string => (typeof v === 'string' && v ? v : fb);
const asText = (v: unknown): string => (v ? String(v) : '');
const targetTimeline = (): TimelineItem[] =>
  state.isReplaying && Array.isArray(state.replayBuffer) ? state.replayBuffer : state.items;
const monoPill = (text: string): string =>
  `<span class="rs-branch-pill rs-mono">${escapeHtml(text)}</span>`;
const setBtnsDisabled = (root: ParentNode, disabled: boolean): void =>
  root.querySelectorAll<HTMLButtonElement>('button').forEach((b) => {
    b.disabled = disabled;
  });

export function sanitizeAuthMethods(rawMethods: unknown): AuthMethodInfo[] {
  if (!Array.isArray(rawMethods)) return [];
  return rawMethods
    .filter((m): m is Record<string, unknown> => isRecord(m) && Boolean(str(m.id).trim()))
    .slice(0, 16)
    .map((m) => {
      const id = str(m.id).trim();
      return { id, name: str(m.name).trim() || id, description: str(m.description).trim() };
    });
}

export function applyAuthCapabilitiesFromInit(initResult: unknown): void {
  const init = asRec(initResult);
  const rsAuth = asRec(asRec(asRec(init?._meta)?.redstart)?.auth);
  const agentAuth = asRec(asRec(init?.agentCapabilities)?.auth);
  const raw = Array.isArray(rsAuth?.methods) ? rsAuth.methods : init?.authMethods;
  state.authCaps = {
    supportsLogout: Boolean(rsAuth?.supportsLogout || agentAuth?.logout),
    methods: sanitizeAuthMethods(raw),
  };
  renderPrefsAuthSection();
}

export function renderPrefsAuthSection(): void {
  const sec = $('rs-pref-auth-section');
  if (!sec) return;
  const caps = state.authCaps || { supportsLogout: false, methods: [] };
  sec.hidden = false;
  if (!caps.supportsLogout && !caps.methods.length) {
    sec.innerHTML =
      '<div class="rs-muted" style="padding:0.9rem 1rem;">The active agent does not advertise separate sign-in methods.</div>';
    return;
  }
  const methodsHtml = caps.methods.map((m) => {
    const desc = m.description
      ? `<span class="rs-muted" style="font-size:0.76rem;">${escapeHtml(m.description)}</span>`
      : '';
    return `<button type="button" class="rs-auth-method-row rs-auth-method-btn" data-method-id="${
      escapeHtml(m.id)
    }"><strong>${escapeHtml(m.name || m.id)}</strong>${desc}</button>`;
  }).join('');
  const logoutHtml = caps.supportsLogout
    ? `<button type="button" class="rs-sm-btn" id="rs-auth-logout-btn" style="display:inline-flex;align-items:center;gap:0.3rem;">${
      lucideSvg('logOut', 13)
    }<span>Sign Out</span></button>`
    : '';
  const rowHtml = methodsHtml ? `<div class="rs-auth-method-list">${methodsHtml}</div>` : '';
  sec.innerHTML = `<div class="rs-pref-row" style="padding-top:0.75rem;padding-bottom:0.75rem;">` +
    `<strong style="display:inline-flex;align-items:center;gap:0.4rem;">${
      lucideSvg('keyRound', 14)
    }<span>Agent Authentication</span></strong>${logoutHtml}</div>${rowHtml}` +
    `<div id="rs-auth-status-note" class="rs-muted" style="font-size:0.78rem;padding:0.55rem 1rem;" hidden></div>`;
  const noteEl = $('rs-auth-status-note');
  const setNote = (t: string): void => {
    if (!noteEl) return;
    noteEl.textContent = t;
    noteEl.hidden = !t;
  };
  const run = async (
    toggle: (d: boolean) => void,
    method: string,
    params: Record<string, unknown>,
    m: [string, string, string],
  ): Promise<void> => {
    toggle(true);
    setNote(m[0]);
    try {
      await rpcCall(method, params);
      setNote(m[1]);
    } catch (err) {
      setNote(`${m[2]}: ${getErrorMessage(err, String(err))}`);
    } finally {
      toggle(false);
    }
  };
  const logoutBtn = $<HTMLButtonElement>('rs-auth-logout-btn');
  if (logoutBtn) {
    const tgl = (d: boolean): void => {
      logoutBtn.disabled = d;
    };
    logoutBtn.onclick = () =>
      run(tgl, 'auth/logout', {}, [
        'Signing out…',
        'Signed out of agent session.',
        'Sign out failed',
      ]);
  }
  sec.querySelectorAll<HTMLButtonElement>('.rs-auth-method-btn').forEach((btn) => {
    btn.onclick = () => {
      const mid = btn.dataset.methodId;
      if (!mid) return;
      const m: [string, string, string] = [
        `Starting ${mid}…`,
        `Authenticated via ${mid}.`,
        'Authentication failed',
      ];
      void run((d) => setBtnsDisabled(sec, d), 'authenticate', { methodId: mid }, m);
    };
  });
}

export function handleSubagentUpdate(sid: string | null | undefined, u: unknown): void {
  if (!isRecord(u)) return;
  const rawSubId = u.subagentId || u.childSessionId || u.id;
  const subagentId = isReqId(rawSubId) ? String(rawSubId) : '';
  if (!subagentId) return;
  const role = asText(u.role || u.title || u.name);
  const agentType = asText(u.agentType || u.typeName);
  const summary = asText(u.summary || u.prompt);
  const model = asText(u.model);
  const status = asText(u.status);
  const rawTools = u.toolCount ?? u.stepCount;
  const count = rawTools != null && Number.isFinite(Number(rawTools))
    ? Math.max(0, Math.floor(Number(rawTools)))
    : null;
  const upsert = (list: TimelineItem[]): void => {
    const cur = list.find(
      (it): it is SubagentTimelineItem => it.type === 'subagent' && it.subagentId === subagentId,
    );
    if (cur) {
      if (role) cur.role = role;
      if (agentType) cur.agentType = agentType;
      if (model) cur.model = model;
      if (status) cur.status = status;
      if (summary) cur.summary = summary;
      if (count !== null) cur.toolCount = Math.max(cur.toolCount || 0, count);
      return;
    }
    const item: SubagentTimelineItem = {
      type: 'subagent',
      subagentId,
      role: role || 'Subagent',
      agentType,
      model,
      status: status || 'running',
      summary,
      toolCount: count ?? 0,
    };
    const toolIdx = findMatchingSubagentToolIndex(list, subagentId, item.role);
    if (toolIdx >= 0) list.splice(toolIdx, 1, item);
    else list.push(item);
  };
  if (!sid || sid === state.sessionId) {
    upsert(targetTimeline());
    scheduleRenderTimeline();
  } else {
    const bg = state.sessionCache.get(sid);
    if (bg) upsert(bg.items);
  }
}

export function buildSubagentCardNode(item: SubagentTimelineItem, idx = 0): HTMLElement {
  const d = document.createElement('details');
  d.className = 'rs-tool-card';
  const st = String(item.status || 'running').toLowerCase();
  const isDone = st === 'completed' || st === 'done';
  const isErr = st === 'failed' || st === 'error' || st === 'cancelled' || st === 'canceled';
  const color = isErr ? 'var(--rs-err-text)' : (isDone ? 'var(--rs-ok-text)' : 'var(--rs-accent)');
  const label = isErr
    ? (st.startsWith('cancel') ? 'Cancelled' : 'Failed')
    : (isDone ? 'Done' : 'Running…');
  const steps = item.toolCount > 0
    ? monoPill(`${item.toolCount} ${item.toolCount === 1 ? 'step' : 'steps'}`)
    : '';
  const pills = [item.agentType, item.model].filter(Boolean).map(monoPill).join(' ');
  const fallback = isDone
    ? 'Subagent finished.'
    : (isErr ? `Subagent stopped (${item.status || 'error'}).` : 'Working in child session…');
  const pillsRow = pills
    ? `<div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div>`
    : '';
  const bodyHtml = item.summary
    ? `<div class="rs-muted" style="white-space:pre-wrap;">${escapeHtml(item.summary)}</div>`
    : `<div class="rs-muted">${escapeHtml(fallback)}</div>`;
  d.innerHTML =
    `<summary style="${FLEX_ROW}gap:0.45rem;"><span style="color:var(--rs-accent);display:inline-flex;">${
      lucideSvg('bot', 14)
    }</span><strong style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
      escapeHtml(item.role || 'Subagent')
    }</strong>${steps}<span class="rs-mono" style="font-size:0.74rem;color:${color};">${label}</span></summary>` +
    `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.35rem;font-size:0.82rem;">${pillsRow}${bodyHtml}</div>`;
  bindDetailsToggle(d, `subagent:${item.subagentId || idx}`, true);
  return d;
}

export function handleAuthRequiredUpdate(u: unknown): void {
  const rec = asRec(u);
  const message = str(rec?.message, 'Authentication required for this agent.');
  const capMethods = state.authCaps?.methods ?? [];
  const capIds = new Set(capMethods.map((m) => m.id));
  const rawMethods = sanitizeAuthMethods(rec?.methods);
  const matched = rawMethods.length
    ? (capIds.size ? rawMethods.filter((m) => capIds.has(m.id)) : rawMethods)
    : capMethods;
  const methods = matched.length ? matched : capMethods;
  notifyBrowserAttention('Redstart · Authentication required', message, state.sessionId, {
    kind: 'attention',
  });
  const list = targetTimeline();
  const existing = list.find(
    (it): it is AuthRequiredTimelineItem => it.type === 'auth_required' && !it.resolved,
  );
  if (existing) {
    existing.message = message;
    existing.methods = methods;
  } else {
    list.push({
      type: 'auth_required',
      id: `auth-${Date.now()}-${authCardSeq++}`,
      message,
      methods,
      errorNote: '',
      resolved: null,
    });
  }
  scheduleRenderTimeline();
}

export function buildAuthRequiredCardNode(item: AuthRequiredTimelineItem): HTMLElement {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  div.innerHTML = `<div style="${FLEX_ROW}gap:0.45rem;color:var(--rs-accent);">${
    lucideSvg('keyRound', 15)
  }<strong>Authentication Required</strong></div><div>${escapeHtml(item.message)}</div>`;
  if (item.resolved) {
    div.innerHTML += `<div class="rs-muted">${escapeHtml(item.resolved)}</div>`;
    return div;
  }
  if (item.errorNote) {
    const errDiv = document.createElement('div');
    errDiv.style.cssText = 'color:var(--rs-err-text);font-size:0.8rem;';
    errDiv.textContent = item.errorNote;
    div.appendChild(errDiv);
  }
  const row = document.createElement('div');
  row.className = 'rs-chips';
  const resolve = (status: string): void => {
    item.resolved = status;
    clearSessionNeedsInput(state.sessionId);
    syncTabStatus();
    renderTimeline();
  };
  const addBtn = (cls: string, text: string, title: string, onclick: () => void): void => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = cls;
    b.textContent = text;
    if (title) b.title = title;
    b.onclick = onclick;
    row.appendChild(b);
  };
  for (const m of item.methods || []) {
    addBtn('rs-sm-btn', m.name || m.id, m.description || '', async () => {
      setBtnsDisabled(row, true);
      try {
        await rpcCall('authenticate', { methodId: m.id });
        item.errorNote = '';
        resolve(`Authenticated (${m.name || m.id})`);
      } catch (err) {
        item.errorNote = `Auth failed: ${getErrorMessage(err, String(err))}`;
        setBtnsDisabled(row, false);
        renderTimeline();
      }
    });
  }
  addBtn('outline secondary rs-sm-btn', 'Dismiss', '', () => resolve('Dismissed'));
  div.appendChild(row);
  return div;
}

function lastOpenMatch(arr: readonly TimelineItem[] | undefined): OpenInteractive | null {
  if (!Array.isArray(arr)) return null;
  for (let i = arr.length - 1; i >= 0; i -= 1) {
    const it = arr[i];
    if (it?.type === 'elicitation' && !it.resolved) return it;
    if (it?.type === 'permission' && !it.resolved && it.questions?.length) return it;
  }
  return null;
}

export function getActivePendingElicitation(): OpenInteractive | null {
  if (!state.sessionId) return null;
  return lastOpenMatch(state.items) ||
    lastOpenMatch(state.pendingElicitations.get(state.sessionId)) ||
    lastOpenMatch(state.pendingPermissions.get(state.sessionId));
}

function parseSnapshotPerm(
  sid: string,
  msg: Record<string, unknown> & { id: ReqId },
): PermissionTimelineItem {
  const params = asRec(msg.params);
  const tc = asRec(params?.toolCall);
  const qwenQs = asRec(tc?._meta)?.qwenQuestions;
  const rawInQs = asRec(tc?.rawInput)?.questions;
  const rawQs = Array.isArray(qwenQs) ? qwenQs : (Array.isArray(rawInQs) ? rawInQs : []);
  const options: PermissionOption[] = (Array.isArray(params?.options) ? params.options : [])
    .filter(isRecord)
    .map((o) => {
      const optionId = isReqId(o.optionId) ? String(o.optionId) : '';
      const name = str(o.name, optionId);
      return typeof o.kind === 'string' ? { optionId, name, kind: o.kind } : { optionId, name };
    });
  return {
    type: 'permission',
    sessionId: sid,
    requestId: msg.id,
    title: str(tc?.title, 'Approve tool?'),
    options,
    questions: parseAskQuestionTool('ask_question', { questions: rawQs }) ?? [],
  };
}

function pruneMap<T extends { requestId: ReqId }>(
  map: Map<string, T[]>,
  sid: string,
  liveIds: ReadonlySet<ReqId>,
  preIds: ReadonlySet<ReqId> | undefined,
  outPruned: Set<ReqId>,
): void {
  const prev = map.get(sid);
  if (!Array.isArray(prev)) return;
  const kept = prev.filter((x) => {
    if (liveIds.has(x.requestId) || (preIds != null && !preIds.has(x.requestId))) return true;
    outPruned.add(x.requestId);
    return false;
  });
  if (kept.length) map.set(sid, kept);
  else map.delete(sid);
}

export function hydratePendingInteractiveFromSnapshot(
  sid: string,
  snapshot: unknown,
  preFetchIds?: PendingInteractiveIdSnapshot | null,
): PendingInteractiveIdSnapshot {
  const pruned: PendingInteractiveIdSnapshot = { perms: new Set(), elicits: new Set() };
  if (!sid || !isRecord(snapshot)) return pruned;
  const liveElicits = new Set<ReqId>();
  const rawElicits = Array.isArray(snapshot.pending_elicitations)
    ? snapshot.pending_elicitations
    : [];
  for (const raw of rawElicits) {
    const item = parseElicitationRequestFrame(raw, sid);
    if (
      !item || isInteractiveResolved(sid, 'e', item.requestId) ||
      (item.elicitationId && isInteractiveResolved(sid, 'eid', item.elicitationId))
    ) continue;
    liveElicits.add(item.requestId);
    trackPendingElicitation(sid, item);
  }
  pruneMap(state.pendingElicitations, sid, liveElicits, preFetchIds?.elicits, pruned.elicits);
  const rawPerms = Array.isArray(snapshot.pending_permissions) ? snapshot.pending_permissions : [];
  const snapPerms = rawPerms.filter((m): m is Record<string, unknown> & { id: ReqId } =>
    isRecord(m) && isReqId(m.id) && !isInteractiveResolved(sid, 'p', m.id)
  );
  const livePerms = new Set<ReqId>(snapPerms.map((m) => m.id));
  pruneMap(state.pendingPermissions, sid, livePerms, preFetchIds?.perms, pruned.perms);
  if (snapPerms.length) {
    const list = state.pendingPermissions.get(sid) ?? [];
    for (const msg of snapPerms) {
      if (!list.some((p) => p.requestId === msg.id)) list.push(parseSnapshotPerm(sid, msg));
    }
    if (list.length) state.pendingPermissions.set(sid, list);
  }
  if (
    (pruned.perms.size || pruned.elicits.size) &&
    !(state.pendingPermissions.get(sid)?.length || state.pendingElicitations.get(sid)?.length)
  ) clearSessionNeedsInput(sid);
  return pruned;
}

export function handleInteractiveResolvedUpdate(sid: string | null | undefined, u: unknown): void {
  if (!isRecord(u)) return;
  const reqId = isReqId(u.requestId) ? u.requestId : null;
  const eid = str(u.elicitationId) || null;
  const isPerm = u.kind === 'permission';
  const matches = (it: TimelineItem): boolean =>
    isPerm
      ? (it.type === 'permission' && reqId != null && it.requestId === reqId)
      : (it.type === 'elicitation' &&
        (reqId != null ? it.requestId === reqId : Boolean(eid) && it.elicitationId === eid));
  if (sid) {
    markInteractiveResolved(sid, isPerm ? 'p' : 'e', reqId);
    if (!isPerm && eid) markInteractiveResolved(sid, 'eid', eid);
    if (!isPerm) {
      removePendingElicitation(
        sid,
        (e) => e.requestId === reqId || Boolean(eid && e.elicitationId === eid),
      );
    } else {
      const next = (state.pendingPermissions.get(sid) ?? []).filter((p) => p.requestId !== reqId);
      if (next.length) state.pendingPermissions.set(sid, next);
      else state.pendingPermissions.delete(sid);
    }
    if (
      !(state.pendingPermissions.get(sid)?.length || state.pendingElicitations.get(sid)?.length)
    ) {
      clearSessionNeedsInput(sid);
    }
  }
  if (!sid || sid === state.sessionId) dispatchSessionAction({ type: 'ws_live_event' });
  const changed = markInteractiveItemsResolvedForSession(sid, matches, 'Answered');
  resumeWaitingActivityIfIdle(sid);
  appHooks.syncComposerActionButton();
  syncTabStatus();
  if (changed) scheduleRenderTimeline();
}

appHooks.getActivePendingElicitation = getActivePendingElicitation;
appHooks.buildSubagentCardNode = buildSubagentCardNode;
appHooks.buildAuthRequiredCardNode = buildAuthRequiredCardNode;
