/** Anchored ephemeral (subagent + divider) reconciliation across snapshot refreshes. */
import type {
  DividerTimelineItem,
  SubagentTimelineItem,
  TimelineItem,
  ToolTimelineItem,
} from '@rs/types';
import { stripAttachmentTrailers } from '@rs/user_attachments';

export interface AnchoredDivider {
  item: DividerTimelineItem;
  beforeCount: number;
}

export interface AnchoredSubagent {
  item: SubagentTimelineItem;
  beforeCount: number;
  anchorUserBody: string;
  anchorUserOccurrence: number;
  offsetInTurn: number;
}

export interface AnchoredEphemerals {
  dividers: AnchoredDivider[];
  subagents: AnchoredSubagent[];
  others: TimelineItem[];
}

const SUBAGENT_TOOL_TITLE_RE = /invoke_subagent|subagent|^run (?:agent|task)$/;

export function isTerminalSubagentStatus(status: string | null | undefined): boolean {
  const s = String(status || '').trim().toLowerCase();
  return s === 'completed' || s === 'done' || s === 'failed' || s === 'error' ||
    s === 'cancelled' || s === 'canceled';
}

export function isSubagentToolItem(tool: ToolTimelineItem): boolean {
  if (tool.uiCard?.cardType === 'subagent') return true;
  return SUBAGENT_TOOL_TITLE_RE.test(String(tool.title || '').trim().toLowerCase());
}

export function extractSubagentToolRole(tool: ToolTimelineItem): string {
  const pill = tool.uiCard?.pills?.[0];
  if (typeof pill === 'string' && pill.trim()) return pill.trim();
  const badge = tool.uiCard?.badge;
  if (typeof badge === 'string' && badge.trim()) return badge.trim();
  const raw = tool.rawObj;
  if (raw) {
    for (const key of ['Role', 'role', 'description']) {
      const v = raw[key];
      if (typeof v === 'string' && v.trim()) return v.trim();
    }
  }
  return '';
}

function normalizedRole(raw: string | null | undefined): string {
  const trimmed = String(raw || '').trim().toLowerCase();
  return trimmed === 'subagent' ? '' : trimmed;
}

export function normalizeAnchorUserBody(raw: string | null | undefined): string {
  return stripAttachmentTrailers(String(raw || '')).trim();
}

export function findMatchingSubagentToolIndex(
  items: readonly TimelineItem[],
  subagentId: string,
  role?: string | null,
  rangeStart = 0,
  rangeEnd = items.length,
): number {
  const start = Math.max(0, rangeStart);
  const end = Math.min(items.length, rangeEnd);
  if (subagentId) {
    for (let i = start; i < end; i += 1) {
      const it = items[i];
      if (it?.type === 'tool' && it.toolCallId === subagentId) return i;
    }
  }
  const wantedRole = normalizedRole(role);
  if (!wantedRole) return -1;
  for (let i = start; i < end; i += 1) {
    const it = items[i];
    if (it?.type !== 'tool' || !isSubagentToolItem(it)) continue;
    if (normalizedRole(extractSubagentToolRole(it)) === wantedRole) return i;
  }
  return -1;
}

function findTurnBounds(
  items: readonly TimelineItem[],
  anchorUserBody: string,
  occurrence: number,
): { start: number; end: number } | null {
  let seen = 0;
  let lastMatch = -1;
  let matchedIdx = -1;
  for (let i = 0; i < items.length; i += 1) {
    const it = items[i];
    if (it?.type !== 'user') continue;
    if (normalizeAnchorUserBody(it.body) !== anchorUserBody) continue;
    lastMatch = i;
    if (seen === occurrence) {
      matchedIdx = i;
      break;
    }
    seen += 1;
  }
  const userIdx = matchedIdx >= 0 ? matchedIdx : lastMatch;
  if (userIdx < 0) return null;
  let end = items.length;
  for (let i = userIdx + 1; i < items.length; i += 1) {
    if (items[i]?.type === 'user') {
      end = i;
      break;
    }
  }
  return { start: userIdx + 1, end };
}

function findAnchoredInsertIndex(
  out: readonly TimelineItem[],
  rangeStart: number,
  rangeEnd: number,
  targetCanonicalOffset: number,
  isNonCanonical: (it: TimelineItem | null | undefined) => boolean,
): number {
  let seen = 0;
  for (let i = rangeStart; i < rangeEnd; i += 1) {
    if (seen >= targetCanonicalOffset) return i;
    const it = out[i];
    if (it && it.type !== 'subagent' && !isNonCanonical(it)) seen += 1;
  }
  return rangeEnd;
}

export function reinsertAnchoredSubagents(
  items: readonly TimelineItem[],
  anchored: readonly AnchoredSubagent[] | null | undefined,
  isNonCanonical: (it: TimelineItem | null | undefined) => boolean,
): TimelineItem[] {
  if (!Array.isArray(anchored) || !anchored.length) return items.slice();
  const out = items.map((it) => ({ ...it }));
  const sorted = anchored.slice().sort((a, b) => a.beforeCount - b.beforeCount);

  for (const entry of sorted) {
    const sub = entry.item;
    if (!sub.subagentId) continue;

    // 1. Already present as a subagent item -> update in place.
    const existingSub = out.find(
      (i): i is SubagentTimelineItem => i.type === 'subagent' && i.subagentId === sub.subagentId,
    );
    if (existingSub) {
      Object.assign(existingSub, { ...sub });
      continue;
    }

    // 2. Match backing tool item (prefer within the same turn, then anywhere in snapshot).
    const bounds = entry.anchorUserBody
      ? findTurnBounds(out, entry.anchorUserBody, entry.anchorUserOccurrence)
      : null;
    const toolIdxInTurn = bounds
      ? findMatchingSubagentToolIndex(out, sub.subagentId, sub.role, bounds.start, bounds.end)
      : -1;
    const toolIdx = toolIdxInTurn >= 0
      ? toolIdxInTurn
      : findMatchingSubagentToolIndex(out, sub.subagentId, sub.role);
    if (toolIdx >= 0) {
      out.splice(toolIdx, 1, { ...sub });
      continue;
    }

    // 3. No matching tool in snapshot: preserve inside original turn, or drop evicted terminal ones.
    const terminal = isTerminalSubagentStatus(sub.status);
    if (entry.anchorUserBody) {
      if (!bounds) {
        if (!terminal) out.push({ ...sub });
        continue;
      }
      const insertAt = findAnchoredInsertIndex(
        out,
        bounds.start,
        bounds.end,
        entry.offsetInTurn,
        isNonCanonical,
      );
      out.splice(insertAt, 0, { ...sub });
      continue;
    }

    const firstUserIdx = out.findIndex((i) => i.type === 'user');
    if (terminal && firstUserIdx === 0) continue;
    const ceiling = firstUserIdx >= 0 ? firstUserIdx : out.length;
    const insertAt = findAnchoredInsertIndex(out, 0, ceiling, entry.beforeCount, isNonCanonical);
    out.splice(insertAt, 0, { ...sub });
  }

  return out;
}

export function extractAnchoredEphemerals(
  items: readonly TimelineItem[] | null | undefined,
  isNonCanonical: (it: TimelineItem | null | undefined) => boolean,
): AnchoredEphemerals {
  const dividers: AnchoredDivider[] = [];
  const subagents: AnchoredSubagent[] = [];
  const others: TimelineItem[] = [];
  let canonicalCount = 0;
  let anchorUserBody = '';
  let anchorUserOccurrence = 0;
  let offsetInTurn = 0;
  const userBodyCounts = new Map<string, number>();

  for (const it of Array.isArray(items) ? items : []) {
    if (!it) continue;
    if (it.type === 'divider') {
      dividers.push({ item: { ...it }, beforeCount: canonicalCount });
    } else if (it.type === 'subagent') {
      subagents.push({
        item: { ...it },
        beforeCount: canonicalCount,
        anchorUserBody,
        anchorUserOccurrence,
        offsetInTurn,
      });
    } else if (it.type === 'shared_media' || (it.type === 'auth_required' && !it.resolved)) {
      others.push({ ...it });
    } else if (!isNonCanonical(it)) {
      if (it.type === 'user') {
        const norm = normalizeAnchorUserBody(it.body);
        const occ = userBodyCounts.get(norm) ?? 0;
        userBodyCounts.set(norm, occ + 1);
        anchorUserBody = norm;
        anchorUserOccurrence = occ;
        offsetInTurn = 0;
      } else if (anchorUserBody) {
        offsetInTurn += 1;
      }
      canonicalCount += 1;
    }
  }
  return { dividers, subagents, others };
}

export function reinsertAnchoredDividers(
  items: readonly TimelineItem[],
  anchoredDividers: readonly AnchoredDivider[] | null | undefined,
  isNonCanonical: (it: TimelineItem | null | undefined) => boolean,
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
      if (!isNonCanonical(out[i])) seen += 1;
    }
    const prev = insertAt > 0 ? out[insertAt - 1] : null;
    const next = insertAt < out.length ? out[insertAt] : null;
    const dupPrev = prev?.type === 'divider' && prev.label === entry.item.label;
    const dupNext = next?.type === 'divider' && next.label === entry.item.label;
    if (!dupPrev && !dupNext) out.splice(insertAt, 0, { ...entry.item });
  }
  return out;
}
