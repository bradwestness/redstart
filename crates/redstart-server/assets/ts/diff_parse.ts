import type { DiffFileBoundary, DiffLineRole, SemanticHighlight } from '@rs/types';

export interface DiffModelRow {
  kind: 'hunk' | 'add' | 'del' | 'context' | 'meta';
  oldLine: number | null;
  newLine: number | null;
  sign: string;
  code: string;
  origLineIdx: number | null;
  shiftUtf16: number;
  hunkOldStart?: number;
  hunkOldCount?: number;
  hunkNewStart?: number;
  hunkNewCount?: number;
  hunkLabel?: string;
}

export interface DiffTableModel {
  rows: DiffModelRow[];
  highlight: SemanticHighlight | null;
  lastOldLine: number;
  lastNewLine: number;
  hasStandardHunks: boolean;
  finalHunkIncomplete: boolean;
}

export function isDiffFileBoundary(line: string): boolean {
  return line.startsWith('diff --git ') ||
    line.startsWith('diff --cc ') ||
    line.startsWith('diff --combined ');
}

function parseGitDiffBoundary(rest: string): DiffFileBoundary {
  // Exact symmetric check for `a/<X> b/<X>` handles paths containing `" b/"`.
  if (rest.startsWith('a/') && rest.length >= 7 && (rest.length - 5) % 2 === 0) {
    const pathLen = (rest.length - 5) / 2;
    if (rest.slice(2 + pathLen, 5 + pathLen) === ' b/') {
      const left = rest.slice(2, 2 + pathLen);
      const right = rest.slice(5 + pathLen);
      if (left === right) {
        return { path: left, oldPath: left };
      }
    }
  }
  const match = /^a\/(.+?) b\/(.+)$/.exec(rest);
  if (match && match[1] !== undefined && match[2] !== undefined) {
    return { path: match[2], oldPath: match[1] };
  }
  // Symmetric fallback for `diff.noprefix = true` (`<X> <X>`).
  if (rest.length >= 3 && (rest.length - 1) % 2 === 0) {
    const mid = (rest.length - 1) / 2;
    if (rest[mid] === ' ') {
      const left = rest.slice(0, mid);
      const right = rest.slice(mid + 1);
      if (left === right) {
        return { path: left, oldPath: left };
      }
    }
  }
  return { path: rest.trim(), oldPath: null };
}

export function parseDiffFileBoundary(line: string): DiffFileBoundary | null {
  if (line.startsWith('diff --git ')) {
    return parseGitDiffBoundary(line.slice('diff --git '.length));
  }
  if (line.startsWith('diff --cc ')) {
    return { path: line.slice('diff --cc '.length).trim() || 'diff', oldPath: null };
  }
  if (line.startsWith('diff --combined ')) {
    return { path: line.slice('diff --combined '.length).trim() || 'diff', oldPath: null };
  }
  return null;
}

export function isDiffHunkHeader(line: string): boolean {
  return /^@{2,}(?: |$)/.test(line);
}

export function parseDiffHunkCounts(line: string): [number, number] | null {
  const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
  if (!m) return null;
  const oldC = m[2] !== undefined ? parseInt(m[2], 10) : 1;
  const newC = m[4] !== undefined ? parseInt(m[4], 10) : 1;
  return [oldC, newC];
}

export function isDiffFileHeaderTransition(lines: readonly string[], idx: number): boolean {
  const cur = lines[idx];
  const next = lines[idx + 1];
  const after = lines[idx + 2];
  return cur !== undefined &&
    next !== undefined &&
    after !== undefined &&
    cur.startsWith('--- ') &&
    next.startsWith('+++ ') &&
    /^@{2,} /.test(after);
}

export function classifyDiffLineRoles(lines: readonly string[]): DiffLineRole[] {
  const roles: DiffLineRole[] = new Array(lines.length);
  let oldRem = 0;
  let newRem = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i] ?? '';
    if (
      isDiffFileBoundary(line) ||
      ((oldRem > 0 || newRem > 0) && isDiffFileHeaderTransition(lines, i))
    ) {
      oldRem = 0;
      newRem = 0;
    }
    if (isDiffHunkHeader(line)) {
      const counts = parseDiffHunkCounts(line);
      oldRem = counts ? counts[0] : Infinity;
      newRem = counts ? counts[1] : Infinity;
      roles[i] = 'hunk';
      continue;
    }
    const inHunk = oldRem > 0 || newRem > 0;
    if (!inHunk && (line.startsWith('--- ') || line.startsWith('+++ '))) {
      roles[i] = 'meta';
    } else if (line.startsWith('+')) {
      if (newRem > 0 && Number.isFinite(newRem)) newRem--;
      roles[i] = 'add';
    } else if (line.startsWith('-')) {
      if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
      roles[i] = 'del';
    } else {
      if (inHunk && line.startsWith(' ')) {
        if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
        if (newRem > 0 && Number.isFinite(newRem)) newRem--;
      }
      roles[i] = '';
    }
  }
  return roles;
}

export function parseDiffTableModel(
  lines: readonly string[],
  highlight: SemanticHighlight | null,
  lineIndices: readonly number[] | null,
): DiffTableModel {
  let oldLn = 0;
  let newLn = 0;
  let hunkOldRem = 0;
  let hunkNewRem = 0;
  let lastOldLine = 0;
  let lastNewLine = 0;
  let hasStandardHunks = false;
  const rows: DiffModelRow[] = [];

  for (let idx = 0; idx < lines.length; idx++) {
    const line = lines[idx] ?? '';
    const origLineIdx = Array.isArray(lineIndices) ? (lineIndices[idx] ?? null) : null;
    if (isDiffHunkHeader(line)) {
      const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/.exec(line);
      if (m && m[1] !== undefined && m[3] !== undefined) {
        hasStandardHunks = true;
        oldLn = parseInt(m[1], 10);
        const oldCount = m[2] !== undefined ? parseInt(m[2], 10) : 1;
        newLn = parseInt(m[3], 10);
        const newCount = m[4] !== undefined ? parseInt(m[4], 10) : 1;
        hunkOldRem = oldCount;
        hunkNewRem = newCount;
        if (oldCount === 0) lastOldLine = Math.max(lastOldLine, oldLn);
        if (newCount === 0) lastNewLine = Math.max(lastNewLine, newLn);
        const ctx = (m[5] ?? '').trim();
        const label = ctx ? `Lines ${oldLn} to ${newLn} · ${ctx}` : `Lines ${oldLn} to ${newLn}`;
        rows.push({
          kind: 'hunk',
          oldLine: null,
          newLine: null,
          sign: '',
          code: label,
          origLineIdx,
          shiftUtf16: 0,
          hunkOldStart: oldLn,
          hunkOldCount: oldCount,
          hunkNewStart: newLn,
          hunkNewCount: newCount,
          hunkLabel: label,
        });
      } else {
        hunkOldRem = 0;
        hunkNewRem = 0;
        rows.push({
          kind: 'hunk',
          oldLine: null,
          newLine: null,
          sign: '',
          code: line,
          origLineIdx,
          shiftUtf16: 0,
          hunkLabel: line,
        });
      }
      continue;
    }
    if (line.startsWith('\\ No newline')) {
      rows.push({
        kind: 'meta',
        oldLine: null,
        newLine: null,
        sign: '',
        code: line,
        origLineIdx,
        shiftUtf16: 0,
      });
      continue;
    }
    if (line.startsWith('+')) {
      if (hunkNewRem > 0) hunkNewRem--;
      const curNew = newLn++;
      lastNewLine = curNew;
      rows.push({
        kind: 'add',
        oldLine: null,
        newLine: curNew,
        sign: '+',
        code: line.slice(1),
        origLineIdx,
        shiftUtf16: 1,
      });
    } else if (line.startsWith('-')) {
      if (hunkOldRem > 0) hunkOldRem--;
      const curOld = oldLn++;
      lastOldLine = curOld;
      rows.push({
        kind: 'del',
        oldLine: curOld,
        newLine: null,
        sign: '-',
        code: line.slice(1),
        origLineIdx,
        shiftUtf16: 1,
      });
    } else {
      if (hunkOldRem > 0) hunkOldRem--;
      if (hunkNewRem > 0) hunkNewRem--;
      const hasSp = line.startsWith(' ');
      const curOld = oldLn++;
      const curNew = newLn++;
      lastOldLine = curOld;
      lastNewLine = curNew;
      rows.push({
        kind: 'context',
        oldLine: curOld,
        newLine: curNew,
        sign: ' ',
        code: hasSp ? line.slice(1) : line,
        origLineIdx,
        shiftUtf16: hasSp ? 1 : 0,
      });
    }
  }
  const finalHunkIncomplete = hasStandardHunks && (hunkOldRem > 0 || hunkNewRem > 0);
  return { rows, highlight, lastOldLine, lastNewLine, hasStandardHunks, finalHunkIncomplete };
}
