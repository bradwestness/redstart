/// <reference lib="deno.ns" />
import {
  applyLspDiagnosticsBadges,
  parseLspDiagnosticsSnapshot,
  resetLspBadgesForTest,
  syncLspDiagnosticsBadges,
} from '@rs/lsp_badges';
import { state } from '@rs/state';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('parseLspDiagnosticsSnapshot normalizes valid payloads and rejects non-objects', () => {
  assert.strictEqual(parseLspDiagnosticsSnapshot(null), null);
  assert.strictEqual(parseLspDiagnosticsSnapshot('bad'), null);

  const snap = parseLspDiagnosticsSnapshot({
    available: true,
    language: 'rust',
    server_name: 'rust-analyzer',
    total_errors: 2,
    total_warnings: 1,
    files: [
      { path: './src\\lib.rs', errors: 2, warnings: 1, infos: 0, hints: 0 },
      { path: '', errors: 1, warnings: 0 },
    ],
  });
  assert.ok(snap !== null);
  assert.strictEqual(snap.available, true);
  assert.strictEqual(snap.serverName, 'rust-analyzer');
  assert.strictEqual(snap.totalErrors, 2);
  assert.strictEqual(snap.totalWarnings, 1);
  assert.strictEqual(snap.files.length, 1);
  assert.strictEqual(snap.files[0]?.path, 'src/lib.rs');
});

Deno.test('applyLspDiagnosticsBadges renders Lucide SVG summary & file pills and clears on 0', async () => {
  resetAllClientState();
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, () => {
    const panel = makeMockEl('div');
    const summary = makeMockEl('div');
    summary.className = 'rs-git-summary';
    panel.appendChild(summary);

    const row = makeMockEl('div');
    row.className = 'rs-file-row';
    row.dataset.previewDiff = 'src/lib.rs';
    const stats = makeMockEl('span');
    stats.className = 'rs-file-stats';
    row.appendChild(stats);
    panel.appendChild(row);

    applyLspDiagnosticsBadges(panel as unknown as HTMLElement, {
      available: true,
      language: 'rust',
      serverName: 'rust-analyzer',
      totalErrors: 1,
      totalWarnings: 2,
      files: [{ path: 'src/lib.rs', errors: 1, warnings: 2, infos: 0, hints: 0 }],
    });

    const summaryBadges = summary.querySelector('.rs-lsp-summary-badges');
    assert.ok(summaryBadges !== null);
    const errPill = summaryBadges.querySelector('.err');
    const warnPill = summaryBadges.querySelector('.warn');
    assert.ok(errPill !== null);
    assert.ok(warnPill !== null);
    const errIcon = errPill.querySelector('.rs-lsp-badge-icon');
    const warnIcon = warnPill.querySelector('.rs-lsp-badge-icon');
    assert.ok(errIcon !== null && errIcon.innerHTML.includes('<svg'));
    assert.ok(warnIcon !== null && warnIcon.innerHTML.includes('<svg'));

    const fileBadges = row.querySelector('.rs-lsp-file-badges');
    assert.ok(fileBadges !== null);
    assert.strictEqual(fileBadges.querySelectorAll('.err').length, 1);
    assert.strictEqual(fileBadges.querySelectorAll('.warn').length, 1);

    // Clearing snapshot removes prior badges cleanly.
    applyLspDiagnosticsBadges(panel as unknown as HTMLElement, {
      available: true,
      language: 'rust',
      serverName: 'rust-analyzer',
      totalErrors: 0,
      totalWarnings: 0,
      files: [],
    });
    assert.strictEqual(panel.querySelector('.rs-lsp-summary-badges'), null);
    assert.strictEqual(panel.querySelector('.rs-lsp-file-badges'), null);
  });
});

Deno.test('syncLspDiagnosticsBadges fetches /api/workspace/diagnostics and renders badges', async () => {
  resetAllClientState();
  resetLspBadgesForTest();
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    state.cwd = '/repo a';
    const panel = makeMockEl('div');
    const summary = makeMockEl('div');
    summary.className = 'rs-git-summary';
    panel.appendChild(summary);
    doc.body.appendChild(panel);

    let requestedPath = '';
    await withApiClient({
      get: <T>(path: string) => {
        requestedPath = path;
        return Promise.resolve({
          available: true,
          server_name: 'mock-ra',
          total_errors: 2,
          total_warnings: 1,
          files: [],
        } as T);
      },
    }, async () => {
      await syncLspDiagnosticsBadges(panel as unknown as HTMLElement, '/repo a');
    });
    assert.strictEqual(requestedPath, '/api/workspace/diagnostics?cwd=%2Frepo%20a');
    assert.ok(panel.querySelector('.rs-lsp-summary-badges') !== null);
  });
});

Deno.test('syncLspDiagnosticsBadges ignores stale responses after cwd switch', async () => {
  resetAllClientState();
  resetLspBadgesForTest();
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    state.cwd = '/repo-a';
    const panel = makeMockEl('div');
    const summary = makeMockEl('div');
    summary.className = 'rs-git-summary';
    panel.appendChild(summary);
    doc.body.appendChild(panel);

    let requestedPath = '';
    await withApiClient({
      get: <T>(path: string) => {
        requestedPath = path;
        state.cwd = '/repo-b';
        return Promise.resolve({
          available: true,
          server_name: 'mock-ra',
          total_errors: 3,
          total_warnings: 0,
          files: [],
        } as T);
      },
    }, async () => {
      await syncLspDiagnosticsBadges(panel as unknown as HTMLElement, '/repo-a');
    });
    assert.strictEqual(requestedPath, '/api/workspace/diagnostics?cwd=%2Frepo-a');
    assert.strictEqual(panel.querySelector('.rs-lsp-summary-badges'), null);
  });
});
