/// <reference lib="deno.ns" />
import { assert, assertStrictEqual } from './assert.ts';
import { makeMockEl } from './test_env.ts';
import {
  formatRelativeSessionAge,
  formatSessionSubmetaTokens,
  patchSessionLiveAndMetaUi,
} from '@rs/session_badges';

Deno.test('session_badges formats relative ages and submeta tokens cleanly', () => {
  const now = 1_796_822_400_000; // ms
  assertStrictEqual(formatRelativeSessionAge(Math.floor(now / 1000) - 20, now), 'just now');
  assertStrictEqual(formatRelativeSessionAge(Math.floor(now / 1000) - 240, now), '4m ago');
  assertStrictEqual(formatRelativeSessionAge(Math.floor(now / 1000) - 7200, now), '2h ago');
  assertStrictEqual(formatRelativeSessionAge(Math.floor(now / 1000) - 3 * 86400, now), '3d ago');
  assertStrictEqual(formatRelativeSessionAge(0, now), '');

  const revTokens = formatSessionSubmetaTokens(
    {
      sessionId: 's1',
      updated_at: Math.floor(now / 1000) - 180,
      sessionRole: 'main',
      revisionCount: 3,
      messageCount: 24,
    },
    now,
  );
  assertStrictEqual(revTokens.join(' · '), '3m ago · 3 rev · 24 msgs');

  const forkTokens = formatSessionSubmetaTokens(
    {
      sessionId: 's2',
      updated_at: Math.floor(now / 1000) - 3600,
      sessionRole: 'fork',
    },
    now,
  );
  assertStrictEqual(forkTokens.join(' · '), '1h ago · fork');
});

Deno.test('patchSessionLiveAndMetaUi distinguishes active turn, live_local, live_external, and idle', () => {
  const now = 1_796_822_400_000;
  const row = makeMockEl('div');
  const liveEl = makeMockEl('div');
  liveEl.classList.add('rs-session-live');
  liveEl.hidden = true;
  const subEl = makeMockEl('div');
  subEl.classList.add('rs-session-submeta');
  subEl.hidden = true;
  row.appendChild(liveEl);
  row.appendChild(subEl);

  // 1. live_external (held by another CLI/TUI process)
  patchSessionLiveAndMetaUi(
    row as unknown as HTMLElement,
    {
      sessionId: 's-cli',
      liveState: 'live_external',
      updated_at: Math.floor(now / 1000) - 120,
      revisionCount: 2,
    },
    undefined,
    now,
  );
  assertStrictEqual(liveEl.hidden, false);
  assert(liveEl.classList.contains('is-live-ok'));
  assert(liveEl.innerHTML.includes('Live · CLI'));
  assertStrictEqual(subEl.hidden, false);
  assertStrictEqual(subEl.textContent, '2m ago · 2 rev');

  // 2. live_local (open in Redstart ACP)
  patchSessionLiveAndMetaUi(
    row as unknown as HTMLElement,
    { sessionId: 's-loc', liveState: 'live_local' },
    undefined,
    now,
  );
  assertStrictEqual(liveEl.hidden, false);
  assert(liveEl.classList.contains('is-live-ok'));
  assert(liveEl.innerHTML.includes('>Live<'));
  assertStrictEqual(subEl.hidden, true);

  // 3. active_turn takes precedence over live_local/live_external
  patchSessionLiveAndMetaUi(
    row as unknown as HTMLElement,
    { sessionId: 's-act', liveState: 'live_external' },
    { session_id: 's-act', agent_id: 'omp', label: 'Thinking…' },
    now,
  );
  assertStrictEqual(liveEl.hidden, false);
  assert(!liveEl.classList.contains('is-live-ok'));
  assert(liveEl.innerHTML.includes('Thinking…'));

  // 4. idle hides live indicator cleanly
  patchSessionLiveAndMetaUi(
    row as unknown as HTMLElement,
    { sessionId: 's-idle', liveState: null },
    undefined,
    now,
  );
  assertStrictEqual(liveEl.hidden, true);
});
