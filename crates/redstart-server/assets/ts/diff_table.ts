/** Unified diff file splitting and structured HTML diff/commit rendering. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import {
  renderDiffCountsHtml,
  renderDiffstatBlocksHtml,
  renderGitFileIconHtml,
  renderLeadingPathHtml,
} from '@rs/git_visuals';
import {
  classifyDiffLineRoles,
  isDiffFileHeaderTransition,
  isDiffHunkHeader,
  parseDiffFileBoundary,
  parseDiffHunkCounts,
} from '@rs/diff_parse';
import { renderSemanticLineHtml } from '@rs/highlight';
import type { ParsedDiffFile, SemanticHighlight } from '@rs/types';

export interface CommitFileStat {
  path: string;
  added: number;
  removed: number;
  binary?: boolean;
  status?: string;
  old_path?: string;
}

export interface GitCommitDetailResponse {
  path?: string;
  diff?: string;
  truncated?: boolean;
  hash?: string;
  short_hash?: string;
  parents?: string[];
  author?: string;
  author_email?: string;
  timestamp?: number;
  subject?: string;
  body?: string;
  files?: CommitFileStat[];
  highlight?: SemanticHighlight | null;
}

export function authorInitials(name: string | null | undefined): string {
  const parts = String(name || '?').trim().split(/\s+/).filter(Boolean);
  const first = parts[0];
  if (!first) return '?';
  if (parts.length === 1) return first.slice(0, 2).toUpperCase();
  const last = parts[parts.length - 1] ?? '';
  return ((first[0] ?? '') + (last[0] ?? '')).toUpperCase();
}

export function parseUnifiedDiffFiles(rawDiff: string | null | undefined): ParsedDiffFile[] {
  const raw = String(rawDiff || '');
  if (!raw.trim()) return [];
  const lines = raw.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const files: ParsedDiffFile[] = [];
  let current: ParsedDiffFile | null = null;
  let oldRem = 0;
  let newRem = 0;

  for (let lineIdx = 0; lineIdx < lines.length; lineIdx++) {
    const line = lines[lineIdx] ?? '';
    const boundary = parseDiffFileBoundary(line);
    if (boundary) {
      if (current) files.push(current);
      current = {
        path: boundary.path,
        oldPath: boundary.oldPath,
        badge: '',
        lines: [],
        lineIndices: [],
        added: 0,
        removed: 0,
      };
      oldRem = 0;
      newRem = 0;
      continue;
    }
    if (!current) {
      if (!line && lineIdx === lines.length - 1) continue;
      current = {
        path: 'diff',
        oldPath: null,
        badge: '',
        lines: [],
        lineIndices: [],
        added: 0,
        removed: 0,
      };
    }
    if ((oldRem > 0 || newRem > 0) && isDiffFileHeaderTransition(lines, lineIdx)) {
      oldRem = 0;
      newRem = 0;
    }
    if (isDiffHunkHeader(line)) {
      const counts = parseDiffHunkCounts(line);
      oldRem = counts ? counts[0] : Infinity;
      newRem = counts ? counts[1] : Infinity;
      current.lines.push(line);
      current.lineIndices.push(lineIdx);
      continue;
    }
    const inHunk = oldRem > 0 || newRem > 0;
    if (!inHunk) {
      if (line.startsWith('new file mode ')) {
        current.badge = 'added';
        continue;
      }
      if (line.startsWith('deleted file mode ')) {
        current.badge = 'deleted';
        continue;
      }
      if (line.startsWith('rename from ')) {
        current.badge = 'renamed';
        const oldPath = line.slice('rename from '.length);
        if (oldPath) current.oldPath = oldPath;
        continue;
      }
      if (line.startsWith('rename to ')) {
        current.badge = 'renamed';
        const newPath = line.slice('rename to '.length);
        if (newPath) current.path = newPath;
        continue;
      }
      if (line.startsWith('copy from ')) {
        current.badge = 'copied';
        const oldPath = line.slice('copy from '.length);
        if (oldPath) current.oldPath = oldPath;
        continue;
      }
      if (line.startsWith('copy to ')) {
        current.badge = 'copied';
        const newPath = line.slice('copy to '.length);
        if (newPath) current.path = newPath;
        continue;
      }
      if (line.startsWith('Binary files ') || line.startsWith('GIT binary patch')) {
        current.badge = 'binary';
        current.lines.push(line);
        current.lineIndices.push(lineIdx);
        continue;
      }
      if (
        line.startsWith('index ') ||
        line.startsWith('mode ') ||
        line.startsWith('--- ') ||
        line.startsWith('+++ ') ||
        line.startsWith('old mode ') ||
        line.startsWith('new mode ') ||
        line.startsWith('similarity index ') ||
        line.startsWith('dissimilarity index ')
      ) {
        continue;
      }
    }
    if (!line && lineIdx === lines.length - 1) continue;
    if (line.startsWith('+')) {
      if (newRem > 0 && Number.isFinite(newRem)) newRem--;
      current.added++;
    } else if (line.startsWith('-')) {
      if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
      current.removed++;
    } else if (inHunk && line.startsWith(' ')) {
      if (oldRem > 0 && Number.isFinite(oldRem)) oldRem--;
      if (newRem > 0 && Number.isFinite(newRem)) newRem--;
    }
    current.lines.push(line);
    current.lineIndices.push(lineIdx);
  }
  if (current) files.push(current);
  return files;
}

export function renderDiffCellCode(
  text: string,
  highlight: SemanticHighlight | null | undefined,
  origLineIdx: number | null | undefined,
  shiftUtf16 = 0,
): string {
  const spans = highlight && Array.isArray(highlight.lines) && origLineIdx != null &&
      origLineIdx >= 0
    ? highlight.lines[origLineIdx]
    : null;
  if (spans) {
    return renderSemanticLineHtml(text || ' ', spans, shiftUtf16);
  }
  return escapeHtml(text || ' ');
}

function renderPlainDiffLinesHtml(raw: string): string {
  const lines = raw.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const roles = classifyDiffLineRoles(lines);
  return lines
    .map((line, idx) => {
      const r = roles[idx];
      const cls = r === 'add' || r === 'del' || r === 'hunk' ? r : '';
      return `<span class="rs-diff-line ${cls}">${escapeHtml(line || ' ')}</span>`;
    })
    .join('');
}

export function renderStructuredDiffTable(
  patchLines: readonly string[] | string | null | undefined,
  highlight: SemanticHighlight | null = null,
  lineIndices: readonly number[] | null = null,
): string {
  const lines = Array.isArray(patchLines) ? patchLines : String(patchLines || '').split('\n');
  const hasHunk = lines.some((l) => /^@{2,} /.test(l));
  if (!hasHunk) {
    if (highlight && Array.isArray(highlight.lines) && Array.isArray(lineIndices)) {
      const rendered = lines
        .map((line, idx) => {
          let cls = '';
          if (line.startsWith('+') && !line.startsWith('+++ ')) cls = 'add';
          else if (line.startsWith('-') && !line.startsWith('--- ')) cls = 'del';
          else if (line.startsWith('@@')) cls = 'hunk';
          const origIdx = lineIndices[idx];
          const spans = origIdx !== undefined ? highlight.lines[origIdx] : undefined;
          return `<span class="rs-diff-line ${cls}">${
            spans ? renderSemanticLineHtml(line || ' ', spans, 0) : escapeHtml(line || ' ')
          }</span>`;
        })
        .join('');
      return `<pre style="padding:0.55rem 0;margin:0;overflow:auto;font-size:0.78rem;">${
        rendered || escapeHtml('(no text changes)')
      }</pre>`;
    }
    return `<pre style="padding:0.55rem 0;margin:0;overflow:auto;font-size:0.78rem;">${
      renderPlainDiffLinesHtml(lines.join('\n') || '(no text changes)')
    }</pre>`;
  }

  let oldLn = 0;
  let newLn = 0;
  const rows: string[] = [];
  for (let idx = 0; idx < lines.length; idx++) {
    const line = lines[idx] ?? '';
    const origIdx = Array.isArray(lineIndices) ? (lineIndices[idx] ?? null) : null;
    if (isDiffHunkHeader(line)) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
      if (m && m[1] !== undefined && m[2] !== undefined) {
        oldLn = parseInt(m[1], 10);
        newLn = parseInt(m[2], 10);
        const ctx = (m[3] ?? '').trim();
        const label = ctx ? `Lines ${oldLn} → ${newLn} · ${ctx}` : `Lines ${oldLn} → ${newLn}`;
        rows.push(
          `<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${
            escapeHtml(label)
          }</td></tr>`,
        );
      } else {
        rows.push(
          `<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${
            escapeHtml(line)
          }</td></tr>`,
        );
      }
      continue;
    }
    if (line.startsWith('\\ No newline')) {
      rows.push(
        `<tr class="rs-diff-tr"><td class="rs-diff-ln"></td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${
          escapeHtml(line)
        }</td></tr>`,
      );
      continue;
    }
    if (line.startsWith('+')) {
      rows.push(
        `<tr class="rs-diff-tr add"><td class="rs-diff-ln"></td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign">+</td><td class="rs-diff-code">${
          renderDiffCellCode(line.slice(1), highlight, origIdx, 1)
        }</td></tr>`,
      );
    } else if (line.startsWith('-')) {
      rows.push(
        `<tr class="rs-diff-tr del"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign">-</td><td class="rs-diff-code">${
          renderDiffCellCode(line.slice(1), highlight, origIdx, 1)
        }</td></tr>`,
      );
    } else {
      const hasSp = line.startsWith(' ');
      const content = hasSp ? line.slice(1) : line;
      rows.push(
        `<tr class="rs-diff-tr"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${
          renderDiffCellCode(content, highlight, origIdx, hasSp ? 1 : 0)
        }</td></tr>`,
      );
    }
  }
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table"><tbody>${
    rows.join('')
  }</tbody></table></div>`;
}

function renderRenameNoteHtml(oldPath: string, copied = false): string {
  const safeOld = escapeHtml(oldPath);
  const verb = copied ? 'Copied' : 'Renamed';
  return `<span class="rs-diff-rename-note" title="${verb} from ${safeOld}"><span class="rs-diff-rename-prefix">from</span><span class="rs-diff-rename-path"><bdi>${safeOld}</bdi></span></span>`;
}

export function renderCommitDetailHtml(
  data: GitCommitDetailResponse,
  fallbackHash: string,
): string {
  const shortHash = data.short_hash || (data.hash || fallbackHash).slice(0, 7);
  const when = data.timestamp ? new Date(data.timestamp * 1000).toLocaleString() : '';
  const statsList = Array.isArray(data.files) ? data.files : [];
  const totalAdded = statsList.reduce((acc, f) => acc + (f.added || 0), 0);
  const totalRemoved = statsList.reduce((acc, f) => acc + (f.removed || 0), 0);
  const statByPath = new Map(statsList.map((f) => [f.path, f]));
  const parents = data.parents ?? [];

  const parentsHtml = parents.length
    ? `<span>Parents: ${
      parents
        .map(
          (p) =>
            `<button type="button" class="rs-hash-btn rs-parent-commit" data-hash="${
              escapeHtml(p)
            }" title="Open parent commit ${escapeHtml(p)}">${escapeHtml(p.slice(0, 7))}</button>`,
        )
        .join(' ')
    }</span>`
    : '';

  const parsedFiles = parseUnifiedDiffFiles(data.diff || '');
  const parsedIdxByPath = new Map<string, number>();
  parsedFiles.forEach((pf, idx) => {
    if (!parsedIdxByPath.has(pf.path)) parsedIdxByPath.set(pf.path, idx);
  });

  const filesSummaryHtml = statsList.length
    ? `<div class="rs-commit-files">${
      statsList
        .map(
          (f) => {
            const st = f.status || (f.added > 0 && f.removed === 0 ? 'A' : 'M');
            const tip = f.old_path ? `${f.old_path} → ${f.path}` : f.path;
            const targetIdx = parsedIdxByPath.get(f.path);
            const idxAttr = targetIdx !== undefined ? ` data-file-idx="${targetIdx}"` : ' disabled';
            return `<button type="button" class="rs-file-pill"${idxAttr} title="${
              escapeHtml(tip)
            }">${renderGitFileIconHtml(st, 13)}${
              renderLeadingPathHtml(f.path)
            }<span class="rs-file-stats">${
              renderDiffCountsHtml(f.added, f.removed, Boolean(f.binary))
            }</span></button>`;
          },
        )
        .join('')
    }</div>`
    : '';

  const emailHtml = data.author_email
    ? `<span class="rs-muted">&lt;${escapeHtml(data.author_email)}&gt;</span>`
    : '';
  const summaryStatsHtml = statsList.length
    ? `<span class="rs-git-summary-stats">${statsList.length} file${
      statsList.length === 1 ? '' : 's'
    } · ${renderDiffCountsHtml(totalAdded, totalRemoved)} ${
      renderDiffstatBlocksHtml(totalAdded, totalRemoved)
    }</span>`
    : '';
  const headerCard = `<div class="rs-commit-card">
    <h4 class="rs-commit-subject">${escapeHtml(data.subject || shortHash)}</h4>
    ${data.body ? `<pre class="rs-commit-body">${escapeHtml(data.body)}</pre>` : ''}
    <div class="rs-commit-meta">
      <span class="rs-commit-author"><span class="rs-avatar">${
    escapeHtml(authorInitials(data.author))
  }</span><strong>${escapeHtml(data.author || 'Unknown')}</strong>${emailHtml}</span>
      ${when ? `<span>${escapeHtml(when)}</span>` : ''}
      <button type="button" class="rs-hash-btn" id="rs-copy-commit-hash" title="Copy full commit hash">${
    escapeHtml(shortHash)
  } ${lucideSvg('copy', 12)}</button>
      ${parentsHtml}
      ${summaryStatsHtml}
      <span class="rs-muted rs-mono" id="rs-viewed-progress" style="margin-left:auto;font-size:0.74rem;"></span>
    </div>
    ${filesSummaryHtml}
  </div>`;

  const commitScope = `commit:${data.hash || fallbackHash}`;
  const diffsHtml = parsedFiles.length
    ? parsedFiles
      .map((f, idx) => {
        const st = statByPath.get(f.path);
        const added = st ? st.added : f.added;
        const removed = st ? st.removed : f.removed;
        const badge = f.badge || (st && st.binary ? 'binary' : '');
        const statusCode = st?.status ||
          (badge === 'added'
            ? 'A'
            : badge === 'deleted'
            ? 'D'
            : badge === 'renamed'
            ? 'R'
            : badge === 'copied'
            ? 'C'
            : 'M');
        const oldPath = st?.old_path || (f.oldPath && f.oldPath !== f.path ? f.oldPath : null);
        const renameNote = oldPath
          ? renderRenameNoteHtml(oldPath, statusCode === 'C' || badge === 'copied')
          : '';
        const countsHtml = renderDiffCountsHtml(added, removed, badge === 'binary');
        const histIcon = lucideSvg('history', 13);
        const copyIcon = lucideSvg('copy', 13);
        const ePath = escapeHtml(f.path);
        const viewedKey = escapeHtml(`${commitScope}:${f.path}`);
        const tip = oldPath ? `${oldPath} → ${f.path}` : f.path;
        return `<details open class="rs-diff-file" id="rs-diff-file-${idx}">
          <summary class="rs-diff-file-hdr">
            <span class="rs-diff-file-hdr-left" title="${escapeHtml(tip)}">${
          renderGitFileIconHtml(statusCode, 14)
        }${renderLeadingPathHtml(f.path)}${renameNote}</span>
            <span class="rs-file-stats">
              ${countsHtml}
              <button type="button" class="rs-mini-icon-btn rs-copy-path-btn" data-copy-path="${ePath}" aria-label="Copy path" title="Copy path">${copyIcon}</button>
              <button type="button" class="rs-mini-icon-btn rs-diff-file-hist" data-path="${ePath}" aria-label="File git history" title="File git history">${histIcon}</button>
              <label class="rs-viewed-toggle" title="Mark file as viewed"><input type="checkbox" class="rs-viewed-cb" data-viewed-key="${viewedKey}"><span>Viewed</span></label>
            </span>
          </summary>
          ${renderStructuredDiffTable(f.lines, data.highlight ?? null, f.lineIndices)}
        </details>`;
      })
      .join('')
    : '<div class="rs-muted">No diff hunks in this commit.</div>';

  const truncNote = data.truncated
    ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated at 128 KB.</div>'
    : '';
  return headerCard + diffsHtml + truncNote;
}

export function renderWorkingTreeDiffHtml(
  rawDiff: string | null | undefined,
  highlight: SemanticHighlight | null = null,
  truncated = false,
): string {
  const parsedFiles = parseUnifiedDiffFiles(rawDiff || '');
  const diffHtml = parsedFiles.length
    ? parsedFiles
      .map((f) => {
        const statusCode = f.badge === 'added'
          ? 'A'
          : f.badge === 'deleted'
          ? 'D'
          : f.badge === 'renamed'
          ? 'R'
          : f.badge === 'copied'
          ? 'C'
          : 'M';
        const oldPath = f.oldPath && f.oldPath !== f.path ? f.oldPath : null;
        const oldNote = oldPath ? renderRenameNoteHtml(oldPath, f.badge === 'copied') : '';
        const countsHtml = renderDiffCountsHtml(f.added, f.removed, f.badge === 'binary');
        const tableHtml = renderStructuredDiffTable(f.lines, highlight, f.lineIndices);
        const tip = oldPath ? `${oldPath} → ${f.path}` : f.path;
        return `<div class="rs-diff-file"><div class="rs-diff-file-hdr"><span class="rs-diff-file-hdr-left" title="${
          escapeHtml(tip)
        }">${renderGitFileIconHtml(statusCode, 14)}${
          renderLeadingPathHtml(f.path)
        }${oldNote}</span><span class="rs-file-stats">${countsHtml}</span></div>${tableHtml}</div>`;
      })
      .join('')
    : '<div class="rs-muted">No uncommitted diff for this file.</div>';
  return diffHtml +
    (truncated
      ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated.</div>'
      : '');
}
