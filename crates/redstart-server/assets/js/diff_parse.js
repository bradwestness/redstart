function isDiffFileBoundary(line) {
  return line.startsWith('diff --git ')
    || line.startsWith('diff --cc ')
    || line.startsWith('diff --combined ');
}

function parseDiffFileBoundary(line) {
  if (line.startsWith('diff --git ')) {
    const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
    return { path: match ? match[2] : line.replace(/^diff --git\s+/, ''), oldPath: match ? match[1] : null };
  }
  if (line.startsWith('diff --cc ')) {
    return { path: line.slice('diff --cc '.length).trim() || 'diff', oldPath: null };
  }
  if (line.startsWith('diff --combined ')) {
    return { path: line.slice('diff --combined '.length).trim() || 'diff', oldPath: null };
  }
  return null;
}

function isDiffHunkHeader(line) {
  return /^@{2,}(?: |$)/.test(line);
}

function parseDiffHunkCounts(line) {
  const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
  if (!m) return null;
  const oldC = m[2] !== undefined ? parseInt(m[2], 10) : 1;
  const newC = m[4] !== undefined ? parseInt(m[4], 10) : 1;
  return [oldC, newC];
}

function isDiffFileHeaderTransition(lines, idx) {
  return idx + 2 < lines.length
    && lines[idx].startsWith('--- ')
    && lines[idx + 1].startsWith('+++ ')
    && /^@{2,} /.test(lines[idx + 2]);
}

function classifyDiffLineRoles(lines) {
  const roles = new Array(lines.length);
  let oldRem = 0;
  let newRem = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (isDiffFileBoundary(line) || ((oldRem > 0 || newRem > 0) && isDiffFileHeaderTransition(lines, i))) {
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
