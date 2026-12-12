import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, resetAllClientState, withBrowserEnv } from './test_env.ts';
import { appHooks, state } from '@rs/state';
import { appendSharedMediaToTimeline, resolveWorkspaceMediaFile } from '@rs/shared_media';
import {
  appendLiveDeltaItems,
  extractAnchoredEphemerals,
  shouldApplySilentSnapshotItems,
} from '@rs/snapshot_merge';
import { resolveToolMediaTarget } from '@rs/tool_media';
import { handlePhoneBridgeAction } from '@rs/ui';

Deno.test('receive_file renders previewable images inline (including spaces/#/%20), ignores prose mentions, and buffers during replay', async () => {
  resetAllClientState();
  const doc = makeMockDocument({});
  let renderCalls = 0;
  const origRender = appHooks.renderTimeline;
  appHooks.renderTimeline = () => {
    renderCalls += 1;
  };
  await withBrowserEnv({ document: doc }, () => {
    try {
      state.sessionId = 's-1';
      state.cwd = '/repo';
      // Plain-text/backtick mention must NOT suppress inline shared_media preview.
      state.items = [{
        type: 'agent',
        body: 'Saved `shots/Screenshot #1%20preview.png` now.',
        thought: '',
      }];

      const handled = handlePhoneBridgeAction({
        action: 'receive_file',
        cwd: '/repo',
        path: 'shots/Screenshot #1%20preview.png',
        filename: 'Screenshot #1%20preview.png',
        sizeBytes: 12345,
        label: 'Preview screenshot',
      });
      assertStrictEqual(handled, true);
      assertStrictEqual(renderCalls, 1);
      assertStrictEqual(state.items.length, 2);
      const second = state.items[1];
      assert(second && second.type === 'shared_media', 'expected shared_media timeline item');
      assertStrictEqual(second.path, 'shots/Screenshot #1%20preview.png');
      assert(
        resolveWorkspaceMediaFile(second.path, second.cwd) !== null,
        'raw path must re-resolve',
      );

      // Duplicate receive_file for the same path does not add a second card.
      assertStrictEqual(
        appendSharedMediaToTimeline('/repo', 'shots/Screenshot #1%20preview.png', 'p.png', 'Dup'),
        true,
      );
      assertStrictEqual(state.items.length, 2);

      // Silent snapshot refresh preserves the inline shared media item when prose only mentions it.
      const eph = extractAnchoredEphemerals(state.items);
      assertStrictEqual(eph.others.length, 1);
      const mergedProse = appendLiveDeltaItems(
        [{ type: 'agent', body: 'Sent `shots/Screenshot #1%20preview.png`.', thought: '' }],
        eph.others,
      );
      assertStrictEqual(mergedProse.length, 2);

      // When the persisted agent reply embeds an actual Markdown image, dedupe drops the duplicate card
      // and shouldApplySilentSnapshotItems returns true so the duplicate is pruned from the live UI.
      const mergedWithMd = appendLiveDeltaItems(
        [{
          type: 'agent',
          body: '![Preview](<shots/Screenshot %231%2520preview.png>)',
          thought: '',
        }],
        eph.others,
      );
      assertStrictEqual(mergedWithMd.length, 1);
      assertStrictEqual(shouldApplySilentSnapshotItems(state.items, mergedWithMd), true);

      // During /open replay, receive_file appends into state.replayBuffer instead of state.items.
      state.isReplaying = true;
      state.replayBuffer = [];
      assertStrictEqual(
        appendSharedMediaToTimeline(
          '/repo',
          'shots/during_open.png',
          'during_open.png',
          'During open',
        ),
        true,
      );
      assertStrictEqual(state.replayBuffer.length, 1);
      state.isReplaying = false;
      state.replayBuffer = null;

      // Unrelated cwd or missing sessionId falls back to the download toast (returns false).
      assertStrictEqual(
        appendSharedMediaToTimeline('/other-repo', 'shots/x.png', 'x.png', 'Other'),
        false,
      );
      state.sessionId = null;
      assertStrictEqual(
        appendSharedMediaToTimeline('/repo', 'shots/y.png', 'y.png', 'No session'),
        false,
      );
      state.sessionId = 's-1';

      // Non-media files (APKs) do NOT become inline shared_media cards.
      assertStrictEqual(
        appendSharedMediaToTimeline('/repo', 'out/app.apk', 'app.apk', 'APK'),
        false,
      );
    } finally {
      appHooks.renderTimeline = origRender;
    }
  });
});

Deno.test('resolveToolMediaTarget handles send_file_to_phone flags and ignores edit/diff mentions', () => {
  const withFlags = resolveToolMediaTarget(
    'bash',
    'execute',
    'mcp__redstart_server_send_file_to_phone --cwd "/other" --label "Shot" "shots/ui.png"',
    '/repo',
  );
  assert(withFlags !== null, 'expected media target with flags before path');
  assertStrictEqual(withFlags.fetchCwd, '/other');
  assertStrictEqual(withFlags.fetchPath, 'shots/ui.png');

  const inTitle = resolveToolMediaTarget(
    'mcp__redstart_server_send_file_to_phone --path=shots/card.png',
    'execute',
    '',
    '/repo',
  );
  assert(inTitle !== null, 'expected media target from --path= in title');
  assertStrictEqual(inTitle.fetchPath, 'shots/card.png');

  // Edit/diff mentioning send_file_to_phone must NOT hijack the diff card.
  const editDiff = resolveToolMediaTarget(
    'Edit shared_media.test.ts',
    'edit',
    '+ mcp__redstart_server_send_file_to_phone "shots/ui.png"',
    '/repo',
  );
  assertStrictEqual(editDiff, null);
});
