/** Snapshot-to-timeline conversion, KMP streaming overlap merging, and silent snapshot gating. */
import { isRecord } from '@rs/dom';
import { hasDroppedUnresolvedInteractive } from '@rs/interactive_state';
import { extractPlanStepsFromObj, isChecklistToolTitle } from '@rs/plan';
import type {
  AgentTimelineItem,
  DividerTimelineItem,
  SubagentTimelineItem,
  TimelineItem,
  ToolTimelineItem,
  ToolUiCard,
} from '@rs/types';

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
export const MAX_CHUNK_OVERLAP_WINDOW = 65536;
export const MAX_FALLBACK_OVERLAP_WINDOW = 8192;

export function snapshotItemToTimelineItem(
  ev: SnapshotEventRecord | null | undefined,
): TimelineItem | null {
  if (!ev || !ev.kind) return null;
  if (ev.kind === 'user') return { type: 'user', body: ev.body || '' };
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
  if (!delta) return base;
  if (!base) return delta;
  if (Array.isArray(chunks) && chunks.length) {
    if (delta.length >= MIN_CHUNK_OVERLAP_CHARS && base.endsWith(delta)) return base;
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
    if (lps) {
      for (let k = matched; k >= MIN_CHUNK_OVERLAP_CHARS; k = lps[k - 1] ?? 0) {
        if (boundaries.has(k)) return base + delta.slice(k);
      }
    }
    return base + delta;
  }
  if (delta.length >= MIN_FALLBACK_OVERLAP_CHARS && base.endsWith(delta)) return base;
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

export function appendLiveDeltaItems(
  base: readonly TimelineItem[],
  deltas: readonly TimelineItem[] | null | undefined,
): TimelineItem[] {
  if (!Array.isArray(deltas) || !deltas.length) return base.slice();
  const out: TimelineItem[] = base.map((it) => ({ ...it }));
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
      const last = out[out.length - 1];
      if (
        !last ||
        last.type !== 'user' ||
        String(last.body || '').trim() !== String(d.body || '').trim()
      ) {
        out.push({ ...d });
      }
    } else if (d.type === 'agent') {
      const anchorIdx = findReplayToolAnchorIndex(out, deltas, di);
      if (anchorIdx >= 0) {
        const before = anchorIdx > 0 ? out[anchorIdx - 1] : null;
        if (before && before.type === 'agent') {
          if (d.thought) {
            before.thought = mergeStreamingTextOverlap(before.thought, d.thought, d._thoughtChunks);
          }
          if (d.body) before.body = mergeStreamingTextOverlap(before.body, d.body, d._chunks);
        } else {
          out.splice(anchorIdx, 0, stripReplayChunkMeta(d));
        }
        continue;
      }
      const last = out[out.length - 1];
      if (last && last.type === 'agent') {
        if (d.thought) {
          last.thought = mergeStreamingTextOverlap(last.thought, d.thought, d._thoughtChunks);
        }
        if (d.body) last.body = mergeStreamingTextOverlap(last.body, d.body, d._chunks);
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
    case 'user': {
      const blen = typeof it.body === 'string' ? it.body.length : 0;
      return `user:::${blen}:0:0:0:0:0:`;
    }
    case 'agent': {
      const blen = typeof it.body === 'string' ? it.body.length : 0;
      const tlen = typeof it.thought === 'string' ? it.thought.length : 0;
      return `agent:::${blen}:${tlen}:0:0:0:0:`;
    }
    case 'tool': {
      const dlen = typeof it.detail === 'string' ? it.detail.length : 0;
      return `tool:${it.toolCallId || ''}:${it.status || ''}:0:0:${dlen}:0:0:0:`;
    }
    case 'subagent': {
      const slen = typeof it.summary === 'string' ? it.summary.length : 0;
      return `subagent:${it.subagentId || ''}:${it.status || ''}:0:0:0:${slen}:0:0:`;
    }
    case 'permission': {
      const dlen = typeof it.detail === 'string' ? it.detail.length : 0;
      return `permission:${it.requestId || ''}::0:0:${dlen}:0:0:${it.resolved ? 1 : 0}:`;
    }
    case 'elicitation': {
      const key = it.requestId || it.elicitationId || '';
      const mlen = typeof it.message === 'string' ? it.message.length : 0;
      return `elicitation:${key}::0:0:0:0:${mlen}:${it.resolved ? 1 : 0}:`;
    }
    case 'auth_required': {
      const mlen = typeof it.message === 'string' ? it.message.length : 0;
      return `auth_required:::0:0:0:0:${mlen}:${it.resolved ? 1 : 0}:`;
    }
    case 'divider':
      return `divider:::0:0:0:0:0:0:${it.label || ''}`;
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
  return Boolean(isInteractiveItem(it) || (it && it.type === 'divider'));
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
    } else if (it.type === 'subagent' || (it.type === 'auth_required' && !it.resolved)) {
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
    if (
      (prev && prev.type === 'divider' && prev.label === entry.item.label) ||
      (next && next.type === 'divider' && next.label === entry.item.label)
    ) {
      continue;
    }
    out.splice(insertAt, 0, { ...entry.item });
  }
  return out;
}

export function shouldApplySilentSnapshotItems(
  current: readonly TimelineItem[] | null | undefined,
  next: readonly TimelineItem[] | null | undefined,
): boolean {
  const curList = Array.isArray(current)
    ? current.filter((it) => !isNonCanonicalTimelineItem(it))
    : [];
  const nxtList = Array.isArray(next) ? next.filter((it) => !isNonCanonicalTimelineItem(it)) : [];
  if (!nxtList.length) return false;
  if (!curList.length) return true;
  if (nxtList.length > curList.length) return true;
  if (nxtList.length < curList.length) return false;
  for (let i = 0; i < curList.length; i += 1) {
    const cur = curList[i];
    const nxt = nxtList[i];
    if (!cur || !nxt) continue;
    if (cur.type === 'user' && nxt.type === 'user') {
      if ((nxt.body || '').length < (cur.body || '').length) return false;
    } else if (cur.type === 'agent' && nxt.type === 'agent') {
      if ((nxt.body || '').length < (cur.body || '').length) return false;
      if ((nxt.thought || '').length < (cur.thought || '').length) return false;
    } else if (cur.type === 'tool' && nxt.type === 'tool' && cur.toolCallId === nxt.toolCallId) {
      if ((nxt.detail || '').length < (cur.detail || '').length) return false;
      if (isTerminalToolStatus(cur.status) && !isTerminalToolStatus(nxt.status)) return false;
    }
  }
  if (silentSnapshotSignature(nxtList) !== silentSnapshotSignature(curList)) return true;
  return hasDroppedUnresolvedInteractive(current, next);
}
