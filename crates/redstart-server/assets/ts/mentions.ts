/** Leading /command and cursor-aware @file mention autocomplete popup. */
import { apiGet } from '@rs/api';
import { $, escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import { appHooks, state } from '@rs/state';

export interface MentionRange {
  start: number;
  end: number;
  query: string;
}
export interface FileAutocompleteMatch {
  kind: 'file';
  path: string;
  name: string;
  dir: string;
  status: string;
  tier: number;
  dirtyRank: number;
}
export interface CommandAutocompleteMatch {
  kind: 'command';
  name: string;
  description: string;
}
export type AutocompleteMatch = FileAutocompleteMatch | CommandAutocompleteMatch;
export interface AutocompleteState {
  slashSelectedIdx: number;
  slashMatches: AutocompleteMatch[];
  activeMentionRange: MentionRange | null;
}

export const autocompleteState: AutocompleteState = {
  slashSelectedIdx: 0,
  slashMatches: [],
  activeMentionRange: null,
};
let mentionSearchTimer: ReturnType<typeof setTimeout> | null = null;
let mentionRemoteCache: { cwd: string; query: string; files: string[] } = {
  cwd: '',
  query: '',
  files: [],
};

export function resetMentionsForTest(): void {
  autocompleteState.slashSelectedIdx = 0;
  autocompleteState.slashMatches = [];
  autocompleteState.activeMentionRange = null;
  if (mentionSearchTimer !== null) {
    clearTimeout(mentionSearchTimer);
    mentionSearchTimer = null;
  }
  mentionRemoteCache = { cwd: '', query: '', files: [] };
}

export function isMentionBoundaryChar(ch: string): boolean {
  return !ch || /\s/.test(ch) || ch === '(' || ch === '[' || ch === '"' || ch === "'";
}

export function findActiveFileMention(val: string, caret?: number | null): MentionRange | null {
  const pos = typeof caret === 'number' && Number.isInteger(caret)
    ? Math.max(0, Math.min(caret, val.length))
    : val.length;
  for (let i = pos - 1; i >= 0; i -= 1) {
    const ch = val[i];
    if (ch === undefined || /\s/.test(ch)) break;
    if (ch === '@') {
      if (!isMentionBoundaryChar(i > 0 ? (val[i - 1] ?? '') : '')) return null;
      const query = val.slice(i + 1, pos);
      return query.includes('@') ? null : { start: i, end: pos, query };
    }
  }
  return null;
}

export function isFuzzySubsequence(needle: string, haystack: string): boolean {
  let ni = 0;
  for (let hi = 0; hi < haystack.length && ni < needle.length; hi += 1) {
    if (haystack[hi] === needle[ni]) ni += 1;
  }
  return ni === needle.length;
}

export function buildDirtyFileMap(): Map<string, string> {
  const map = new Map<string, string>();
  for (const f of state.gitStatus?.files || []) {
    const norm = String(f.path || '').replace(/\\/g, '/');
    if (norm) map.set(norm, (f.status || 'M').trim());
  }
  return map;
}

export function rankWorkspaceFiles(
  rawQuery: string,
  extraFiles: readonly string[] = [],
): FileAutocompleteMatch[] {
  const q = String(rawQuery || '').trim().toLowerCase();
  const dirtyMap = buildDirtyFileMap();
  const seen = new Set<string>();
  const pool: string[] = [];
  for (const raw of (state.wsFiles || []).concat(extraFiles || [], Array.from(dirtyMap.keys()))) {
    const norm = String(raw || '').replace(/\\/g, '/').replace(/^\/+/, '');
    if (norm && !seen.has(norm)) {
      seen.add(norm);
      pool.push(norm);
    }
  }
  const scored: FileAutocompleteMatch[] = [];
  for (const path of pool) {
    const low = path.toLowerCase();
    const slash = low.lastIndexOf('/');
    const base = slash >= 0 ? low.slice(slash + 1) : low;
    const isDirty = dirtyMap.has(path);
    const tier = !q
      ? (isDirty ? 0 : 1)
      : base.startsWith(q)
      ? 0
      : base.includes(q)
      ? 1
      : low.startsWith(q)
      ? 2
      : low.includes(q)
      ? 3
      : q.length >= 2 && isFuzzySubsequence(q, low)
      ? 4
      : -1;
    if (tier >= 0) {
      scored.push({
        kind: 'file',
        path,
        name: slash >= 0 ? path.slice(slash + 1) : path,
        dir: slash >= 0 ? path.slice(0, slash + 1) : '',
        status: dirtyMap.get(path) || '',
        tier,
        dirtyRank: isDirty ? 0 : 1,
      });
    }
  }
  scored.sort((a, b) =>
    a.tier - b.tier || a.dirtyRank - b.dirtyRank || a.path.length - b.path.length ||
    a.path.localeCompare(b.path)
  );
  return scored.slice(0, 10);
}

export function scheduleRemoteMentionSearch(query: string): void {
  const q = String(query || '').trim();
  if (q.length < 2) return;
  if (mentionRemoteCache.cwd === state.cwd && mentionRemoteCache.query === q) return;
  if (mentionSearchTimer !== null) clearTimeout(mentionSearchTimer);
  const reqCwd = state.cwd;
  mentionSearchTimer = setTimeout(async () => {
    mentionSearchTimer = null;
    try {
      const res = await apiGet<unknown>(
        `/workspace/files?cwd=${encodeURIComponent(reqCwd)}&q=${encodeURIComponent(q)}&limit=30`,
      );
      if (state.cwd !== reqCwd) return;
      const files = isRecord(res) && Array.isArray(res.files)
        ? res.files.filter((f): f is string => typeof f === 'string')
        : [];
      mentionRemoteCache = { cwd: reqCwd, query: q, files };
      const inp = $<HTMLTextAreaElement>('rs-prompt-input');
      const cur = inp ? findActiveFileMention(inp.value || '', inp.selectionStart) : null;
      if (cur && cur.query.trim() === q) renderSlashPopup();
    } catch {
      /* ignore remote search errors */
    }
  }, 140);
}

export function acceptSlashMatch(idx: number): boolean {
  const item = autocompleteState.slashMatches[idx];
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  if (!item || !inp) return false;
  if (item.kind === 'file' && autocompleteState.activeMentionRange) {
    const val = inp.value || '';
    const before = val.slice(0, autocompleteState.activeMentionRange.start);
    const after = val.slice(autocompleteState.activeMentionRange.end);
    const inserted = `@${item.path}${after.startsWith(' ') ? '' : ' '}`;
    inp.value = `${before}${inserted}${after}`;
    const nextPos = before.length + inserted.length;
    inp.focus();
    try {
      inp.setSelectionRange(nextPos, nextPos);
    } catch {
      /* ignore selection errors */
    }
    appHooks.markNudgeUsed('file_mentions');
    renderSlashPopup();
    return true;
  }
  inp.value = `${item.name} `;
  inp.focus();
  appHooks.markNudgeUsed('slash_commands');
  renderSlashPopup();
  return true;
}

export function hideAutocompletePopup(popup: HTMLElement | null): void {
  autocompleteState.slashMatches = [];
  autocompleteState.slashSelectedIdx = 0;
  autocompleteState.activeMentionRange = null;
  if (popup) {
    popup.hidden = true;
    popup.innerHTML = '';
  }
}

export function renderAutocompleteItems(popup: HTMLElement, matches: AutocompleteMatch[]): void {
  autocompleteState.slashMatches = matches;
  if (!matches.length) {
    hideAutocompletePopup(popup);
    return;
  }
  if (autocompleteState.slashSelectedIdx >= matches.length) autocompleteState.slashSelectedIdx = 0;
  popup.hidden = false;
  popup.innerHTML = '';
  matches.forEach((item, idx) => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'rs-slash-item' + (idx === autocompleteState.slashSelectedIdx ? ' active' : '');
    if (item.kind === 'file') {
      const badge = item.status
        ? `<span class="rs-mention-badge">${escapeHtml(item.status)}</span>`
        : '';
      const dirSpan = item.dir
        ? `<span class="rs-muted rs-mono rs-mention-dir">${escapeHtml(item.dir)}</span>`
        : '';
      btn.title = item.path;
      btn.innerHTML = `<span class="rs-mention-icon">${
        lucideSvg('file', 13)
      }</span><span class="rs-mono" style="color:var(--rs-accent);font-weight:600;flex-shrink:0;">${
        escapeHtml(item.name)
      }</span>${dirSpan}${badge}`;
    } else {
      btn.innerHTML = `<span class="rs-mono" style="color:var(--rs-accent);font-weight:600;">${
        escapeHtml(item.name)
      }</span><span class="rs-muted" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
        escapeHtml(item.description)
      }</span>`;
    }
    btn.onmousedown = (ev: MouseEvent) => {
      ev.preventDefault();
      acceptSlashMatch(idx);
    };
    popup.appendChild(btn);
  });
  const activeEl = popup.querySelector<HTMLElement>('.rs-slash-item.active');
  if (activeEl && typeof activeEl.scrollIntoView === 'function') {
    activeEl.scrollIntoView({ block: 'nearest' });
  }
}

export function renderSlashPopup(): void {
  const popup = $('rs-slash-popup');
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  if (!popup || !inp) return;
  const val = inp.value || '';

  // 1. Leading /command autocomplete (Redstart local TUI commands + agent-advertised commands)
  const merged = appHooks.getMergedSlashCommands();
  const allCommands = merged.length > 0 ? merged : state.slashCommands || [];
  if (val.startsWith('/') && !val.includes(' ') && !val.includes('\n') && allCommands.length) {
    autocompleteState.activeMentionRange = null;
    const q = val.trim().toLowerCase();
    const qBare = q.slice(1);
    const prefix = allCommands.filter((c) => c.name.toLowerCase().startsWith(q));
    const substr = qBare
      ? allCommands.filter((c) =>
        !c.name.toLowerCase().startsWith(q) && c.name.toLowerCase().includes(qBare)
      )
      : [];
    renderAutocompleteItems(
      popup,
      prefix.concat(substr).slice(0, 10).map((c): CommandAutocompleteMatch => ({
        kind: 'command',
        name: c.name,
        description: c.description || '',
      })),
    );
    return;
  }

  // 2. Cursor-aware @file mention autocomplete
  const mention = findActiveFileMention(val, inp.selectionStart);
  if (!mention) {
    hideAutocompletePopup(popup);
    return;
  }
  autocompleteState.activeMentionRange = mention;
  const extra =
    mentionRemoteCache.cwd === state.cwd && mentionRemoteCache.query === mention.query.trim()
      ? mentionRemoteCache.files
      : [];
  const matches = rankWorkspaceFiles(mention.query, extra);
  if (mention.query.trim().length >= 2 && matches.length < 8) {
    scheduleRemoteMentionSearch(mention.query);
  }
  renderAutocompleteItems(popup, matches);
}

appHooks.renderSlashPopup = renderSlashPopup;
