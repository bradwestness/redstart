import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, resetAllClientState, withBrowserEnv } from './test_env.ts';
import { selectSession } from '@rs/history';
import { appHooks, state } from '@rs/state';
import { appendSharedMediaToTimeline, resolveWorkspaceMediaFile } from '@rs/shared_media';
import {
  appendLiveDeltaItems,
  extractAnchoredEphemerals,
  shouldApplySilentSnapshotItems,
} from '@rs/snapshot_merge';
import { resolveToolMediaTarget } from '@rs/tool_media';
import { handlePhoneBridgeAction } from '@rs/ui';
import { prefs } from '@rs/tts';
import { getDefaultMcp, notifyViewingSession } from '@rs/ws_handshake';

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

Deno.test('session-scoped phone actions ignore unrelated tabs and getDefaultMcp honors data-local-mcp-url', async () => {
  resetAllClientState();
  const doc = makeMockDocument({});
  const shell = doc.createElement('div');
  shell.dataset.localMcpUrl = 'http://127.0.0.1:9144/mcp';
  doc.querySelector = (sel: string) => (sel === '.rs-shell' ? shell : null);
  const spoken: string[] = [];
  const origVoiceReplies = prefs.voiceReplies;
  const origSynth = (globalThis as Record<string, unknown>).speechSynthesis;
  const origUtt = (globalThis as Record<string, unknown>).SpeechSynthesisUtterance;
  prefs.voiceReplies = true;
  (globalThis as Record<string, unknown>).speechSynthesis = {
    speak: (u: { text: string }) => spoken.push(u.text),
    cancel: () => {},
  };
  (globalThis as Record<string, unknown>).SpeechSynthesisUtterance = class {
    text: string;
    constructor(t: string) {
      this.text = t;
    }
  };
  await withBrowserEnv({
    document: doc,
    location: { hostname: 'box.tailnet.ts.net', origin: 'https://box.tailnet.ts.net' },
  }, () => {
    try {
      // Non-loopback host uses advertised local MCP port instead of hardcoded :9123.
      assertStrictEqual(getDefaultMcp()[0]?.url, 'http://127.0.0.1:9144/mcp');

      state.sessionId = 's-tab-a';
      state.cwd = '/repo';
      state.items = [];

      // Image from another session must NOT inject into s-tab-a's timeline or pop a toast.
      assertStrictEqual(
        handlePhoneBridgeAction({
          action: 'receive_file',
          sessionId: 's-tab-b',
          cwd: '/repo',
          path: 'shots/other.png',
          filename: 'other.png',
          sizeBytes: 100,
        }),
        true,
      );
      assertStrictEqual(state.items.length, 0);
      assertStrictEqual(doc.getElementById('rs-phone-bridge-toast'), null);

      // Non-media file from another session must also NOT pop a download toast in s-tab-a.
      assertStrictEqual(
        handlePhoneBridgeAction({
          action: 'receive_file',
          sessionId: 's-tab-b',
          cwd: '/repo',
          path: 'out/app.apk',
          filename: 'app.apk',
          sizeBytes: 2048,
        }),
        true,
      );
      assertStrictEqual(doc.getElementById('rs-phone-bridge-toast'), null);

      // Speak from another session must NOT speak aloud in s-tab-a.
      assertStrictEqual(
        handlePhoneBridgeAction({ action: 'speak', sessionId: 's-tab-b', text: 'Done elsewhere' }),
        true,
      );
      assertStrictEqual(spoken.length, 0);

      // suggest_terminal_command from another session must NOT pop a Private Shell toast in s-tab-a.
      assertStrictEqual(
        handlePhoneBridgeAction({
          action: 'suggest_terminal_command',
          sessionId: 's-tab-b',
          command: 'gh auth login',
          cwd: '/repo-b',
          reason: 'Other session',
        }),
        true,
      );
      assertStrictEqual(doc.getElementById('rs-phone-bridge-toast'), null);

      // Matching session suggest_terminal_command DOES pop the review toast.
      assertStrictEqual(
        handlePhoneBridgeAction({
          action: 'suggest_terminal_command',
          sessionId: 's-tab-a',
          command: 'gh auth status',
          cwd: '/repo',
          reason: 'Active session',
        }),
        true,
      );
      assert(doc.getElementById('rs-phone-bridge-toast') !== null, 'expected suggest toast');
      doc.getElementById('rs-phone-bridge-toast')?.remove();

      // Matching session speaks when visible, but is suppressed when tab is hidden.
      (doc as unknown as { visibilityState: string }).visibilityState = 'hidden';
      handlePhoneBridgeAction({ action: 'speak', sessionId: 's-tab-a', text: 'Hidden tab' });
      assertStrictEqual(spoken.length, 0);

      (doc as unknown as { visibilityState: string }).visibilityState = 'visible';
      handlePhoneBridgeAction({ action: 'speak', sessionId: 's-tab-a', text: 'Visible tab' });
      assertStrictEqual(spoken.length, 1);

      // Viewing-session lease notification is capability-gated.
      const sent: string[] = [];
      state.ws = { readyState: 1, send: (s: string) => sent.push(s) } as unknown as WebSocket;
      (globalThis as unknown as { WebSocket: { OPEN: number } }).WebSocket = { OPEN: 1 };
      state.serverHandshake = {
        serverVersion: '0.10.4',
        apiVersion: 1,
        minClientApiVersion: 1,
        capabilities: [],
        hostOs: 'linux',
        hostId: 'h1',
        hostName: 'box',
        tailnetDnsName: null,
        legacyUnversioned: false,
        hardIncompatible: false,
      };
      notifyViewingSession('s-tab-a');
      assertStrictEqual(sent.length, 0);

      state.serverHandshake.capabilities.push('client_session_lease');
      notifyViewingSession('s-tab-a');
      assertStrictEqual(sent.length, 1);
      assert(sent[0]!.includes('"_redstart/viewing_session"'), 'expected viewing_session frame');
      assert(sent[0]!.includes('"s-tab-a"'), 'expected sessionId payload');

      // Non-persisting selectSession (used during reconnectInPlace) MUST still emit viewing_session.
      const origFetch = globalThis.fetch;
      globalThis.fetch = (() =>
        Promise.resolve(
          new Response(JSON.stringify({ items: [] }), { status: 200 }),
        )) as typeof fetch;
      try {
        void selectSession({ sessionId: 's-reconnected', cwd: '/repo' }, false);
        assertStrictEqual(sent.length, 2);
        assert(sent[1]!.includes('"_redstart/viewing_session"'), 'expected reconnect lease frame');
        assert(sent[1]!.includes('"s-reconnected"'), 'expected reconnected sessionId');
      } finally {
        globalThis.fetch = origFetch;
      }
    } finally {
      prefs.voiceReplies = origVoiceReplies;
      (globalThis as Record<string, unknown>).speechSynthesis = origSynth;
      (globalThis as Record<string, unknown>).SpeechSynthesisUtterance = origUtt;
    }
  });
});
