/** Snapshot-to-timeline conversion, KMP streaming overlap merging, and silent snapshot gating. */
import { isRecord } from '@rs/dom';
import { hasDroppedUnresolvedInteractive } from '@rs/interactive_state';
import { hasSharedOrEmbeddedMedia } from '@rs/shared_media';
import { extractPlanStepsFromObj, isChecklistToolTitle } from '@rs/plan';
import type {
  AgentTimelineItem,
  DividerTimelineItem,
  SubagentTimelineItem,
  TimelineItem,
  ToolTimelineItem,
  ToolUiCard,
  UserAttachment,
  UserTimelineItem,
} from '@rs/types';
import {
  mergeUserAttachments,
  parseUserAttachments,
  sameUserTurnItem,
  stripAttachmentTrailers,
  userAttachmentsSignature,
} from '@rs/user_attachments';

export interface SnapshotEventRecord {
  kind?: string | null;
  id?: string | number | null;
  tool_call_id?: string | null;
  title?: string | null;
  tool_kind?: string | null;
  status?: string | null;
  detail?: string | null;
  body?: string | null;
  thought?: string | null;
  raw_json?: string | null;
  ui_card?: ToolUiCard | null;
  attachments?: unknown;
}

export interface KmpMatchResult {
  matched: number;
  lps: Int32Array | null;
}

export interface AnchoredDivider {
  item: DividerTimelineItem;
  beforeCount: number;
}

export interface AnchoredEphemerals {
  dividers: AnchoredDivider[];
  others: TimelineItem[];
}

export const MIN_CHUNK_OVERLAP_CHARS = 3;
export const MIN_FALLBACK_OVERLAP_CHARS = 4;
export const MIN_CONTAINMENT_OVERLAP_CHARS = 24;
export const MAX_CHUNK_OVERLAP_WINDOW = 65536;
export const MAX_FALLBACK_OVERLAP_WINDOW = 8192;

export function snapshotItemToTimelineItem(
  ev: SnapshotEventRecord | null | undefined,
): TimelineItem | null {
  if (!ev || !ev.kind) return null;
  if (ev.kind === 'user') {
    const attachments: UserAttachment[] = parseUserAttachments(ev.attachments);
    return {
      type: 'user',
      body: ev.body || '',
      ...(attachments.length ? { attachments } : {}),
    };
  }
  if (ev.kind === 'agent') {
    return { type: 'agent', thought: ev.thought || '', body: ev.body || '' };
  }
  if (ev.kind === 'tool') {
    let rawObj: Record<string, unknown> | null = null;
    if (ev.raw_json) {
      try {
        const parsed: unknown = JSON.parse(ev.raw_json);
        if (isRecord(parsed)) rawObj = parsed;
      } catch {
        /* ignore malformed raw_json */
      }
    }
    const uiCard = ev.ui_card || null;
    if (
      (uiCard && uiCard.hideFromTimeline) ||
      (isChecklistToolTitle(ev.title) && extractPlanStepsFromObj(rawObj))
    ) {
      return null;
    }
    return {
      type: 'tool',
      toolCallId: ev.tool_call_id || (ev.id != null && ev.id !== '' ? String(ev.id) : ''),
      title: ev.title || 'Tool call',
      kind: ev.tool_kind || '',
      status: ev.status || 'completed',
      detail: ev.detail || ev.body || '',
      rawObj,
      uiCard,
    };
  }
  return null;
}

export function computeSuffixPrefixMatchKmp(
  base: string,
  delta: string,
  maxWindow: number,
): KmpMatchResult {
  const winLen = Math.min(base.length, delta.length, maxWindow);
  if (winLen <= 0) return { matched: 0, lps: null };
  const pat = delta.slice(0, winLen);
  const txt = base.slice(base.length - winLen);
  const lps = new Int32Array(winLen);
  for (let i = 1, len = 0; i < winLen; i += 1) {
    while (len > 0 && pat.charCodeAt(i) !== pat.charCodeAt(len)) len = lps[len - 1] ?? 0;
    if (pat.charCodeAt(i) === pat.charCodeAt(len)) len += 1;
    lps[i] = len;
  }
  let matched = 0;
  for (let i = 0; i < winLen; i += 1) {
    while (matched > 0 && txt.charCodeAt(i) !== pat.charCodeAt(matched)) {
      matched = lps[matched - 1] ?? 0;
    }
    if (txt.charCodeAt(i) === pat.charCodeAt(matched)) matched += 1;
  }
  return { matched, lps };
}

export function mergeStreamingTextOverlap(
  existing: string | null | undefined,
  incoming: string | null | undefined,
  chunks?: readonly string[] | null,
): string {
  const base = String(existing || '');
  const delta = String(incoming || '');
  if (!delta || !base) return base || delta;
  const hasChunks = Array.isArray(chunks) && chunks.length > 0;
  const minOverlap = hasChunks ? MIN_CHUNK_OVERLAP_CHARS : MIN_FALLBACK_OVERLAP_CHARS;
  if (delta.length >= minOverlap && base.endsWith(delta)) return base;
  if (base.length >= minOverlap && delta.startsWith(base)) return delta;
  if (hasChunks) {
    if (
      chunks.length >= 2 && delta.length >= MIN_CONTAINMENT_OVERLAP_CHARS && base.includes(delta)
    ) return base;
    const maxLen = Math.min(base.length, delta.length, MAX_CHUNK_OVERLAP_WINDOW);
    const boundaries = new Set<number>();
    let accLen = 0;
    for (let i = 0; i < chunks.length; i += 1) {
      accLen += String(chunks[i] || '').length;
      if (accLen > maxLen) break;
      if (accLen >= MIN_CHUNK_OVERLAP_CHARS) boundaries.add(accLen);
    }
    if (!boundaries.size) return base + delta;
    const { matched, lps } = computeSuffixPrefixMatchKmp(base, delta, maxLen);
    for (let k = lps ? matched : 0; lps && k >= MIN_CHUNK_OVERLAP_CHARS; k = lps[k - 1] ?? 0) {
      if (boundaries.has(k)) return base + delta.slice(k);
    }
    return base + delta;
  }
  const { matched } = computeSuffixPrefixMatchKmp(base, delta, MAX_FALLBACK_OVERLAP_WINDOW);
  return matched >= MIN_FALLBACK_OVERLAP_CHARS ? base + delta.slice(matched) : base + delta;
}

export function stripReplayChunkMeta(item: TimelineItem): TimelineItem {
  if (item.type === 'agent') {
    const copy: AgentTimelineItem = { ...item };
    delete copy._chunks;
    delete copy._thoughtChunks;
    return copy;
  }
  return { ...item };
}

export function findReplayToolAnchorIndex(
  out: readonly TimelineItem[],
  deltas: readonly TimelineItem[],
  startIdx: number,
): number {
  for (let j = startIdx + 1; j < deltas.length; j += 1) {
    const next = deltas[j];
    if (!next) continue;
    if (next.type === 'user') return -1;
    if (next.type === 'tool' && next.toolCallId) {
      const idx = out.findIndex((i) => i.type === 'tool' && i.toolCallId === next.toolCallId);
      if (idx >= 0) return idx;
    } else if (next.type === 'subagent' && next.subagentId) {
      const idx = out.findIndex((i) => i.type === 'subagent' && i.subagentId === next.subagentId);
      if (idx >= 0) return idx;
    }
  }
  return -1;
}

function agentTextOverlaps(base: string, delta: string, hasChunks: boolean): boolean {
  if (!base || !delta) return false;
  if (base === delta || base.startsWith(delta) || delta.startsWith(base) || base.endsWith(delta)) {
    return true;
  }
  const minOverlap = hasChunks ? MIN_CHUNK_OVERLAP_CHARS : MIN_FALLBACK_OVERLAP_CHARS;
  return computeSuffixPrefixMatchKmp(base, delta, MAX_FALLBACK_OVERLAP_WINDOW).matched >=
    minOverlap;
}

function agentItemsOverlap(base: AgentTimelineItem, delta: AgentTimelineItem): boolean {
  return agentTextOverlaps(base.body, delta.body, Boolean(delta._chunks?.length)) ||
    agentTextOverlaps(base.thought, delta.thought, Boolean(delta._thoughtChunks?.length));
}

function mergeAgentDeltaInPlace(target: AgentTimelineItem, delta: AgentTimelineItem): void {
  if (delta.thought) {
    target.thought = mergeStreamingTextOverlap(target.thought, delta.thought, delta._thoughtChunks);
  }
  if (delta.body) {
    target.body = mergeStreamingTextOverlap(target.body, delta.body, delta._chunks);
  }
}

function hasMatchingToolOrSubagent(tail: readonly TimelineItem[], id: string): boolean {
  return tail.some((o) =>
    (o.type === 'tool' && o.toolCallId === id) || (o.type === 'subagent' && o.subagentId === id)
  );
}

function isTurnBodyItem(item: TimelineItem): boolean {
  return item.type === 'agent' || item.type === 'tool' || item.type === 'subagent';
}

function findMatchingTailUserIndex(
  out: readonly TimelineItem[],
  deltas: readonly TimelineItem[],
  deltaIdx: number,
  userDelta: UserTimelineItem,
): number {
  const lastUserIdx = out.findLastIndex((i) => i.type === 'user');
  const candidate = lastUserIdx >= 0 ? out[lastUserIdx] : null;
  if (!candidate || candidate.type !== 'user' || !sameUserTurnItem(candidate, userDelta)) {
    return -1;
  }
  if (lastUserIdx === out.length - 1) return lastUserIdx;
  const tailOut = out.slice(lastUserIdx + 1);
  if (!tailOut.some(isTurnBodyItem)) return lastUserIdx;
  for (let j = deltaIdx + 1; j < deltas.length; j += 1) {
    const next = deltas[j];
    if (!next) continue;
    if (next.type === 'user') break;
    if (next.type === 'tool' && next.toolCallId) {
      if (hasMatchingToolOrSubagent(tailOut, next.toolCallId)) return lastUserIdx;
    } else if (next.type === 'subagent' && next.subagentId) {
      if (hasMatchingToolOrSubagent(tailOut, next.subagentId)) return lastUserIdx;
    } else if (next.type === 'agent') {
      if (tailOut.some((o) => o.type === 'agent' && agentItemsOverlap(o, next))) {
        return lastUserIdx;
      }
    }
  }
  return -1;
}

export function appendLiveDeltaItems(
  base: readonly TimelineItem[],
  deltas: readonly TimelineItem[] | null | undefined,
): TimelineItem[] {
  if (!Array.isArray(deltas) || !deltas.length) return base.slice();
  const out: TimelineItem[] = base.map((it) => ({ ...it }));
  let activeTurnOutIdx: number | null = null;
  for (let di = 0; di < deltas.length; di += 1) {
    const d = deltas[di];
    if (!d) continue;
    if (d.type === 'tool' && d.toolCallId) {
      if (out.some((i) => i.type === 'subagent' && i.subagentId === d.toolCallId)) continue;
      const existing = out.find(
        (i): i is ToolTimelineItem => i.type === 'tool' && i.toolCallId === d.toolCallId,
      );
      if (existing) {
        if (d.title) existing.title = d.title;
        if (d.kind) existing.kind = d.kind;
        if (d.status) existing.status = d.status;
        if (d.detail) existing.detail = d.detail;
        if (d.rawObj) existing.rawObj = d.rawObj;
        if (d.uiCard) existing.uiCard = d.uiCard;
      } else {
        out.push({ ...d });
      }
    } else if (d.type === 'subagent' && d.subagentId) {
      const existing = out.find(
        (i): i is SubagentTimelineItem => i.type === 'subagent' && i.subagentId === d.subagentId,
      );
      if (existing) {
        Object.assign(existing, { ...d });
      } else {
        const toolIdx = out.findIndex((i) => i.type === 'tool' && i.toolCallId === d.subagentId);
        if (toolIdx >= 0) out.splice(toolIdx, 1, { ...d });
        else out.push({ ...d });
      }
    } else if (d.type === 'user') {
      const matchedIdx = findMatchingTailUserIndex(out, deltas, di, d);
      const matched = matchedIdx >= 0 ? out[matchedIdx] : null;
      if (matched && matched.type === 'user') {
        const merged = mergeUserAttachments(matched.attachments, d.attachments);
        if (merged.length) matched.attachments = merged;
        activeTurnOutIdx = matchedIdx;
      } else {
        out.push({ ...d });
        activeTurnOutIdx = null;
      }
    } else if (d.type === 'agent') {
      const anchorIdx = findReplayToolAnchorIndex(out, deltas, di);
      if (anchorIdx >= 0) {
        const before = anchorIdx > 0 ? out[anchorIdx - 1] : null;
        if (before && before.type === 'agent') mergeAgentDeltaInPlace(before, d);
        else out.splice(anchorIdx, 0, stripReplayChunkMeta(d));
        continue;
      }
      const last = out[out.length - 1];
      if (last && last.type === 'agent') {
        mergeAgentDeltaInPlace(last, d);
      } else if (activeTurnOutIdx != null) {
        const turnAgent = out.slice(activeTurnOutIdx + 1).find(
          (o): o is AgentTimelineItem => o.type === 'agent' && agentItemsOverlap(o, d),
        );
        if (turnAgent) mergeAgentDeltaInPlace(turnAgent, d);
        else out.push(stripReplayChunkMeta(d));
      } else {
        out.push(stripReplayChunkMeta(d));
      }
    } else if (d.type === 'permission') {
      const idx = out.findIndex(
        (i) => i.type === 'permission' && !i.resolved && i.requestId === d.requestId,
      );
      const cur = idx >= 0 ? out[idx] : undefined;
      if (cur && cur.type === 'permission') out[idx] = { ...cur, ...d };
      else out.push({ ...d });
    } else if (d.type === 'elicitation') {
      const idx = out.findIndex(
        (i) => i.type === 'elicitation' && !i.resolved && i.requestId === d.requestId,
      );
      const cur = idx >= 0 ? out[idx] : undefined;
      if (cur && cur.type === 'elicitation') out[idx] = { ...cur, ...d };
      else out.push({ ...d });
    } else if (d.type === 'auth_required') {
      if (!out.some((i) => i.type === 'auth_required' && i.id === d.id)) {
        out.push({ ...d });
      }
    } else if (d.type === 'shared_media') {
      if (!hasSharedOrEmbeddedMedia(out, d.cwd, d.path, d.cwd)) out.push({ ...d });
    } else {
      out.push(stripReplayChunkMeta(d));
    }
  }
  return out;
}

export function isTerminalToolStatus(status: string | null | undefined): boolean {
  const s = String(status || '').toLowerCase();
  return (
    s === 'completed' ||
    s === 'failed' ||
    s === 'error' ||
    s === 'cancelled' ||
    s === 'canceled'
  );
}

function timelineItemSignaturePart(it: TimelineItem): string {
  switch (it.type) {
    case 'user':
      return `user:::${it.body?.length || 0}:0:0:0:0:0:${userAttachmentsSignature(it.attachments)}`;
    case 'agent':
      return `agent:::${it.body?.length || 0}:${it.thought?.length || 0}:0:0:0:0:`;
    case 'tool':
      return `tool:${it.toolCallId || ''}:${it.status || ''}:0:0:${it.detail?.length || 0}:0:0:0:`;
    case 'subagent':
      return `subagent:${it.subagentId || ''}:${it.status || ''}:0:0:0:${
        it.summary?.length || 0
      }:0:0:`;
    case 'permission':
      return `permission:${it.requestId || ''}::0:0:${it.detail?.length || 0}:0:0:${
        it.resolved ? 1 : 0
      }:`;
    case 'elicitation':
      return `elicitation:${it.requestId || it.elicitationId || ''}::0:0:0:0:${
        it.message?.length || 0
      }:${it.resolved ? 1 : 0}:`;
    case 'auth_required':
      return `auth_required:::0:0:0:0:${it.message?.length || 0}:${it.resolved ? 1 : 0}:`;
    case 'divider':
      return `divider:::0:0:0:0:0:0:${it.label || ''}`;
    case 'shared_media':
      return `shared_media:${it.id}::0:0:0:0:0:0:${it.path}`;
  }
}
export function silentSnapshotSignature(
  items: readonly (TimelineItem | null | undefined)[],
): string {
  return items.map((it) => (it ? timelineItemSignaturePart(it) : '')).join('|');
}
export function isInteractiveItem(it: TimelineItem | null | undefined): boolean {
  return Boolean(
    it && (it.type === 'permission' || it.type === 'elicitation' || it.type === 'auth_required'),
  );
}
export function isNonCanonicalTimelineItem(it: TimelineItem | null | undefined): boolean {
  return Boolean(
    isInteractiveItem(it) || (it && (it.type === 'divider' || it.type === 'shared_media')),
  );
}

export function extractAnchoredEphemerals(
  items: readonly TimelineItem[] | null | undefined,
): AnchoredEphemerals {
  const dividers: AnchoredDivider[] = [];
  const others: TimelineItem[] = [];
  let canonicalCount = 0;
  for (const it of Array.isArray(items) ? items : []) {
    if (!it) continue;
    if (it.type === 'divider') {
      dividers.push({ item: { ...it }, beforeCount: canonicalCount });
    } else if (
      it.type === 'subagent' || it.type === 'shared_media' ||
      (it.type === 'auth_required' && !it.resolved)
    ) {
      others.push({ ...it });
      if (!isNonCanonicalTimelineItem(it)) canonicalCount += 1;
    } else if (!isNonCanonicalTimelineItem(it)) {
      canonicalCount += 1;
    }
  }
  return { dividers, others };
}

export function reinsertAnchoredDividers(
  items: readonly TimelineItem[],
  anchoredDividers: readonly AnchoredDivider[] | null | undefined,
): TimelineItem[] {
  if (!Array.isArray(anchoredDividers) || !anchoredDividers.length) return items.slice();
  const out = items.slice();
  const sorted = anchoredDividers.slice().sort((a, b) => a.beforeCount - b.beforeCount);
  for (const entry of sorted) {
    let seen = 0;
    let insertAt = out.length;
    for (let i = 0; i < out.length; i += 1) {
      if (seen >= entry.beforeCount) {
        insertAt = i;
        break;
      }
      if (!isNonCanonicalTimelineItem(out[i])) seen += 1;
    }
    const prev = insertAt > 0 ? out[insertAt - 1] : null;
    const next = insertAt < out.length ? out[insertAt] : null;
    const dupPrev = prev?.type === 'divider' && prev.label === entry.item.label;
    const dupNext = next?.type === 'divider' && next.label === entry.item.label;
    if (!dupPrev && !dupNext) out.splice(insertAt, 0, { ...entry.item });
  }
  return out;
}

export function shouldApplySilentSnapshotItems(
  current: readonly TimelineItem[] | null | undefined,
  next: readonly TimelineItem[] | null | undefined,
): boolean {
  const curList = Array.isArray(current)
    ? current.filter((i) => !isNonCanonicalTimelineItem(i))
    : [];
  const nxtList = Array.isArray(next) ? next.filter((i) => !isNonCanonicalTimelineItem(i)) : [];
  if (!nxtList.length) return false;
  if (!curList.length || nxtList.length > curList.length) return true;
  if (nxtList.length < curList.length) return false;
  for (let i = 0; i < curList.length; i += 1) {
    const cur = curList[i], nxt = nxtList[i];
    if (!cur || !nxt) continue;
    if (cur.type === 'user' && nxt.type === 'user') {
      if (
        stripAttachmentTrailers(nxt.body || '').length <
          stripAttachmentTrailers(cur.body || '').length
      ) return false;
      if ((nxt.attachments?.length || 0) < (cur.attachments?.length || 0)) return false;
    } else if (cur.type === 'agent' && nxt.type === 'agent') {
      if ((nxt.body || '').length < (cur.body || '').length) return false;
      if ((nxt.thought || '').length < (cur.thought || '').length) return false;
    } else if (cur.type === 'tool' && nxt.type === 'tool' && cur.toolCallId === nxt.toolCallId) {
      if ((nxt.detail || '').length < (cur.detail || '').length) return false;
      if (isTerminalToolStatus(cur.status) && !isTerminalToolStatus(nxt.status)) return false;
    }
  }
  const curMedia = Array.isArray(current)
    ? current.filter((i) => i.type === 'shared_media').length
    : 0;
  const nxtMedia = Array.isArray(next) ? next.filter((i) => i.type === 'shared_media').length : 0;
  return silentSnapshotSignature(nxtList) !== silentSnapshotSignature(curList) ||
    curMedia !== nxtMedia ||
    hasDroppedUnresolvedInteractive(current, next);
}
