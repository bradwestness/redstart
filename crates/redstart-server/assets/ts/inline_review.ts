/** Line-anchored inline diff review comment queue, stats, and prompt formatter. */
import {
  isDiffFileHeaderTransition,
  isDiffHunkHeader,
  parseDiffFileBoundary,
  parseDiffHunkCounts,
} from '@rs/diff_parse';
import { isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import type { GitStatusSummary, TimelineItem, ToolTimelineItem } from '@rs/types';

export type InlineDiffSide = 'new' | 'old' | 'hunk';
export type ChangesPillScope = 'turn' | 'uncommitted';

export interface InlineDiffAnchor {
  path: string;
  side: InlineDiffSide;
  lineStart: number;
  lineEnd?: number;
  hunkHeader?: string;
  codeSnippet: string;
}

export interface InlineDiffComment extends InlineDiffAnchor {
  id: string;
  cwd: string;
  comment: string;
  createdAt: number;
}

export interface ChangesPillSummary {
  scope: ChangesPillScope;
  fileCount: number;
  added: number;
  removed: number;
  paths: string[];
}

export const MAX_INLINE_REVIEW_COMMENTS = 50;
export const MAX_COMMENT_SNIPPET_CHARS = 240;
export const MAX_COMMENT_BODY_CHARS = 2000;

const EDIT_TOOL_TITLE_RE =
  /\b(edit|write|patch|replace|create_file|write_file|edit_file|multi_edit|str_replace|apply_patch)\b/i;

let commentSeq = 0;
let reviewComments: InlineDiffComment[] = [];
const changeListeners = new Set<() => void>();

function notifyReviewChanged(): void {
  for (const fn of changeListeners) {
    try {
      fn();
    } catch { /* ignore listener errors */ }
  }
}

export function onInlineReviewChange(listener: () => void): () => void {
  changeListeners.add(listener);
  return () => changeListeners.delete(listener);
}

export function normalizeReviewCwd(cwd?: string | null): string {
  const raw = String(cwd ?? state.cwd ?? '.').trim().replace(/\\/g, '/');
  return raw.replace(/\/+$/, '') || '.';
}

export function normalizeDiffPath(rawPath: string, cwd?: string | null): string {
  let p = String(rawPath || '').trim().replace(/\\/g, '/');
  if (!p || p === '/dev/null') return '';
  const normCwd = normalizeReviewCwd(cwd);
  if (normCwd !== '.' && p.startsWith(`${normCwd}/`)) {
    p = p.slice(normCwd.length + 1);
  }
  return p.replace(/^\.\//, '').replace(/^\/+/, '');
}

function sideOrder(side: InlineDiffSide): number {
  if (side === 'hunk') return 0;
  if (side === 'old') return 1;
  return 2;
}

function sortReviewComments(list: InlineDiffComment[]): InlineDiffComment[] {
  return list.slice().sort((a, b) =>
    a.path.localeCompare(b.path) ||
    a.lineStart - b.lineStart ||
    sideOrder(a.side) - sideOrder(b.side) ||
    a.createdAt - b.createdAt
  );
}

export function getReviewComments(cwd?: string | null): InlineDiffComment[] {
  const targetCwd = normalizeReviewCwd(cwd);
  return sortReviewComments(reviewComments.filter((c) => c.cwd === targetCwd));
}

export function getReviewCommentCount(cwd?: string | null): number {
  const targetCwd = normalizeReviewCwd(cwd);
  return reviewComments.filter((c) => c.cwd === targetCwd).length;
}

export function upsertReviewComment(
  anchor: InlineDiffAnchor,
  commentText: string,
  existingId: string | null = null,
  cwd?: string | null,
): InlineDiffComment | null {
  const trimmedComment = String(commentText || '').trim().slice(0, MAX_COMMENT_BODY_CHARS);
  const targetCwd = normalizeReviewCwd(cwd);
  const path = normalizeDiffPath(anchor.path, targetCwd);
  if (!trimmedComment || !path) return null;

  if (existingId) {
    const idx = reviewComments.findIndex((c) => c.id === existingId && c.cwd === targetCwd);
    if (idx >= 0) {
      const updated: InlineDiffComment = {
        ...reviewComments[idx]!,
        comment: trimmedComment,
      };
      reviewComments[idx] = updated;
      notifyReviewChanged();
      return updated;
    }
  }

  const cwdCount = reviewComments.filter((c) => c.cwd === targetCwd).length;
  if (cwdCount >= MAX_INLINE_REVIEW_COMMENTS) return null;

  const lineStart = Number.isFinite(anchor.lineStart) && anchor.lineStart > 0
    ? Math.trunc(anchor.lineStart)
    : 0;
  const lineEnd = anchor.lineEnd != null && Number.isFinite(anchor.lineEnd) && anchor.lineEnd > 0
    ? Math.trunc(anchor.lineEnd)
    : undefined;
  const entry: InlineDiffComment = {
    id: `irc-${++commentSeq}`,
    cwd: targetCwd,
    path,
    side: anchor.side,
    lineStart,
    ...(lineEnd !== undefined ? { lineEnd } : {}),
    ...(anchor.hunkHeader ? { hunkHeader: anchor.hunkHeader.trim().slice(0, 180) } : {}),
    codeSnippet: String(anchor.codeSnippet || '').replace(/\r?\n/g, ' ').trim().slice(
      0,
      MAX_COMMENT_SNIPPET_CHARS,
    ),
    comment: trimmedComment,
    createdAt: Date.now(),
  };
  reviewComments.push(entry);
  notifyReviewChanged();
  return entry;
}

export function removeReviewComment(id: string): boolean {
  const before = reviewComments.length;
  reviewComments = reviewComments.filter((c) => c.id !== id);
  if (reviewComments.length !== before) {
    notifyReviewChanged();
    return true;
  }
  return false;
}

export function clearReviewComments(cwd?: string | null): void {
  const targetCwd = normalizeReviewCwd(cwd);
  const before = reviewComments.length;
  reviewComments = reviewComments.filter((c) => c.cwd !== targetCwd);
  if (reviewComments.length !== before) notifyReviewChanged();
}

export function resetInlineReviewForTest(): void {
  commentSeq = 0;
  reviewComments = [];
  notifyReviewChanged();
}

function safeBacktickFence(text: string): string {
  let maxRun = 2;
  const matches = text.match(/`+/g);
  if (matches) {
    for (const m of matches) {
      if (m.length > maxRun) maxRun = m.length;
    }
  }
  return '`'.repeat(maxRun + 1);
}

export function formatCommentAnchorLabel(
  c: Pick<InlineDiffAnchor, 'side' | 'lineStart' | 'hunkHeader'>,
): string {
  if (c.side === 'hunk') {
    if (c.hunkHeader) return c.hunkHeader;
    return c.lineStart > 0 ? `Hunk @ line ${c.lineStart}` : 'Hunk';
  }
  if (c.side === 'old') {
    return c.lineStart > 0 ? `Old line ${c.lineStart}` : 'Removed line';
  }
  return c.lineStart > 0 ? `Line ${c.lineStart}` : 'Line';
}

export function formatInlineReviewPrompt(comments: readonly InlineDiffComment[]): string {
  if (!comments.length) return '';
  const sorted = sortReviewComments(comments.slice());
  const byPath = new Map<string, InlineDiffComment[]>();
  for (const c of sorted) {
    const arr = byPath.get(c.path) ?? [];
    arr.push(c);
    byPath.set(c.path, arr);
  }
  const lines: string[] = ['Please address the following inline diff review comments:'];
  for (const [path, list] of byPath.entries()) {
    lines.push('', `### \`${path}\``);
    for (const c of list) {
      const loc = c.side === 'hunk'
        ? (c.hunkHeader
          ? `**Hunk** (\`${c.hunkHeader}\`)`
          : (c.lineStart > 0 ? `**Hunk** (\`${path}:${c.lineStart}\`)` : '**Hunk**'))
        : c.side === 'old'
        ? (c.lineStart > 0
          ? `**Old line ${c.lineStart}** (\`${path}:${c.lineStart}\`, removed)`
          : '**Removed line**')
        : (c.lineStart > 0 ? `**Line ${c.lineStart}** (\`${path}:${c.lineStart}\`)` : '**Line**');
      lines.push(`- ${loc}:`);
      if (c.codeSnippet && c.side !== 'hunk') {
        const fence = safeBacktickFence(c.codeSnippet);
        lines.push(`  ${fence}`, `  ${c.codeSnippet}`, `  ${fence}`);
      }
      for (const nl of c.comment.split(/\r?\n/)) {
        lines.push(`  ${nl}`);
      }
    }
  }
  return lines.join('\n');
}

export function sendQueuedInlineReview(closeViewer?: () => void, cwd?: string | null): boolean {
  if (appHooks.isHardIncompatibleServer()) return false;
  const targetCwd = normalizeReviewCwd(cwd);
  const comments = getReviewComments(targetCwd);
  if (!comments.length) return false;
  const prompt = formatInlineReviewPrompt(comments);
  if (!prompt) return false;
  closeViewer?.();
  appHooks.dispatchPrompt({ text: prompt });
  clearReviewComments(targetCwd);
  return true;
}

export function computeUncommittedStats(
  gitStatus: GitStatusSummary | null | undefined,
): ChangesPillSummary {
  const files = gitStatus?.files ?? [];
  const seen = new Map<string, { added: number; removed: number }>();
  for (const f of files) {
    const p = normalizeDiffPath(f.path);
    if (!p) continue;
    const prev = seen.get(p);
    const added = Math.max(0, Number(f.added) || 0);
    const removed = Math.max(0, Number(f.removed) || 0);
    if (!prev) {
      seen.set(p, { added, removed });
    } else {
      seen.set(p, { added: Math.max(prev.added, added), removed: Math.max(prev.removed, removed) });
    }
  }
  let totalAdded = 0;
  let totalRemoved = 0;
  for (const v of seen.values()) {
    totalAdded += v.added;
    totalRemoved += v.removed;
  }
  return {
    scope: 'uncommitted',
    fileCount: seen.size,
    added: totalAdded,
    removed: totalRemoved,
    paths: Array.from(seen.keys()),
  };
}

function extractToolEditPaths(tool: ToolTimelineItem, cwd: string): string[] {
  const paths: string[] = [];
  const keys = ['path', 'Path', 'file_path', 'filePath', 'target_file', 'TargetFile', 'file'];
  if (isRecord(tool.rawObj)) {
    for (const key of keys) {
      const cand = tool.rawObj[key];
      if (typeof cand !== 'string' || !cand.trim()) continue;
      const norm = normalizeDiffPath(cand, cwd);
      if (norm && !paths.includes(norm)) paths.push(norm);
    }
  }
  return paths;
}

function parseUnifiedHeaderPath(
  line: string,
  marker: '--- ' | '+++ ',
  stripPrefix: 'a/' | 'b/',
): string {
  const raw = (line.slice(marker.length).split('\t')[0] ?? '').trim();
  if (!raw || raw === '/dev/null') return '';
  return raw.startsWith(stripPrefix) ? raw.slice(stripPrefix.length) : raw;
}

function collectUnifiedDiffDeltas(
  detail: string,
  recordPath: (raw: string, added: number, removed: number, hasDiffLines: boolean) => void,
): void {
  const lines = detail.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  let curPath = '';
  let curAdd = 0;
  let curDel = 0;
  let sawGitHeader = false;
  let inHeader = false;
  let oldRem = 0;
  let newRem = 0;

  const flush = (): void => {
    if (curPath) recordPath(curPath, curAdd, curDel, curAdd > 0 || curDel > 0);
    curPath = '';
    curAdd = 0;
    curDel = 0;
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i] ?? '';
    const boundary = parseDiffFileBoundary(line);
    if (boundary) {
      flush();
      oldRem = 0;
      newRem = 0;
      curPath = boundary.path;
      sawGitHeader = true;
      inHeader = true;
      continue;
    }
    const hunkEndsExactPair = oldRem === 1 && newRem === 1;
    if ((oldRem > 0 || newRem > 0) && !hunkEndsExactPair && isDiffFileHeaderTransition(lines, i)) {
      oldRem = 0;
      newRem = 0;
      sawGitHeader = false;
      inHeader = false;
    }
    if (isDiffHunkHeader(line)) {
      const counts = parseDiffHunkCounts(line);
      oldRem = counts ? counts[0] : Infinity;
      newRem = counts ? counts[1] : Infinity;
      sawGitHeader = false;
      inHeader = false;
      continue;
    }
    const inHunk = oldRem > 0 || newRem > 0;
    if (!inHunk) {
      if (line.startsWith('rename to ') || line.startsWith('copy to ')) {
        const dest = line.slice(line.indexOf(' to ') + 4).trim();
        if (dest) curPath = dest;
        continue;
      }
      if (line.startsWith('--- ')) {
        const p = parseUnifiedHeaderPath(line, '--- ', 'a/');
        if (sawGitHeader) {
          if (!curPath && p) curPath = p;
        } else {
          flush();
          curPath = p;
        }
        inHeader = true;
        continue;
      }
      if (line.startsWith('+++ ')) {
        const p = parseUnifiedHeaderPath(line, '+++ ', 'b/');
        if (sawGitHeader) {
          if (!curPath && p) curPath = p;
          sawGitHeader = false;
        } else {
          if (!inHeader) flush();
          if (p) curPath = p;
        }
        inHeader = false;
        continue;
      }
    }
    if (line.startsWith('+')) {
      if (newRem > 0 && Number.isFinite(newRem)) newRem--;
      if (curPath) curAdd += 1;
    } else if (line.startsWith('-')) {
      if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
      if (curPath) curDel += 1;
    } else if (inHunk && (line.startsWith(' ') || (line === '' && oldRem > 0 && newRem > 0))) {
      if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
      if (newRem > 0 && Number.isFinite(newRem)) newRem--;
    }
  }
  flush();
}

export function computeTurnEditStats(
  items: readonly TimelineItem[],
  cwd: string,
  gitStatus?: GitStatusSummary | null,
): ChangesPillSummary {
  let lastUserIdx = -1;
  for (let i = 0; i < items.length; i++) {
    if (items[i]?.type === 'user') lastUserIdx = i;
  }
  const turnItems = lastUserIdx >= 0 ? items.slice(lastUserIdx + 1) : items;
  const statsByPath = new Map<string, { added: number; removed: number; hasDiffLines: boolean }>();
  const gitLookup = new Map<string, { added: number; removed: number }>();
  for (const gf of gitStatus?.files ?? []) {
    const norm = normalizeDiffPath(gf.path, cwd);
    if (norm) {
      gitLookup.set(norm, {
        added: Math.max(0, Number(gf.added) || 0),
        removed: Math.max(0, Number(gf.removed) || 0),
      });
    }
  }

  const recordPath = (raw: string, added: number, removed: number, hasDiffLines: boolean): void => {
    const p = normalizeDiffPath(raw, cwd);
    if (!p) return;
    const prev = statsByPath.get(p) ?? { added: 0, removed: 0, hasDiffLines: false };
    statsByPath.set(p, {
      added: prev.added + added,
      removed: prev.removed + removed,
      hasDiffLines: prev.hasDiffLines || hasDiffLines,
    });
  };

  for (const item of turnItems) {
    if (item.type !== 'tool') continue;
    const detail = String(item.detail || '');
    if (/(?:^|\n)(?:diff --git |diff --cc |diff --combined |--- |\+\+\+ )/.test(detail)) {
      collectUnifiedDiffDeltas(detail, recordPath);
      continue;
    }

    const kindLow = String(item.kind || '').toLowerCase();
    const isEditTool = kindLow === 'edit' || kindLow === 'write' ||
      EDIT_TOOL_TITLE_RE.test(item.title || '');
    if (!isEditTool) continue;
    for (const p of extractToolEditPaths(item, cwd)) {
      recordPath(p, 0, 0, false);
    }
  }

  let totalAdded = 0;
  let totalRemoved = 0;
  for (const [p, entry] of statsByPath.entries()) {
    if (!entry.hasDiffLines && gitLookup.has(p)) {
      const g = gitLookup.get(p)!;
      totalAdded += g.added;
      totalRemoved += g.removed;
    } else {
      totalAdded += entry.added;
      totalRemoved += entry.removed;
    }
  }

  return {
    scope: 'turn',
    fileCount: statsByPath.size,
    added: totalAdded,
    removed: totalRemoved,
    paths: Array.from(statsByPath.keys()),
  };
}
