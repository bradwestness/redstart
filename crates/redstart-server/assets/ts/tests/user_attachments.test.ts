import { assertEquals, assertStringIncludes } from 'jsr:@std/assert@1';
import {
  applyUserChunkToTimeline,
  extractComposerAttachments,
  inferLegacyAttachmentsFromBody,
  mergeUserAttachments,
  parseUserAttachments,
  renderUserAttachmentsHtml,
  resolveUserDisplay,
  stripAttachmentTrailers,
  summarizeAttachmentChips,
  userAttachmentsSignature,
} from '@rs/user_attachments';
import {
  appendLiveDeltaItems,
  shouldApplySilentSnapshotItems,
  silentSnapshotSignature,
  snapshotItemToTimelineItem,
} from '@rs/snapshot_merge';
import { dedupeSteeredUserBubble, handleQueuedDispatchedAction } from '@rs/queue';
import { state } from '@rs/state';
import { timelineItemKeyAndSig } from '@rs/tool_groups';
import type { TimelineItem } from '@rs/types';
import { handleWsMessage } from '@rs/ws_messages';
import {
  makeMockDocument,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('user_attachments: composer extraction preserves images alongside text and files', () => {
  const atts = extractComposerAttachments(
    [
      { name: 'shot1.png', mimeType: 'image/png', data: 'AAA' },
      { name: 'shot2.jpg', mimeType: 'image/jpeg', data: 'BBB' },
    ],
    [
      { name: 'voice.webm', kind: 'audio', mimeType: 'audio/webm', data: 'CCC' },
      {
        name: 'report.pdf',
        kind: 'uploaded',
        mimeType: 'application/pdf',
        serverPath: '.redstart/uploads/report.pdf',
      },
      {
        name: 'pending.bin',
        kind: 'uploaded',
        mimeType: 'application/octet-stream',
        uploading: true,
      },
    ],
  );
  assertEquals(atts.length, 4);
  assertEquals(atts.map((a) => a.kind), ['image', 'image', 'audio', 'file']);
  assertEquals(atts[3]?.label, 'report.pdf');

  const chips = summarizeAttachmentChips(atts);
  assertEquals(chips.map((c) => c.text), ['2 images attached', 'Voice clip', 'report.pdf']);
  const html = renderUserAttachmentsHtml(atts);
  assertStringIncludes(html, 'rs-user-att-chip');
  assertStringIncludes(html, '2 images attached');
  assertStringIncludes(html, 'Voice clip');
  assertStringIncludes(html, 'report.pdf');
});

Deno.test('user_attachments: resolveUserDisplay strips redundant placeholders and infers legacy markers', () => {
  const withExplicit = resolveUserDisplay(
    'Look at this\n[Attached file: .redstart/uploads/spec.pdf (application/pdf)]',
    [{ kind: 'image', mimeType: 'image/png' }, { kind: 'file', label: 'spec.pdf' }],
  );
  assertEquals(withExplicit.text, 'Look at this');
  assertEquals(withExplicit.attachments.length, 2);

  const imageOnly = resolveUserDisplay('[Image attached]', [{ kind: 'image' }]);
  assertEquals(imageOnly.text, '');
  assertEquals(imageOnly.attachments.length, 1);

  const legacyInline = resolveUserDisplay('Does Android support dots?[Image attached]');
  assertEquals(legacyInline.text, 'Does Android support dots?');
  assertEquals(legacyInline.attachments, [{ kind: 'image' }]);

  const legacyVoice = inferLegacyAttachmentsFromBody('[Voice clip · 4s]');
  assertEquals(legacyVoice, [{ kind: 'audio' }]);
  assertEquals(stripAttachmentTrailers('[Voice clip · 4s]'), '');
});

Deno.test('user_attachments: snapshot conversion, live merge, and signatures preserve attachments', () => {
  const snapItem = snapshotItemToTimelineItem({
    kind: 'user',
    body: 'Check links',
    attachments: [{ kind: 'image', mime_type: 'image/png' }],
  });
  assertEquals(snapItem?.type, 'user');
  if (snapItem?.type === 'user') {
    assertEquals(snapItem.attachments, [{ kind: 'image', mimeType: 'image/png' }]);
  }

  const base: TimelineItem[] = [{ type: 'user', body: 'Check links' }];
  const deltas: TimelineItem[] = [{
    type: 'user',
    body: 'Check links',
    attachments: [{ kind: 'image', mimeType: 'image/png' }],
  }];
  const merged = appendLiveDeltaItems(base, deltas);
  assertEquals(merged.length, 1);
  assertEquals(merged[0]?.type === 'user' ? merged[0].attachments?.length : 0, 1);

  const sigWithout = timelineItemKeyAndSig(base[0]!, 0, 0)[1];
  const sigWith = timelineItemKeyAndSig(merged[0]!, 0, 0)[1];
  assertEquals(sigWithout === sigWith, false);
  assertEquals(silentSnapshotSignature(base) === silentSnapshotSignature(merged), false);
});

Deno.test('user_attachments: live user_message_chunk captures non-text blocks and dedupes echoes', () => {
  const items: TimelineItem[] = [{
    type: 'user',
    body: 'Check screenshot',
    attachments: [{ kind: 'image', mimeType: 'image/png' }],
  }];
  // Text-only echo from agent must not duplicate text or drop existing attachment.
  const echoRes = applyUserChunkToTimeline(
    items,
    { type: 'text', text: 'Check screenshot' },
    true,
  );
  assertEquals(echoRes, 'ignored');
  assertEquals(items.length, 1);
  assertEquals(items[0]?.type === 'user' ? items[0].attachments?.length : 0, 1);

  // Fresh turn with image-only chunk followed by text chunk coalesces cleanly.
  const fresh: TimelineItem[] = [];
  assertEquals(
    applyUserChunkToTimeline(fresh, { type: 'image', mimeType: 'image/png', data: 'AAA' }, false),
    'appended',
  );
  assertEquals(
    applyUserChunkToTimeline(fresh, { type: 'text', text: 'What is this?' }, false),
    'updated',
  );
  assertEquals(fresh.length, 1);
  assertEquals(fresh[0]?.type === 'user' ? fresh[0].body : '', 'What is this?');
  assertEquals(fresh[0]?.type === 'user' ? fresh[0].attachments?.length : 0, 1);
});

Deno.test('user_attachments: parse and merge enforce bounds and sanitize control chars', () => {
  const parsed = parseUserAttachments([
    { kind: 'file', label: 'bad\n\tname.rs', mime_type: 'text/plain' },
    { kind: 'unknown', label: 'ignored' },
  ]);
  assertEquals(parsed, [{ kind: 'file', label: 'badname.rs', mimeType: 'text/plain' }]);
  assertEquals(userAttachmentsSignature(parsed), 'file:badname.rs');
  assertEquals(mergeUserAttachments([], parsed), parsed);
});

Deno.test('user_attachments: echo suppression, silent snapshot guard, and attachment-only queue dedupe', () => {
  // Optimistic item with _dispatchToken must not duplicate attachments on live echo.
  const optimistic: TimelineItem[] = [{
    type: 'user',
    body: 'Check this',
    attachments: [{ kind: 'image', mimeType: 'image/png' }],
    _dispatchToken: 7,
  }];
  assertEquals(
    applyUserChunkToTimeline(
      optimistic,
      [{ type: 'text', text: 'Check this' }, { type: 'image', mimeType: 'image/png' }],
      true,
    ),
    'ignored',
  );
  assertEquals(optimistic[0]?.type === 'user' ? optimistic[0].attachments?.length : 0, 1);

  // Silent snapshot lacking attachments must not clobber optimistic user attachments.
  const staleSnap: TimelineItem[] = [{ type: 'user', body: 'Check this' }];
  assertEquals(shouldApplySilentSnapshotItems(optimistic, staleSnap), false);

  // Generic queue placeholder [1 attachment] / [2 attachments] strips cleanly.
  const queuedDisplay = resolveUserDisplay('[1 attachment]', [{ kind: 'image' }]);
  assertEquals(queuedDisplay.text, '');
  assertEquals(queuedDisplay.attachments.length, 1);

  // Back-to-back attachment-only queued prompts must not collide in dedupeSteeredUserBubble.
  const history: TimelineItem[] = [{
    type: 'user',
    body: '[1 attachment]',
    attachments: [{ kind: 'image' }],
  }];
  assertEquals(
    dedupeSteeredUserBubble(history, '[1 attachment]', [{ kind: 'file', label: 'a.pdf' }]),
    false,
  );
});

Deno.test('user_attachments: queued/snapshot echo suppression, multi-chunk echoes, mixed chunks, and snapshot merge', () => {
  // Queued-dispatched or snapshot-loaded item (without _dispatchToken) suppresses both
  // multi-chunk text echoes and echoed attachments in live echo window.
  const queuedOrSnap: TimelineItem[] = [{
    type: 'user',
    body: 'Describe this',
    attachments: [{ kind: 'image', mimeType: 'image/png' }],
  }];
  assertEquals(
    applyUserChunkToTimeline(queuedOrSnap, { type: 'text', text: 'Describe ' }, true),
    'ignored',
  );
  assertEquals(
    applyUserChunkToTimeline(queuedOrSnap, { type: 'text', text: 'this' }, true),
    'ignored',
  );
  assertEquals(
    applyUserChunkToTimeline(queuedOrSnap, { type: 'image', mimeType: 'image/png' }, true),
    'ignored',
  );
  assertEquals(queuedOrSnap[0]?.type === 'user' ? queuedOrSnap[0].body : '', 'Describe this');
  assertEquals(queuedOrSnap[0]?.type === 'user' ? queuedOrSnap[0].attachments?.length : 0, 1);

  // Fresh live user_message_chunk from another client still coalesces multi-chunk text + mixed uploaded file.
  const liveRemote: TimelineItem[] = [{ type: 'agent', thought: '', body: 'Prior reply' }];
  assertEquals(
    applyUserChunkToTimeline(
      liveRemote,
      [
        { type: 'image', mimeType: 'image/png' },
        {
          type: 'text',
          text: 'Review this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]',
        },
      ],
      true,
    ),
    'appended',
  );
  assertEquals(
    applyUserChunkToTimeline(liveRemote, { type: 'text', text: ' please' }, true),
    'updated',
  );
  const remoteUser = liveRemote[1];
  assertEquals(remoteUser?.type, 'user');
  if (remoteUser?.type === 'user') {
    const resolved = resolveUserDisplay(remoteUser.body, remoteUser.attachments);
    assertEquals(resolved.attachments.map((a) => a.kind), ['image', 'file']);
    assertEquals(resolved.attachments[1]?.label, 'report.pdf');
    assertEquals(
      resolved.text,
      'Review this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)] please',
    );
  }

  // Mixed single-chunk image + uploaded file strips trailer cleanly while keeping BOTH chips.
  const mixed: TimelineItem[] = [];
  applyUserChunkToTimeline(
    mixed,
    [
      { type: 'image', mimeType: 'image/png' },
      {
        type: 'text',
        text: 'Review this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]',
      },
    ],
    false,
  );
  const mixedUser = mixed[0];
  assertEquals(mixedUser?.type, 'user');
  if (mixedUser?.type === 'user') {
    const resolved = resolveUserDisplay(mixedUser.body, mixedUser.attachments);
    assertEquals(resolved.text, 'Review this');
    assertEquals(resolved.attachments.map((a) => a.kind), ['image', 'file']);
    assertEquals(resolved.attachments[1]?.label, 'report.pdf');
  }

  // Silent snapshot guard compares stripped user body lengths so voice/attachment-only sends
  // do not block newer server snapshots.
  const curVoice: TimelineItem[] = [
    { type: 'user', body: '[Attached voice-1234.webm]', attachments: [{ kind: 'audio' }] },
    { type: 'agent', thought: '', body: 'Listening' },
  ];
  const nxtVoice: TimelineItem[] = [
    { type: 'user', body: '[Voice clip]', attachments: [{ kind: 'audio' }] },
    { type: 'agent', thought: '', body: 'Listening and done!' },
  ];
  assertEquals(shouldApplySilentSnapshotItems(curVoice, nxtVoice), true);

  // Snapshot + live-delta merge deduplicates in-flight (user, agent) turn already in snapshot.
  const snapWithTurn: TimelineItem[] = [
    { type: 'user', body: 'Check this', attachments: [{ kind: 'image' }] },
    { type: 'agent', thought: '', body: 'Looking at it' },
  ];
  const bufferedTurn: TimelineItem[] = [
    { type: 'user', body: 'Check this', attachments: [{ kind: 'image' }] },
    { type: 'agent', thought: '', body: 'Looking at it now.' },
  ];
  const mergedInFlight = appendLiveDeltaItems(snapWithTurn, bufferedTurn);
  assertEquals(mergedInFlight.length, 2);
  assertEquals(
    mergedInFlight[1]?.type === 'agent' ? mergedInFlight[1].body : '',
    'Looking at it now.',
  );

  // Genuine repeat prompt with a distinct agent reply is NOT collapsed into the prior turn.
  const snapPrior: TimelineItem[] = [
    { type: 'user', body: 'continue' },
    { type: 'agent', thought: '', body: 'Step 1 done.' },
  ];
  const bufferedNext: TimelineItem[] = [
    { type: 'user', body: 'continue' },
    { type: 'agent', thought: '', body: 'Step 2 started.' },
  ];
  const mergedNext = appendLiveDeltaItems(snapPrior, bufferedNext);
  assertEquals(mergedNext.length, 4);
});

Deno.test('ws_messages: suppresses echoed user_message_chunk while isReplaying is true but coalesces remote chunks', async () => {
  const mockDoc = makeMockDocument({});
  resetAllClientState();
  try {
    await withBrowserEnv({ document: mockDoc }, async () => {
      await withApiClient({ get: <T>() => Promise.resolve([] as T) }, () => {
        state.sessionId = 'sess-open-race';
        state.isReplaying = true;
        state.replayBuffer = [];

        // 1. Host-seeded queued prompt arrives while /open is in flight (isReplaying = true).
        handleQueuedDispatchedAction({
          sessionId: 'sess-open-race',
          text: 'Check this',
          attachments: [{ kind: 'image', mimeType: 'image/png' }],
        });
        assertEquals(state.replayBuffer.length, 1);

        // Agent echoes user_message_chunk text + image over WS before /open completes.
        handleWsMessage(JSON.stringify({
          jsonrpc: '2.0',
          method: 'session/update',
          params: {
            sessionId: 'sess-open-race',
            update: {
              sessionUpdate: 'user_message_chunk',
              content: [
                { type: 'text', text: 'Check this' },
                { type: 'image', mimeType: 'image/png' },
              ],
            },
          },
        }));
        assertEquals(state.replayBuffer.length, 1);
        const bufferedUser = state.replayBuffer[0];
        assertEquals(bufferedUser?.type, 'user');
        if (bufferedUser?.type === 'user') {
          assertEquals(bufferedUser.body, 'Check this');
          assertEquals(bufferedUser.attachments?.length, 1);
        }

        // Merging buffered delta with /open snapshot yields one deduplicated user turn.
        const snapshot: TimelineItem[] = [{
          type: 'user',
          body: 'Check this',
          attachments: [{ kind: 'image', mimeType: 'image/png' }],
        }];
        const merged = appendLiveDeltaItems(snapshot, state.replayBuffer);
        assertEquals(merged.length, 1);

        // 2. Fresh remote multi-chunk user_message_chunk during isReplaying still coalesces.
        state.replayBuffer = [];
        handleWsMessage(JSON.stringify({
          jsonrpc: '2.0',
          method: 'session/update',
          params: {
            sessionId: 'sess-open-race',
            update: {
              sessionUpdate: 'user_message_chunk',
              content: { type: 'text', text: 'Remote ' },
            },
          },
        }));
        handleWsMessage(JSON.stringify({
          jsonrpc: '2.0',
          method: 'session/update',
          params: {
            sessionId: 'sess-open-race',
            update: {
              sessionUpdate: 'user_message_chunk',
              content: [
                { type: 'text', text: 'prompt' },
                { type: 'image', mimeType: 'image/png' },
              ],
            },
          },
        }));
        assertEquals(state.replayBuffer.length, 1);
        const remoteBuffered = state.replayBuffer[0];
        assertEquals(remoteBuffered?.type, 'user');
        if (remoteBuffered?.type === 'user') {
          assertEquals(remoteBuffered.body, 'Remote prompt');
          assertEquals(remoteBuffered.attachments?.length, 1);
        }
      });
    });
  } finally {
    resetAllClientState();
  }
});
