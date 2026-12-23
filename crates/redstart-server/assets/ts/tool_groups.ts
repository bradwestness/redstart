/** Tool classification, consecutive tool/thought grouping, and timeline scroll anchoring. */
import { isRecord, lucideSvg } from '@rs/dom';
import { appHooks } from '@rs/state';
import { parseAskQuestionTool } from '@rs/tools';
import type { AgentTimelineItem, AskQuestionItem, TimelineItem, ToolTimelineItem } from '@rs/types';
import { userAttachmentsSignature } from '@rs/user_attachments';

export type WebToolCategory = 'edit' | 'read' | 'cmd' | 'other';
export type ToolGroupStatus = 'active' | 'error' | 'done';

export interface ToolGroupEntry {
  item: ToolTimelineItem | AgentTimelineItem;
  idx: number;
  splitThought?: boolean;
}

export interface ToolGroupSummary {
  summary: string;
  toolCount: number;
  status: ToolGroupStatus;
  isActive: boolean;
  hasError: boolean;
  completedTools: number;
}

export interface AskQuestionToolState {
  qList: AskQuestionItem[] | null;
  answered: boolean;
  suppressedByElicitation: boolean;
  interactive: boolean;
}

export interface SingleTimelineEntry {
  kind: 'single';
  item: TimelineItem;
  idx: number;
}

export interface GroupedTimelineEntry {
  kind: 'group';
  key: string;
  sig: string;
  summary: string;
  toolCount: number;
  status: ToolGroupStatus;
  entries: ToolGroupEntry[];
}

export type TimelineEntry = SingleTimelineEntry | GroupedTimelineEntry;

export interface TimelineAnchor {
  key: string;
  groupKey: string | null;
  offset: number;
}

const EDIT_KINDS = new Set(['edit', 'write', 'delete']);
const EDIT_PREFIXES = ['edit ', 'write ', 'create ', 'patch ', 'modify ', 'delete '];
const READ_KINDS = new Set(['read', 'search', 'list']);
const READ_PREFIXES = ['file ', 'read ', 'view ', 'list ', 'find ', 'search '];
const CMD_KINDS = new Set(['execute', 'bash', 'shell', 'command']);
const CMD_PREFIXES = ['run ', 'exec ', 'grep ', 'git ', 'cargo ', 'bash ', './', 'sh '];
const DONE_STATUSES = new Set(['completed', 'cancelled', 'canceled', 'failed', 'error']);
const COMPACT_VERBS = [
  'File ',
  'Read ',
  'Edit ',
  'Write ',
  'Create ',
  'View ',
  'Delete ',
  'Patch ',
];

export function classifyWebTool(
  item: { kind?: string | null; title?: string | null },
): WebToolCategory {
  const kind = String(item.kind || '').trim().toLowerCase();
  const title = String(item.title || '').trim().toLowerCase();
  if (EDIT_KINDS.has(kind) || EDIT_PREFIXES.some((p) => title.startsWith(p))) return 'edit';
  if (READ_KINDS.has(kind) || READ_PREFIXES.some((p) => title.startsWith(p))) return 'read';
  if (CMD_KINDS.has(kind) || CMD_PREFIXES.some((p) => title.startsWith(p))) return 'cmd';
  return 'other';
}

export function isWebToolDoneStatus(status: string | null | undefined): boolean {
  return DONE_STATUSES.has(String(status || 'in_progress').trim().toLowerCase());
}

export function isWebToolFailedStatus(status: string | null | undefined): boolean {
  const norm = String(status || '').trim().toLowerCase();
  return norm === 'failed' || norm === 'error';
}

export function formatCompactWebToolTitle(rawTitle: string | null | undefined): string {
  const trimmed = String(rawTitle || '').trim();
  if (!trimmed.includes('/') && !trimmed.includes('\\')) return trimmed;
  const lower = trimmed.toLowerCase();
  const prefix = COMPACT_VERBS.find((v) => lower.startsWith(v.toLowerCase())) || '';
  const candidate = trimmed.slice(prefix.length).trim();
  if (candidate.includes(' ') && !candidate.startsWith('/') && !candidate.startsWith('~')) {
    return trimmed;
  }
  const parts = candidate.replace(/\\/g, '/').replace(/\/+$/, '').split('/').filter(Boolean);
  if (parts.length < 2) return trimmed;
  const fileName = parts[parts.length - 1] ?? '';
  const parent = parts[parts.length - 2] ?? '';
  const hint = parts.length > 2 ? `…/${parent}` : parent;
  return prefix ? `${prefix}${fileName} · ${hint}` : `${fileName} · ${hint}`;
}

export function summarizeWebToolGroup(
  entries: readonly ToolGroupEntry[],
  isGenerating = false,
  lastIdx = -1,
): ToolGroupSummary {
  let reads = 0;
  let edits = 0;
  let cmds = 0;
  let others = 0;
  let failed = 0;
  let thoughts = 0;
  let activeTool: ToolTimelineItem | null = null;
  for (const e of entries) {
    if (e.item.type === 'tool') {
      if (isWebToolFailedStatus(e.item.status)) failed++;
      if (!isWebToolDoneStatus(e.item.status)) {
        activeTool = e.item;
        continue;
      }
      const cat = classifyWebTool(e.item);
      if (cat === 'read') reads++;
      else if (cat === 'edit') edits++;
      else if (cat === 'cmd') cmds++;
      else others++;
    } else if (e.item.type === 'agent' && e.item.thought && String(e.item.thought).trim()) {
      thoughts++;
    }
  }
  const lastEntry = entries.length ? entries[entries.length - 1] : null;
  const isThinking = Boolean(
    isGenerating && !activeTool && lastEntry && !lastEntry.splitThought &&
      lastEntry.item.type === 'agent' && lastEntry.idx === lastIdx,
  );
  const completedTools = reads + edits + cmds + others;
  const totalTools = entries.filter((e) => e.item.type === 'tool').length;
  const parts: string[] = [];
  if (reads > 0) parts.push(reads === 1 ? 'Read 1 file' : `Read ${reads} files`);
  if (edits > 0) parts.push(edits === 1 ? 'Edited 1 file' : `Edited ${edits} files`);
  if (cmds > 0) parts.push(cmds === 1 ? 'Ran 1 command' : `Ran ${cmds} commands`);
  if (others > 0) parts.push(others === 1 ? '1 tool' : `${others} tools`);
  if (activeTool) {
    parts.push(formatCompactWebToolTitle(activeTool.title || 'Running tool…') || 'Running tool…');
  } else if (isThinking) {
    parts.push('Thinking…');
  }
  if (failed > 0 && !activeTool) parts.push(`${failed} failed`);
  let summary: string;
  if (parts.length) summary = parts.join(' · ');
  else if (thoughts > 0) summary = thoughts === 1 ? 'Thought' : `Thought (${thoughts})`;
  else summary = `${entries.length} steps`;
  const status: ToolGroupStatus = activeTool || isThinking
    ? 'active'
    : (failed > 0 ? 'error' : 'done');
  return {
    summary,
    toolCount: totalTools,
    status,
    isActive: status === 'active',
    hasError: failed > 0,
    completedTools,
  };
}

export function webItemDetailKey(
  item: TimelineItem | null | undefined,
  idx: number,
): string | null {
  if (!item) return null;
  if (item.type === 'tool') return `tool:${item.toolCallId || idx}`;
  if (item.type === 'agent') return `thought:${idx}`;
  return null;
}

export function getAskQuestionToolState(
  item: TimelineItem | null | undefined,
  idx: number,
  lastUserIdx: number,
): AskQuestionToolState {
  if (!item || item.type !== 'tool') {
    return { qList: null, answered: false, suppressedByElicitation: false, interactive: false };
  }
  const qList = parseAskQuestionTool(item.title, item.rawObj, item.uiCard);
  if (!qList) {
    return { qList: null, answered: false, suppressedByElicitation: false, interactive: false };
  }
  const norm = String(item.status || 'in_progress').toLowerCase();
  const answered = idx < lastUserIdx || norm === 'completed';
  const suppressedByElicitation = !answered && Boolean(appHooks.getActivePendingElicitation());
  return {
    qList,
    answered,
    suppressedByElicitation,
    interactive: !answered && !suppressedByElicitation,
  };
}

export function isUnansweredAskQuestionWebTool(
  item: TimelineItem | null | undefined,
  idx: number,
  lastUserIdx: number,
): boolean {
  return getAskQuestionToolState(item, idx, lastUserIdx).interactive;
}

export function timelineItemKeyAndSig(
  item: TimelineItem,
  idx: number,
  lastUserIdx: number,
): [string, string] {
  if (item.type === 'user') {
    const b = item.body || '';
    const attSig = userAttachmentsSignature(item.attachments);
    return [`u:${idx}`, `${b.length}:${b.slice(-24)}:${attSig}`];
  }
  if (item.type === 'tool') {
    const qState = getAskQuestionToolState(item, idx, lastUserIdx);
    const qMode = qState.qList
      ? (qState.answered ? 2 : (qState.suppressedByElicitation ? 1 : 0))
      : 0;
    const k = `t:${item.toolCallId || idx}`;
    const sig = `${item.status || ''}:${(item.title || '').length}:${
      (item.detail || '').length
    }:${qMode}:${item.rawObj ? 1 : 0}`;
    return [k, sig];
  }
  if (item.type === 'permission') {
    return [
      `p:${item.requestId ?? ''}:${idx}`,
      `${item.resolved || ''}:${(item.options || []).length}`,
    ];
  }
  if (item.type === 'elicitation') {
    return [
      `e:${item.requestId ?? ''}:${idx}`,
      `${item.resolved || ''}:${item.mode || ''}:${(item.fields || []).length}`,
    ];
  }
  if (item.type === 'divider') return [`d:${idx}`, item.label || ''];
  if (item.type === 'shared_media') {
    return [`sm:${item.id || idx}`, `${item.cwd}:${item.path}:${item.label}`];
  }
  if (item.type === 'subagent') {
    const summary = String(item.summary || '');
    return [
      `sa:${item.subagentId || idx}`,
      `${item.status || ''}:${item.toolCount || 0}:${item.role || ''}:${item.agentType || ''}:${
        item.model || ''
      }:${summary.length}:${summary.slice(-24)}`,
    ];
  }
  if (item.type === 'auth_required') {
    const errorNote = 'errorNote' in item && typeof item.errorNote === 'string'
      ? item.errorNote
      : '';
    return [
      `au:${item.id || idx}`,
      `${item.resolved || ''}:${errorNote}:${(item.methods || []).length}`,
    ];
  }
  const th = item.thought || '';
  const bd = item.body || '';
  return [`a:${idx}`, `${th.length}:${bd.length}:${bd.slice(-24)}`];
}

export function groupWebTimelineEntries(
  items: readonly TimelineItem[] | null | undefined,
  isGenerating: boolean,
  lastUserIdx: number,
): TimelineEntry[] {
  if (!items || !items.length) return [];
  const out: TimelineEntry[] = [];
  const run: ToolGroupEntry[] = [];
  const lastIdx = items.length - 1;

  const flushRun = (): void => {
    const first = run[0];
    if (!first) return;
    const { summary, toolCount: count, status } = summarizeWebToolGroup(run, isGenerating, lastIdx);
    const firstKeyPart = first.item.type === 'tool'
      ? `t:${first.item.toolCallId || first.idx}`
      : `th:${first.idx}`;
    // Anchor group identity to its first work step so thoughts/tools start grouped and never flicker.
    const key = `grp:${firstKeyPart}`;
    const childSigs = run.map((e) => timelineItemKeyAndSig(e.item, e.idx, lastUserIdx)[1]).join(
      '|',
    );
    const sig = `${status}:${count}:${summary}:${childSigs}`;
    out.push({ kind: 'group', key, sig, summary, toolCount: count, status, entries: run.slice() });
    run.length = 0;
  };

  items.forEach((item, idx) => {
    if (item.type === 'user' || item.type === 'permission') {
      flushRun();
      out.push({ kind: 'single', item, idx });
      return;
    }
    if (item.type === 'tool') {
      if (isUnansweredAskQuestionWebTool(item, idx, lastUserIdx)) {
        flushRun();
        out.push({ kind: 'single', item, idx });
      } else {
        run.push({ item, idx });
      }
      return;
    }
    if (item.type === 'agent') {
      const hasThought = Boolean(item.thought && String(item.thought).trim());
      const hasBody = Boolean(item.body && String(item.body).trim());
      if (hasThought && !hasBody) {
        run.push({ item, idx });
        return;
      }
      if (hasThought && hasBody) {
        run.push({ item: { ...item, body: '' }, idx, splitThought: true });
        flushRun();
        out.push({ kind: 'single', item: { ...item, thought: '' }, idx });
        return;
      }
    }
    flushRun();
    out.push({ kind: 'single', item, idx });
  });
  flushRun();
  return out;
}

export function collectFinalAssistantTurnIndices(entries: readonly TimelineEntry[]): number[] {
  const indices: number[] = [];
  let lastAgentIdxInTurn = -1;
  for (const entry of entries) {
    if (entry.kind !== 'single') continue;
    if (entry.item.type === 'user') {
      if (lastAgentIdxInTurn >= 0) {
        indices.push(lastAgentIdxInTurn);
        lastAgentIdxInTurn = -1;
      }
    } else if (entry.item.type === 'agent' && entry.item.body.trim().length > 0) {
      lastAgentIdxInTurn = entry.idx;
    }
  }
  if (lastAgentIdxInTurn >= 0) indices.push(lastAgentIdxInTurn);
  return indices;
}

function readElementRsKey(el: Element): string | null {
  if ('dataset' in el && isRecord(el.dataset) && typeof el.dataset.rsKey === 'string') {
    return el.dataset.rsKey || null;
  }
  return null;
}

function isDetailsElementOpen(el: Element): boolean {
  return 'open' in el && Boolean(el.open);
}

export function captureTimelineAnchor(el: HTMLElement | null | undefined): TimelineAnchor | null {
  if (!el || !el.children.length || typeof el.getBoundingClientRect !== 'function') return null;
  const elRect = el.getBoundingClientRect();
  for (const child of el.children) {
    const key = readElementRsKey(child);
    if (!key) continue;
    const rect = child.getBoundingClientRect();
    if (rect.bottom > elRect.top + 1) {
      if (child.classList.contains('rs-tool-group') && isDetailsElementOpen(child)) {
        const body = child.querySelector(':scope > .rs-tool-group-body');
        if (body) {
          for (const sub of body.children) {
            const subKey = readElementRsKey(sub);
            if (!subKey) continue;
            const subRect = sub.getBoundingClientRect();
            if (subRect.bottom > elRect.top + 1) {
              return { key: subKey, groupKey: key, offset: subRect.top - elRect.top };
            }
          }
        }
      }
      return { key, groupKey: null, offset: rect.top - elRect.top };
    }
  }
  return null;
}

export function findTimelineAnchorEl(
  el: HTMLElement | null | undefined,
  key: string | null | undefined,
): Element | null {
  if (!el || !key) return null;
  for (const child of el.children) {
    if (readElementRsKey(child) === key) return child;
    if (child.classList.contains('rs-tool-group') && isDetailsElementOpen(child)) {
      const body = child.querySelector(':scope > .rs-tool-group-body');
      if (body) {
        for (const sub of body.children) {
          if (readElementRsKey(sub) === key) return sub;
        }
      }
    }
  }
  return null;
}

export function restoreTimelineAnchor(
  el: HTMLElement | null | undefined,
  anchor: TimelineAnchor | null | undefined,
  fallbackScrollTop: number,
): void {
  if (!el) return;
  if (anchor) {
    const target = findTimelineAnchorEl(el, anchor.key) ||
      findTimelineAnchorEl(el, anchor.groupKey);
    if (target) {
      const elRect = el.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      const delta = (targetRect.top - elRect.top) - anchor.offset;
      if (Math.abs(delta) > 0.5) el.scrollTop += delta;
      return;
    }
  }
  el.scrollTop = fallbackScrollTop;
}

export function renderGroupStatusIconHtml(status: ToolGroupStatus | string): string {
  if (status === 'active') return '<span class="rs-live-dot" aria-hidden="true"></span>';
  if (status === 'error') {
    return `<span style="color:var(--rs-err-text);display:inline-flex">${
      lucideSvg('alertCircle', 14)
    }</span>`;
  }
  return `<span style="color:var(--rs-ok-text);display:inline-flex">${
    lucideSvg('checkCircle', 14)
  }</span>`;
}
