/** Per-turn telemetry cache, HTTP/WS synchronization, and anchor-guarded timeline alignment. */
import { apiGet } from '@rs/api';
import { isRecord, safeEncodeURIComponent } from '@rs/dom';
import { scheduleRenderTimeline, state } from '@rs/state';
import { closeTurnTelemetryPopover, type TurnTelemetryRecord } from '@rs/turn_telemetry_popover';
import type { TimelineItem } from '@rs/types';

export {
  buildSparklineSvg,
  closeTurnTelemetryPopover,
  computeCacheHitPct,
  formatCompactCount,
  formatDurationMs,
  formatTps,
  formatTurnPillLabel,
  openTurnTelemetryPopover,
  type TurnTelemetryRecord,
} from '@rs/turn_telemetry_popover';

const MAX_CACHED_SESSIONS = 32;
const MAX_TURNS_PER_SESSION = 200;

interface TurnTelemetryAnchor {
  completedCount: number;
  lastId: number;
  lastTurnIndex: number;
}

const telemetryCache = new Map<string, TurnTelemetryRecord[]>();
const telemetryAnchors = new Map<string, TurnTelemetryAnchor>();
const pendingTelemetryFetches = new Map<string, number>();
let fetchSeq = 0;

function hasPendingTelemetryFetch(sid: string): boolean {
  return (pendingTelemetryFetches.get(sid) ?? 0) > 0;
}

function hasMissingLeadingTurns(turns: readonly TurnTelemetryRecord[]): boolean {
  return turns.length < MAX_TURNS_PER_SESSION && (turns[0]?.turn_index ?? 0) > 1;
}

function numOrNull(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

function strOrNull(v: unknown): string | null {
  return typeof v === 'string' && v.trim().length > 0 ? v.trim() : null;
}

function sameTurnKey(rec: TurnTelemetryRecord, id: number, turnIndex: number): boolean {
  return (id > 0 && rec.id > 0 && rec.id === id) ||
    (turnIndex > 0 && rec.turn_index > 0 && rec.turn_index === turnIndex);
}

function hasTurnIndexGapAfter(turns: readonly TurnTelemetryRecord[], anchorIdx: number): boolean {
  const anchor = turns[anchorIdx];
  if (!anchor || anchor.turn_index <= 0) return false;
  for (let i = anchorIdx + 1; i < turns.length; i += 1) {
    const rec = turns[i];
    if (!rec || rec.turn_index <= 0) continue;
    if (rec.turn_index !== anchor.turn_index + (i - anchorIdx)) return true;
  }
  return false;
}

function bindTailAligned(
  mapped: Map<number, TurnTelemetryRecord>,
  slots: readonly number[],
  turns: readonly TurnTelemetryRecord[],
): void {
  const count = Math.min(slots.length, turns.length);
  const slotStart = slots.length - count;
  const turnStart = turns.length - count;
  for (let i = 0; i < count; i += 1) {
    const slotIdx = slots[slotStart + i];
    const rec = turns[turnStart + i];
    if (slotIdx !== undefined && rec) mapped.set(slotIdx, rec);
  }
}

export function parseTurnTelemetryRecord(raw: unknown): TurnTelemetryRecord | null {
  if (!isRecord(raw)) return null;
  const sessionId = strOrNull(raw.session_id);
  const durationMs = numOrNull(raw.duration_ms);
  const outputTokens = numOrNull(raw.output_tokens);
  if (!sessionId || durationMs === null || outputTokens === null) return null;
  const sparkRaw = Array.isArray(raw.sparkline_tps_x10) ? raw.sparkline_tps_x10 : [];
  const sparkline = sparkRaw
    .filter((v): v is number => typeof v === 'number' && Number.isFinite(v) && v >= 0)
    .slice(0, 24);
  return {
    id: numOrNull(raw.id) ?? 0,
    session_id: sessionId,
    turn_index: numOrNull(raw.turn_index) ?? 0,
    agent_id: strOrNull(raw.agent_id),
    model_id: strOrNull(raw.model_id),
    stop_reason: strOrNull(raw.stop_reason),
    started_at_ms: numOrNull(raw.started_at_ms) ?? 0,
    completed_at_ms: numOrNull(raw.completed_at_ms) ?? 0,
    ttft_ms: numOrNull(raw.ttft_ms),
    duration_ms: Math.max(1, durationMs),
    thinking_ms: Math.max(0, numOrNull(raw.thinking_ms) ?? 0),
    streaming_ms: Math.max(0, numOrNull(raw.streaming_ms) ?? 0),
    tool_ms: Math.max(0, numOrNull(raw.tool_ms) ?? 0),
    tool_count: Math.max(0, numOrNull(raw.tool_count) ?? 0),
    input_tokens: numOrNull(raw.input_tokens),
    output_tokens: Math.max(0, outputTokens),
    thought_tokens: Math.max(0, numOrNull(raw.thought_tokens) ?? 0),
    cached_read_tokens: numOrNull(raw.cached_read_tokens),
    cached_write_tokens: numOrNull(raw.cached_write_tokens),
    cost_amount: numOrNull(raw.cost_amount),
    cost_currency: strOrNull(raw.cost_currency),
    is_estimated: raw.is_estimated !== false,
    active_tps_x10: numOrNull(raw.active_tps_x10),
    e2e_tps_x10: numOrNull(raw.e2e_tps_x10),
    sparkline_tps_x10: sparkline,
  };
}

function compareTurnTelemetry(a: TurnTelemetryRecord, b: TurnTelemetryRecord): number {
  if (a.turn_index > 0 && b.turn_index > 0 && a.turn_index !== b.turn_index) {
    return a.turn_index - b.turn_index;
  }
  return a.id - b.id;
}

export function mergeTurnTelemetryLists(
  fetched: readonly TurnTelemetryRecord[],
  existing: readonly TurnTelemetryRecord[],
): TurnTelemetryRecord[] {
  const merged = fetched.slice();
  let maxId = 0;
  let maxTurnIndex = 0;
  for (const t of fetched) {
    if (t.id > maxId) maxId = t.id;
    if (t.turn_index > maxTurnIndex) maxTurnIndex = t.turn_index;
  }
  for (const cur of existing) {
    const dup = merged.some((t) =>
      (cur.id > 0 && t.id === cur.id) || (cur.turn_index > 0 && t.turn_index === cur.turn_index)
    );
    const isNewer = (cur.id > 0 && cur.id > maxId) ||
      (cur.turn_index > 0 && cur.turn_index > maxTurnIndex);
    if (!dup && isNewer) merged.push(cur);
  }
  merged.sort(compareTurnTelemetry);
  return merged;
}

function setCachedTurns(sid: string, turns: TurnTelemetryRecord[]): void {
  if (!telemetryCache.has(sid) && telemetryCache.size >= MAX_CACHED_SESSIONS) {
    const oldest = telemetryCache.keys().next().value;
    if (oldest) {
      telemetryCache.delete(oldest);
      telemetryAnchors.delete(oldest);
    }
  }
  telemetryCache.set(sid, turns.slice(-MAX_TURNS_PER_SESSION));
}

export async function fetchSessionTelemetry(sid: string | null): Promise<void> {
  const cleanSid = (sid || '').trim();
  if (!cleanSid) return;
  const seq = ++fetchSeq;
  pendingTelemetryFetches.set(cleanSid, (pendingTelemetryFetches.get(cleanSid) ?? 0) + 1);
  let released = false;
  const releasePending = (): void => {
    if (released) return;
    released = true;
    const rem = (pendingTelemetryFetches.get(cleanSid) ?? 1) - 1;
    if (rem <= 0) pendingTelemetryFetches.delete(cleanSid);
    else pendingTelemetryFetches.set(cleanSid, rem);
  };
  try {
    const res = await apiGet(`/api/sessions/${safeEncodeURIComponent(cleanSid)}/telemetry`);
    if (seq !== fetchSeq || cleanSid !== state.sessionId || !isRecord(res)) return;
    const rawTurns = Array.isArray(res.turns) ? res.turns : [];
    const parsed = rawTurns
      .map(parseTurnTelemetryRecord)
      .filter((r): r is TurnTelemetryRecord => r !== null);
    setCachedTurns(cleanSid, mergeTurnTelemetryLists(parsed, telemetryCache.get(cleanSid) ?? []));
    releasePending();
    scheduleRenderTimeline();
  } catch {
    // Non-fatal: older servers or transient offline states gracefully keep local estimates.
  } finally {
    releasePending();
  }
}

export function recordLiveTurnTelemetry(sid: string | null, raw: unknown): void {
  const rec = parseTurnTelemetryRecord(raw);
  if (!rec) return;
  const targetSid = (sid || rec.session_id).trim();
  if (!targetSid) return;
  const existing = telemetryCache.get(targetSid)?.slice() ?? [];
  const dupIdx = existing.findIndex((t) =>
    (rec.id > 0 && t.id === rec.id) || (rec.turn_index > 0 && t.turn_index === rec.turn_index)
  );
  if (dupIdx >= 0) existing[dupIdx] = rec;
  else existing.push(rec);
  existing.sort(compareTurnTelemetry);
  setCachedTurns(targetSid, existing);
  if (targetSid === state.sessionId) scheduleRenderTimeline();
}

export function countCompletedAssistantTurns(
  items: readonly TimelineItem[],
  isGenerating = false,
): number {
  let count = 0;
  let lastUserIdx = -1;
  let lastAgentIdxInTurn = -1;
  let finalSlotIdx = -1;
  items.forEach((item, idx) => {
    if (item.type === 'user') {
      lastUserIdx = idx;
      if (lastAgentIdxInTurn >= 0) {
        count += 1;
        finalSlotIdx = lastAgentIdxInTurn;
        lastAgentIdxInTurn = -1;
      }
    } else if (item.type === 'agent' && item.body.trim().length > 0) {
      lastAgentIdxInTurn = idx;
    }
  });
  if (lastAgentIdxInTurn >= 0) {
    count += 1;
    finalSlotIdx = lastAgentIdxInTurn;
  }
  return isGenerating && finalSlotIdx > lastUserIdx ? Math.max(0, count - 1) : count;
}

export function ensureTurnTelemetryAnchor(sid: string | null, completedCount: number): void {
  const cleanSid = (sid || '').trim();
  if (
    !cleanSid ||
    completedCount <= 0 ||
    telemetryAnchors.has(cleanSid) ||
    hasPendingTelemetryFetch(cleanSid)
  ) return;
  const turns = telemetryCache.get(cleanSid);
  if (!turns || turns.length !== completedCount || hasMissingLeadingTurns(turns)) return;
  const lastRec = turns[turns.length - 1];
  if (lastRec && (lastRec.id > 0 || lastRec.turn_index > 0)) {
    telemetryAnchors.set(cleanSid, {
      completedCount,
      lastId: lastRec.id,
      lastTurnIndex: lastRec.turn_index,
    });
  }
}

export function needsSessionTelemetryRefresh(
  sid: string | null,
  prevCompleted: number,
  nextCompleted: number,
): boolean {
  const cleanSid = (sid || '').trim();
  if (!cleanSid || nextCompleted <= 0) return false;
  const turns = telemetryCache.get(cleanSid) ?? [];
  const anchor = telemetryAnchors.get(cleanSid);
  if (anchor) {
    const anchorIdx = turns.findIndex((t) => sameTurnKey(t, anchor.lastId, anchor.lastTurnIndex));
    if (anchorIdx >= 0) {
      const newTurns = turns.length - 1 - anchorIdx;
      const newSlots = nextCompleted - anchor.completedCount;
      return newSlots > newTurns || hasTurnIndexGapAfter(turns, anchorIdx);
    }
  }
  if (nextCompleted <= prevCompleted) return false;
  const added = nextCompleted - prevCompleted;
  const prevMatched = Math.min(prevCompleted, turns.length);
  return turns.length < prevMatched + added;
}

export function mapTurnTelemetryToAssistantIndices(
  sid: string | null,
  assistantIndices: readonly number[],
  isGenerating = false,
  lastUserIdx = -1,
): Map<number, TurnTelemetryRecord> {
  const mapped = new Map<number, TurnTelemetryRecord>();
  if (!sid || !assistantIndices.length) return mapped;
  const turns = telemetryCache.get(sid);
  if (!turns || !turns.length) return mapped;
  const lastSlotIdx = assistantIndices[assistantIndices.length - 1] ?? -1;
  const hasStreamingTurn = isGenerating && lastSlotIdx > lastUserIdx;
  const completedIndices = hasStreamingTurn ? assistantIndices.slice(0, -1) : assistantIndices;
  if (!completedIndices.length) return mapped;

  const anchor = telemetryAnchors.get(sid);
  const anchorTurnIdx = anchor
    ? turns.findIndex((t) => sameTurnKey(t, anchor.lastId, anchor.lastTurnIndex))
    : -1;

  let effectiveSlots = completedIndices;
  let effectiveTurns = turns;
  let shouldUpdateAnchor = !hasStreamingTurn &&
    !state.isReplaying &&
    !hasPendingTelemetryFetch(sid);

  if (anchor && anchorTurnIdx >= 0 && completedIndices.length >= anchor.completedCount) {
    const newSlots = completedIndices.length - anchor.completedCount;
    const newTurns = turns.length - 1 - anchorTurnIdx;
    const hasGap = hasTurnIndexGapAfter(turns, anchorTurnIdx);
    if (hasGap) {
      bindTailAligned(
        mapped,
        completedIndices.slice(0, anchor.completedCount),
        turns.slice(0, anchorTurnIdx + 1),
      );
      const anchorTurn = turns[anchorTurnIdx];
      if (anchorTurn && anchorTurn.turn_index > 0) {
        for (let i = anchorTurnIdx + 1; i < turns.length; i += 1) {
          const rec = turns[i];
          if (!rec || rec.turn_index <= anchorTurn.turn_index) continue;
          const targetPos = anchor.completedCount - 1 + (rec.turn_index - anchorTurn.turn_index);
          if (targetPos >= anchor.completedCount && targetPos < completedIndices.length) {
            const slotIdx = completedIndices[targetPos];
            if (slotIdx !== undefined) mapped.set(slotIdx, rec);
          }
        }
      }
      return mapped;
    }
    if (newTurns > newSlots) {
      effectiveTurns = turns.slice(0, anchorTurnIdx + 1 + newSlots);
      shouldUpdateAnchor = false;
    } else if (newTurns < newSlots) {
      effectiveSlots = completedIndices.slice(0, anchor.completedCount + newTurns);
      shouldUpdateAnchor = false;
    }
  } else if (hasMissingLeadingTurns(effectiveTurns)) {
    return mapped;
  }

  if (
    effectiveTurns.length > effectiveSlots.length ||
    hasMissingLeadingTurns(effectiveTurns) ||
    (anchor && completedIndices.length < anchor.completedCount)
  ) {
    shouldUpdateAnchor = false;
  }

  bindTailAligned(mapped, effectiveSlots, effectiveTurns);

  if (shouldUpdateAnchor && mapped.size > 0) {
    const lastRec = effectiveTurns[effectiveTurns.length - 1];
    if (lastRec && (lastRec.id > 0 || lastRec.turn_index > 0)) {
      telemetryAnchors.set(sid, {
        completedCount: effectiveSlots.length,
        lastId: lastRec.id,
        lastTurnIndex: lastRec.turn_index,
      });
    }
  }
  return mapped;
}

export function getTurnTelemetryForAssistantTurn(
  sid: string | null,
  assistantTurnOrdinal: number,
  totalCompletedTurns?: number,
): TurnTelemetryRecord | null {
  if (!sid || assistantTurnOrdinal < 0) return null;
  const turns = telemetryCache.get(sid);
  if (!turns || !turns.length) return null;
  if (totalCompletedTurns !== undefined && totalCompletedTurns > 0) {
    const turnIdx = turns.length - (totalCompletedTurns - assistantTurnOrdinal);
    return turnIdx >= 0 && turnIdx < turns.length ? (turns[turnIdx] ?? null) : null;
  }
  return assistantTurnOrdinal < turns.length ? (turns[assistantTurnOrdinal] ?? null) : null;
}

export function clearTurnTelemetryCache(): void {
  telemetryCache.clear();
  telemetryAnchors.clear();
  pendingTelemetryFetches.clear();
  closeTurnTelemetryPopover();
}
