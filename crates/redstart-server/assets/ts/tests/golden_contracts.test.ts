import {
  computeHiddenRows,
  foldLabelForKind,
  mapDiffFoldsToUnifiedRows,
  normalizeClientFolds,
} from '@rs/code_fold';
import {
  classifyDiffLineRoles,
  isDiffFileBoundary,
  isDiffHunkHeader,
  parseDiffFileBoundary,
  parseDiffHunkCounts,
  parseDiffTableModel,
} from '@rs/diff_parse';
import { healStreamingMarkdown, splitFrozenMarkdownPrefix } from '@rs/markdown_stream_heal';
import { pickRecommendedHostForRepo, type UnifiedLaunchRepo } from '@rs/smart_launch';
import { advanceStreamRevealLength } from '@rs/stream_smooth';
import { computeSmoothScrollStepPx } from '@rs/timeline_scroll';
import {
  filterUnifiedSessions,
  folderNameFromCwd,
  formatShortAge,
  formatUnifiedSessionTitle,
  isUnifiedSessionLive,
  partitionUnifiedLiveRecent,
  type UnifiedFilterTab,
  unifiedSessionLiveRank,
  type UnifiedSessionRecord,
} from '@rs/unified_menu_logic';
import { assertDeepEqual as assertEquals } from './assert.ts';

function loadFixture<T>(name: string): T {
  const url = new URL(`../../../../redstart-protocol/tests/fixtures/${name}`, import.meta.url);
  return JSON.parse(Deno.readTextFileSync(url)) as T;
}

interface UnifiedMenuFixture {
  live_rank_cases: Array<{
    has_active_turn: boolean;
    live_state: string | null;
    expected_rank: number;
    expected_live: boolean;
  }>;
  folder_name_cases: Array<{ cwd: string | null; expected: string }>;
  title_cases: Array<
    { title: string | null; cwd: string | null; session_id: string; expected: string }
  >;
  short_age_cases: Array<{ epoch_secs: number; now_ms: number; expected: string }>;
  recommended_host_cases: Array<{
    locations: Array<{ host_id: string; score: number; agents: string[] }>;
    preferred_agent_id: string | null;
    expected_host_id: string | null;
  }>;
  sessions: Array<{
    host_id: string;
    host_name: string;
    is_self: boolean;
    agent_id: string;
    agent_label: string;
    session_id: string;
    title: string | null;
    cwd: string | null;
    updated_at: number;
    pinned: boolean;
    archived: boolean;
    has_active_turn: boolean;
    live_state: string | null;
  }>;
  filter_sort_cases: Array<{
    name: string;
    filters: {
      tab: UnifiedFilterTab;
      host_id: string | null;
      agent_id: string | null;
      include_archived: boolean;
    };
    recent_limit?: number;
    active_session_id?: string | null;
    active_agent_id?: string | null;
    query: string;
    snippets: Record<string, string>;
    expected_ids: string[];
    expected_show_dividers: boolean;
    expected_live_ids: string[];
    expected_recent_ids: string[];
  }>;
}

interface DiffAndFoldFixture {
  boundary_cases: Array<{
    line: string;
    is_boundary: boolean;
    path: string | null;
    old_path: string | null;
  }>;
  hunk_header_cases: Array<{
    line: string;
    is_hunk: boolean;
    old_start: number | null;
    old_count: number | null;
    new_start: number | null;
    new_count: number | null;
    label: string | null;
  }>;
  classify_cases: Array<{
    name: string;
    lines: string[];
    expected_roles: string[];
  }>;
  structured_rows_cases: Array<{
    name: string;
    lines: string[];
    orig_indices: number[];
    expected_has_standard_hunks: boolean;
    expected_final_hunk_incomplete: boolean;
    expected_last_old_line: number;
    expected_last_new_line: number;
    expected_rows: Array<{
      kind: string;
      old_line: number | null;
      new_line: number | null;
      sign: string;
      code: string;
      shift_utf16: number;
      hunk_old_start?: number;
      hunk_old_count?: number;
      hunk_new_start?: number;
      hunk_new_count?: number;
    }>;
  }>;
  fold_normalize_cases: Array<{
    name: string;
    row_count: number;
    raw_folds: number[][];
    expected: number[][];
  }>;
  fold_rebase_cases: Array<{
    name: string;
    raw_folds: number[][];
    orig_indices: (number | null)[];
    expected: number[][];
  }>;
  fold_visibility_cases: Array<{
    name: string;
    row_count: number;
    folds: number[][];
    collapsed_starts: number[];
    expected_hidden: boolean[];
  }>;
  fold_label_cases: Array<{ hidden_count: number; kind: number; expected: string }>;
}

Deno.test('golden contract: unified_menu_golden.json matches Web TS', () => {
  const fixture = loadFixture<UnifiedMenuFixture>('unified_menu_golden.json');

  for (const c of fixture.live_rank_cases) {
    const rec: UnifiedSessionRecord = {
      host_id: 'h',
      host_name: 'h',
      host_web_url: '',
      host_ws_url: '',
      is_self: true,
      agent_id: 'agy',
      agent_label: 'Agy',
      session_id: 's',
      updated_at: 1,
      pinned: false,
      archived: false,
      active_turn: c.has_active_turn
        ? { agent_id: 'agy', session_id: 's', label: 'Running' }
        : null,
      live_state: c.live_state,
    };
    assertEquals(unifiedSessionLiveRank(rec), c.expected_rank);
    assertEquals(isUnifiedSessionLive(rec), c.expected_live);
  }

  for (const c of fixture.folder_name_cases) {
    assertEquals(folderNameFromCwd(c.cwd), c.expected);
  }

  for (const c of fixture.title_cases) {
    assertEquals(formatUnifiedSessionTitle(c.title, c.cwd, c.session_id), c.expected);
  }

  for (const c of fixture.short_age_cases) {
    assertEquals(formatShortAge(c.epoch_secs, c.now_ms), c.expected);
  }

  for (const c of fixture.recommended_host_cases) {
    const repo: UnifiedLaunchRepo = {
      key: 'git:example/repo',
      name: 'repo',
      recommended_host_id: '',
      locations: c.locations.map((l) => ({
        host_id: l.host_id,
        host_name: l.host_id,
        is_self: false,
        path: '/repo',
        online: true,
        can_wake: false,
        role: 'host',
        score: l.score,
        agents: l.agents,
      })),
    };
    const picked = pickRecommendedHostForRepo(repo, c.preferred_agent_id);
    assertEquals(picked?.host_id ?? null, c.expected_host_id);
  }

  const records: UnifiedSessionRecord[] = fixture.sessions.map((s) => ({
    host_id: s.host_id,
    host_name: s.host_name,
    host_web_url: '',
    host_ws_url: '',
    is_self: s.is_self,
    agent_id: s.agent_id,
    agent_label: s.agent_label,
    session_id: s.session_id,
    title: s.title,
    cwd: s.cwd,
    updated_at: s.updated_at,
    pinned: s.pinned,
    archived: s.archived,
    active_turn: s.has_active_turn
      ? { agent_id: s.agent_id, session_id: s.session_id, label: 'Running' }
      : null,
    live_state: s.live_state,
  }));

  for (const c of fixture.filter_sort_cases) {
    const filtered = filterUnifiedSessions(
      records,
      {
        tab: c.filters.tab,
        hostId: c.filters.host_id,
        agentId: c.filters.agent_id,
        includeArchived: c.filters.include_archived,
      },
      c.query,
      c.snippets,
      {
        recentLimit: c.recent_limit,
        activeSessionId: c.active_session_id,
        activeAgentId: c.active_agent_id,
      },
    );
    assertEquals(
      filtered.map((s) => s.session_id),
      c.expected_ids,
      c.name,
    );
    const part = partitionUnifiedLiveRecent(filtered, c.filters.tab);
    assertEquals(part.showDividers, c.expected_show_dividers, `${c.name} dividers`);
    assertEquals(
      part.live.map((s) => s.session_id),
      c.expected_live_ids,
      `${c.name} live`,
    );
    assertEquals(
      part.recent.map((s) => s.session_id),
      c.expected_recent_ids,
      `${c.name} recent`,
    );
  }
});

Deno.test('golden contract: diff_and_fold_golden.json matches Web TS', () => {
  const fixture = loadFixture<DiffAndFoldFixture>('diff_and_fold_golden.json');

  for (const c of fixture.boundary_cases) {
    assertEquals(isDiffFileBoundary(c.line), c.is_boundary);
    const parsed = parseDiffFileBoundary(c.line);
    assertEquals(parsed?.path ?? null, c.path);
    assertEquals(parsed?.oldPath ?? null, c.old_path);
  }

  for (const c of fixture.hunk_header_cases) {
    assertEquals(isDiffHunkHeader(c.line), c.is_hunk);
    const counts = parseDiffHunkCounts(c.line);
    if (c.old_count === null || c.new_count === null) {
      assertEquals(counts, null);
    } else {
      assertEquals(counts, [c.old_count, c.new_count]);
    }
  }

  for (const c of fixture.classify_cases) {
    const roles = classifyDiffLineRoles(c.lines).map((r) => {
      if (r === 'meta') return 'file_header';
      if (r === '') return 'context';
      return r;
    });
    assertEquals(roles, c.expected_roles, c.name);
  }

  for (const c of fixture.structured_rows_cases) {
    const model = parseDiffTableModel(c.lines, null, c.orig_indices);
    assertEquals(model.hasStandardHunks, c.expected_has_standard_hunks, c.name);
    assertEquals(model.finalHunkIncomplete, c.expected_final_hunk_incomplete, c.name);
    assertEquals(model.lastOldLine, c.expected_last_old_line, c.name);
    assertEquals(model.lastNewLine, c.expected_last_new_line, c.name);
    assertEquals(model.rows.length, c.expected_rows.length, c.name);
    for (let i = 0; i < c.expected_rows.length; i++) {
      const a = model.rows[i]!;
      const e = c.expected_rows[i]!;
      assertEquals(a.kind, e.kind, c.name);
      assertEquals(a.oldLine, e.old_line, c.name);
      assertEquals(a.newLine, e.new_line, c.name);
      assertEquals(a.sign, e.sign, c.name);
      assertEquals(a.code, e.code, c.name);
      assertEquals(a.shiftUtf16, e.shift_utf16, c.name);
      assertEquals(a.hunkOldStart, e.hunk_old_start, c.name);
      assertEquals(a.hunkOldCount, e.hunk_old_count, c.name);
      assertEquals(a.hunkNewStart, e.hunk_new_start, c.name);
      assertEquals(a.hunkNewCount, e.hunk_new_count, c.name);
    }
  }

  for (const c of fixture.fold_normalize_cases) {
    const norm = normalizeClientFolds(c.raw_folds, c.row_count);
    assertEquals(
      norm.map((f) => [f.start, f.end, f.kind]),
      c.expected,
      c.name,
    );
  }

  for (const c of fixture.fold_rebase_cases) {
    const mapped = mapDiffFoldsToUnifiedRows(
      c.orig_indices.map((origLineIdx) => ({ origLineIdx })),
      c.raw_folds,
    );
    assertEquals(
      mapped.map((f) => [f.start, f.end, f.kind]),
      c.expected,
      c.name,
    );
  }

  for (const c of fixture.fold_visibility_cases) {
    const folds = c.folds.map(([start, end, kind]) => ({
      start: start!,
      end: end!,
      kind: kind!,
    }));
    const hidden = computeHiddenRows(c.row_count, folds, new Set(c.collapsed_starts));
    assertEquals(hidden, c.expected_hidden, c.name);
  }

  for (const c of fixture.fold_label_cases) {
    assertEquals(foldLabelForKind(c.hidden_count, c.kind), c.expected);
  }
});

interface StreamingTextFixture {
  heal_cases: Array<{ input: string; expected: string }>;
  frozen_prefix_cases: Array<{ input: string; expected_prefix: string; expected_tail: string }>;
  smooth_scroll_cases: Array<{ remaining_px: number; dt_secs: number; expected_step: number }>;
  advance_reveal_cases: Array<{
    displayed: number;
    target: string;
    dt_secs: number;
    expected: number;
  }>;
}

Deno.test('golden contract: streaming_text_golden.json matches Web UI TS implementation', () => {
  const fixture = loadFixture<StreamingTextFixture>('streaming_text_golden.json');

  for (const c of fixture.heal_cases) {
    assertEquals(healStreamingMarkdown(c.input), c.expected, `heal(${JSON.stringify(c.input)})`);
  }

  for (const c of fixture.frozen_prefix_cases) {
    const split = splitFrozenMarkdownPrefix(c.input);
    assertEquals(split.prefix, c.expected_prefix, `prefix(${JSON.stringify(c.input)})`);
    assertEquals(split.tail, c.expected_tail, `tail(${JSON.stringify(c.input)})`);
  }

  for (const c of fixture.smooth_scroll_cases) {
    const actual = computeSmoothScrollStepPx(c.remaining_px, c.dt_secs);
    if (Math.abs(actual - c.expected_step) >= 1e-4) {
      throw new Error(
        `smooth_scroll(${c.remaining_px}, ${c.dt_secs}): expected ${c.expected_step}, got ${actual}`,
      );
    }
  }

  for (const c of fixture.advance_reveal_cases) {
    assertEquals(
      advanceStreamRevealLength(c.displayed, c.target, c.dt_secs),
      c.expected,
      `advance(${c.displayed}, ${JSON.stringify(c.target)})`,
    );
  }
});
