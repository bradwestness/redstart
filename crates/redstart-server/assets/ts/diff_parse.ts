import type { DiffFileBoundary, DiffLineRole } from '@rs/types';

export function isDiffFileBoundary(line: string): boolean {
  return line.startsWith('diff --git ') ||
    line.startsWith('diff --cc ') ||
    line.startsWith('diff --combined ');
}

export function parseDiffFileBoundary(line: string): DiffFileBoundary | null {
  if (line.startsWith('diff --git ')) {
    const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
    return {
      path: match?.[2] ?? line.replace(/^diff --git\s+/, ''),
      oldPath: match?.[1] ?? null,
    };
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
