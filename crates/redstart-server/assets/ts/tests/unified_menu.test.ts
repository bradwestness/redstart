import { readDeepLinkAgentId } from '@rs/fleet';
import { dedupeRecentDirectories } from '@rs/config_popover';
import { buildRemoteJumpUrl } from '@rs/multi_host_scopes';
import {
  parseLaunchTargetsPayload,
  pickRecommendedHostForRepo,
  resetSmartLaunchForTest,
} from '@rs/smart_launch';
import {
  countActiveAdvancedFilters,
  filterUnifiedSessions,
  formatUnifiedMetaParts,
  formatUnifiedSessionTitle,
  isUnifiedSessionLive,
  parseFleetSessionsPayload,
  partitionUnifiedLiveRecent,
  readStoredUnifiedTab,
  refreshUnifiedSessions,
  renderUnifiedSessionsInto,
  resetUnifiedMenuForTest,
  sortUnifiedSessions,
  type UnifiedMenuFilters,
  type UnifiedSessionRecord,
  writeStoredUnifiedTab,
} from '@rs/unified_menu';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

function assertEq<T>(actual: T, expected: T, msg = ''): void {
  if (actual !== expected) {
    throw new Error(
      `${msg ? `${msg}: ` : ''}expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`,
    );
  }
}

Deno.test('unified_menu parses fleet sessions, filters tabs/host/agent/archived, and formats meta', () => {
  resetUnifiedMenuForTest();
  const parsed = parseFleetSessionsPayload({
    self_host_id: 'h-self',
    self_host_name: 'macbook',
    host_count: 2,
    reachable_hosts: 2,
    has_multiple_hosts: true,
    hosts: [
      { host_id: 'h-self', host_name: 'macbook', is_self: true, reachable: true },
      { host_id: 'h-gpu', host_name: 'gpu-box', is_self: false, reachable: true },
    ],
    agents: [
      { id: 'omp', label: 'omp' },
      { id: 'claude', label: 'Claude' },
    ],
    sessions: [
      {
        host_id: 'h-self',
        host_name: 'macbook',
        host_web_url: 'https://macbook.ts.net',
        host_ws_url: 'wss://macbook.ts.net/ws',
        is_self: true,
        agent_id: 'omp',
        agent_label: 'omp',
        session_id: 's-live',
        title: 'Build Stage 3',
        cwd: '/Users/brad/source/redstart',
        updated_at: 1_700_000_000,
        pinned: false,
        archived: false,
        active_turn: { agent_id: 'omp', session_id: 's-live', label: 'Editing…' },
      },
      {
        host_id: 'h-gpu',
        host_name: 'gpu-box',
        host_web_url: 'https://gpu-box.ts.net',
        host_ws_url: 'wss://gpu-box.ts.net/ws',
        is_self: false,
        agent_id: 'claude',
        agent_label: 'Claude',
        session_id: 's-pin',
        title: 'Train model',
        cwd: '/home/brad/ml',
        updated_at: 1_699_999_000,
        pinned: true,
        archived: false,
      },
      {
        host_id: 'h-self',
        host_name: 'macbook',
        host_web_url: 'https://macbook.ts.net',
        host_ws_url: 'wss://macbook.ts.net/ws',
        is_self: true,
        agent_id: 'omp',
        agent_label: 'omp',
        session_id: 's-arch',
        title: 'Archived thread',
        cwd: '/Users/brad/old',
        updated_at: 1_699_000_000,
        pinned: false,
        archived: true,
      },
    ],
    errors: [
      { host_id: 'h-offline', host_name: 'mac-mini', error: 'peer returned HTTP 401 Unauthorized' },
    ],
  });
  if (!parsed) throw new Error('expected parsed payload');
  assertEq(parsed.has_multiple_hosts, true);
  assertEq(parsed.sessions.length, 3);
  assertEq(parsed.errors.length, 1);
  assertEq(parsed.errors[0]?.host_name, 'mac-mini');
  assertEq(parsed.errors[0]?.error, 'peer returned HTTP 401 Unauthorized');

  const base: UnifiedMenuFilters = {
    tab: 'all',
    hostId: null,
    agentId: null,
    includeArchived: false,
  };
  assertEq(countActiveAdvancedFilters(base), 0);
  assertEq(filterUnifiedSessions(parsed.sessions, base, '').length, 2);
  assertEq(
    filterUnifiedSessions(parsed.sessions, { ...base, tab: 'recent' }, '').map((s) => s.session_id)
      .join(','),
    's-live,s-pin',
  );
  assertEq(
    filterUnifiedSessions(parsed.sessions, { ...base, tab: 'pinned' }, '').map((s) => s.session_id)
      .join(','),
    's-pin',
  );
  assertEq(
    filterUnifiedSessions(parsed.sessions, { ...base, hostId: 'h-gpu' }, '').map((s) =>
      s.session_id
    ).join(','),
    's-pin',
  );
  assertEq(
    filterUnifiedSessions(parsed.sessions, { ...base, includeArchived: true }, '').length,
    3,
  );
  assertEq(
    filterUnifiedSessions(parsed.sessions, base, 'gpu-box').map((s) => s.session_id).join(','),
    's-pin',
  );
  assertEq(
    countActiveAdvancedFilters({
      tab: 'recent',
      hostId: 'h-gpu',
      agentId: 'claude',
      includeArchived: true,
    }),
    3,
  );
  // Single-host / single-agent hiding
  const [s0, s1] = parsed.sessions;
  if (!s0 || !s1) throw new Error('expected sessions');
  const singleMeta = formatUnifiedMetaParts(s0, false, false, 1_700_000_120_000);
  assertEq(singleMeta.host, undefined);
  assertEq(singleMeta.agent, undefined);
  assertEq(singleMeta.folder, 'redstart');
  assertEq(singleMeta.age, '2m');

  const multiMeta = formatUnifiedMetaParts(s1, true, true, 1_700_000_120_000);
  assertEq(multiMeta.host, 'gpu-box');
  assertEq(multiMeta.agent, 'Claude');
  assertEq(multiMeta.folder, 'ml');
});

Deno.test('smart_launch ranks preferred agent & online host, and deep links preserve agent param', () => {
  resetSmartLaunchForTest();
  const targets = parseLaunchTargetsPayload({
    self_host_id: 'macbook',
    self_host_name: 'macbook',
    has_multiple_hosts: true,
    hosts: [
      {
        host_id: 'macbook',
        host_name: 'macbook',
        is_self: true,
        online: true,
        can_wake: false,
        web_url: 'https://macbook.ts.net',
        ws_url: 'wss://macbook.ts.net/ws',
        agents: [{ id: 'omp', name: 'omp', running: true, is_default: true }],
      },
      {
        host_id: 'gpu-box',
        host_name: 'gpu-box',
        is_self: false,
        online: true,
        can_wake: true,
        web_url: 'https://gpu-box.ts.net',
        ws_url: 'wss://gpu-box.ts.net/ws',
        agents: [{ id: 'claude', name: 'Claude', running: false, is_default: true }],
      },
    ],
    repos: [
      {
        key: 'git:github.com/brad/redstart',
        name: 'redstart',
        recommended_host_id: 'macbook',
        locations: [
          {
            host_id: 'macbook',
            host_name: 'macbook',
            is_self: true,
            path: '/Users/brad/redstart',
            online: true,
            can_wake: false,
            score: 155,
            agents: ['omp'],
          },
          {
            host_id: 'gpu-box',
            host_name: 'gpu-box',
            is_self: false,
            path: '/home/brad/redstart',
            online: true,
            can_wake: true,
            score: 150,
            agents: ['claude'],
          },
        ],
      },
    ],
  });
  if (!targets) throw new Error('expected targets');
  const repo = targets.repos[0];
  if (!repo) throw new Error('expected repo');
  const recOmp = pickRecommendedHostForRepo(repo, 'omp');
  assertEq(recOmp?.host_id, 'macbook');
  const recClaude = pickRecommendedHostForRepo(repo, 'claude');
  assertEq(recClaude?.host_id, 'gpu-box');
  assertEq(
    buildRemoteJumpUrl('https://gpu-box.ts.net', 'sess-9', 'claude'),
    'https://gpu-box.ts.net/?session=sess-9&agent=claude',
  );
  assertEq(readDeepLinkAgentId('?session=sess-9&agent=claude'), 'claude');
  assertEq(readDeepLinkAgentId('?session=sess-9'), '');
});

Deno.test('formatUnifiedSessionTitle replaces raw UUIDs and empty titles with readable fallbacks', () => {
  assertEq(
    formatUnifiedSessionTitle(
      'Fix rate limiter',
      '/home/alex/beacon-api',
      '2ffd2edc-75c7-4912-939b-091dae0657da',
    ),
    'Fix rate limiter',
  );
  assertEq(
    formatUnifiedSessionTitle(
      '2ffd2edc-75c7-4912-939b-091dae0657da',
      '/home/alex/beacon-api',
      '2ffd2edc-75c7-4912-939b-091dae0657da',
    ),
    'beacon-api',
  );
  assertEq(
    formatUnifiedSessionTitle(null, '', '31d141da-1569-4242-942a-e769336e86fb'),
    'Untitled session',
  );
  assertEq(
    formatUnifiedSessionTitle('', null, 'custom-session-1'),
    'custom-session-1',
  );
});

Deno.test('dedupeRecentDirectories normalizes trailing slashes and macOS /private aliases', () => {
  const result = dedupeRecentDirectories([
    '/private/tmp/demo/projects/beacon-api/',
    '/tmp/demo/projects/beacon-api',
    '/Users/alex/src/redstart',
    '/Users/alex/src/redstart/',
    '',
    null,
  ]);
  assertEq(result.length, 2);
  assertEq(result[0], '/private/tmp/demo/projects/beacon-api/');
  assertEq(result[1], '/Users/alex/src/redstart');
});

Deno.test('unified_menu sorts live_external and active turns first, partitions Live/Recent, and persists sticky tab', () => {
  const mk = (
    id: string,
    updatedAt: number,
    opts?: { pinned?: boolean; liveState?: string | null; active?: boolean },
  ): UnifiedSessionRecord => ({
    host_id: 'h1',
    host_name: 'mac',
    host_web_url: 'https://mac.ts.net',
    host_ws_url: 'wss://mac.ts.net/acp',
    is_self: false,
    agent_id: 'omp',
    agent_label: 'Oh My Pi',
    session_id: id,
    title: id,
    cwd: '/repo',
    updated_at: updatedAt,
    pinned: Boolean(opts?.pinned),
    archived: false,
    active_turn: opts?.active ? { agent_id: 'omp', session_id: id, label: 'Running' } : null,
    live_state: opts?.liveState ?? null,
  });

  const idleNewer = mk('idle-new', 5000);
  const pinnedIdle = mk('pinned-idle', 1000, { pinned: true });
  const liveExt = mk('live-ext', 2000, { liveState: 'live_external' });
  const liveLoc = mk('live-loc', 3000, { liveState: 'live_local' });
  const active = mk('active', 500, { active: true });

  assertEq(isUnifiedSessionLive(liveExt), true, 'live_external counts as live');
  const sorted = sortUnifiedSessions([idleNewer, pinnedIdle, liveExt, liveLoc, active]);
  assertEq(
    sorted.map((s) => s.session_id).join(','),
    'active,live-loc,live-ext,pinned-idle,idle-new',
  );

  const partRecent = partitionUnifiedLiveRecent(sorted, 'recent');
  assertEq(partRecent.showDividers, true);
  assertEq(partRecent.live.length, 3);
  assertEq(partRecent.recent.length, 2);

  const partAll = partitionUnifiedLiveRecent(sorted, 'all');
  assertEq(partAll.showDividers, true);

  const partPinned = partitionUnifiedLiveRecent(sorted, 'pinned');
  assertEq(partPinned.showDividers, false);

  // Recent keeps all live sessions + up to 5 most recent non-live sessions by recency (not pinned),
  // plus preserves an older currently open self session; search spans all non-archived sessions.
  const manyIdle = Array.from({ length: 7 }, (_, i) => mk(`idle-${i}`, 100 + i * 10));
  const oldPinned = { ...mk('pinned-ancient', 1, { pinned: true }), is_self: true };
  const recentFiltered = filterUnifiedSessions(
    [active, liveLoc, oldPinned, ...manyIdle],
    { tab: 'recent', hostId: null, agentId: null, includeArchived: false },
    '',
    undefined,
    { activeSessionId: 'pinned-ancient' },
  );
  assertEq(
    recentFiltered.map((s) => s.session_id).join(','),
    'active,live-loc,idle-6,idle-5,idle-4,idle-3,idle-2,pinned-ancient',
  );
  const recentSearch = filterUnifiedSessions(
    [active, oldPinned, ...manyIdle],
    { tab: 'recent', hostId: null, agentId: null, includeArchived: false },
    'idle-0',
  );
  assertEq(recentSearch.map((s) => s.session_id).join(','), 'idle-0');

  const store = new Map<string, string>();
  const orig = globalThis.localStorage;
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => store.set(k, v),
    },
  });
  try {
    assertEq(readStoredUnifiedTab(), 'recent');
    store.set('rs_unified_menu_tab', 'live');
    assertEq(readStoredUnifiedTab(), 'recent');
    writeStoredUnifiedTab('all');
    assertEq(readStoredUnifiedTab(), 'all');
    writeStoredUnifiedTab('pinned');
    assertEq(readStoredUnifiedTab(), 'pinned');
  } finally {
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: orig });
  }
});

Deno.test('unified_menu coalesces in-flight fleet fetches and prevents legacy single-agent flash while loading', async () => {
  resetAllClientState();
  resetUnifiedMenuForTest();
  const listEl = makeMockEl('div', 'rs-session-list');
  const listDom = listEl as unknown as HTMLElement;
  listEl.innerHTML = '<div class="rs-muted">Connecting…</div>';
  const doc = makeMockDocument({ 'rs-session-list': listEl });

  let fleetCalls = 0;
  const gate = Promise.withResolvers<unknown>();
  let renderCalls = 0;
  await withBrowserEnv({ document: doc }, async () => {
    await withAppHooks({
      renderSessions: () => {
        renderCalls += 1;
      },
    }, async () => {
      await withApiClient({
        get: <T>() => {
          fleetCalls += 1;
          return gate.promise as Promise<T>;
        },
      }, async () => {
        const p1 = refreshUnifiedSessions();
        const p2 = refreshUnifiedSessions();
        assertEq(
          fleetCalls,
          1,
          'second refresh during boot must coalesce instead of canceling first fan-out',
        );
        assertEq(
          renderUnifiedSessionsInto(listDom),
          true,
          'while loading, renderUnifiedSessionsInto must suppress legacy single-agent fallback',
        );
        gate.resolve({
          self_host_id: 'h1',
          self_host_name: 'mac',
          host_count: 2,
          reachable_hosts: 2,
          has_multiple_hosts: true,
          hosts: [],
          agents: [{ id: 'omp', label: 'Oh My Pi' }],
          sessions: [{
            host_id: 'h1',
            host_name: 'mac',
            host_web_url: 'https://mac.ts.net:8444/',
            host_ws_url: 'wss://mac.ts.net:8444/ws',
            is_self: true,
            agent_id: 'omp',
            agent_label: 'Oh My Pi',
            session_id: 's-1',
            title: 'Unified Session',
            updated_at: 1_700_000_000,
            pinned: false,
            archived: false,
            live_state: 'live_local',
          }],
          errors: [],
        });
        await Promise.all([p1, p2]);
        assertEq(renderCalls, 1);
        assertEq(renderUnifiedSessionsInto(listDom), true);
        if (!listEl.innerHTML.includes('Unified Session')) {
          throw new Error('expected unified session row after fetch resolved');
        }
      });
    });
  });
});
