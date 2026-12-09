/// <reference lib="deno.ns" />
import { assertEquals } from 'jsr:@std/assert@1';
import { dispatchPrompt } from '@rs/composer';
import { dedupeSteeredUserBubble } from '@rs/queue';
import { appendLiveDeltaItems } from '@rs/snapshot_merge';
import { state } from '@rs/state';
import { prefs } from '@rs/tts';
import type { TimelineItem } from '@rs/types';
import { applyUserChunkToTimeline } from '@rs/user_attachments';
import {
  makeMockDocument,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('R3-1: appendLiveDeltaItems keeps repeat follow-up user turns buffered during /open before agent output', () => {
  const snapText: TimelineItem[] = [
    { type: 'user', body: 'continue' },
    { type: 'agent', thought: '', body: 'Step 1 done.' },
  ];
  const mergedText = appendLiveDeltaItems(snapText, [{ type: 'user', body: 'continue' }]);
  assertEquals(mergedText.length, 3);
  assertEquals(mergedText[2]?.type, 'user');
  if (mergedText[2]?.type === 'user') assertEquals(mergedText[2].body, 'continue');

  const snapImage: TimelineItem[] = [
    { type: 'user', body: '[Image attached]', attachments: [{ kind: 'image' }] },
    { type: 'agent', thought: '', body: 'Looks good.' },
  ];
  const mergedImage = appendLiveDeltaItems(snapImage, [
    { type: 'user', body: '[1 attachment]', attachments: [{ kind: 'image' }] },
  ]);
  assertEquals(mergedImage.length, 3);

  // Unanswered user turn followed only by a divider still deduplicates.
  const snapUnanswered: TimelineItem[] = [
    { type: 'user', body: 'continue' },
    { type: 'divider', label: 'Context compacted' },
  ];
  const mergedUnanswered = appendLiveDeltaItems(snapUnanswered, [
    { type: 'user', body: 'continue', attachments: [{ kind: 'image' }] },
  ]);
  assertEquals(mergedUnanswered.length, 2);
  assertEquals(
    mergedUnanswered[0]?.type === 'user' ? mergedUnanswered[0].attachments?.length : 0,
    1,
  );
});

Deno.test('R3-2: dedupeSteeredUserBubble ignores unrelated queued turns and handles attachment-only steers cleanly', () => {
  // Stale _steered on a completed/native-steered text turn must NOT absorb an unrelated queued prompt.
  const afterNativeSteer: TimelineItem[] = [
    { type: 'user', body: 'Fix the typo', _steered: true },
    { type: 'agent', thought: '', body: 'Done.' },
  ];
  assertEquals(
    dedupeSteeredUserBubble(afterNativeSteer, 'Run cargo test', [{ kind: 'file', label: 'a.rs' }]),
    false,
  );
  assertEquals(
    afterNativeSteer[0]?.type === 'user' ? (afterNativeSteer[0].attachments?.length ?? 0) : -1,
    0,
  );

  // Stale _steered on an answered attachment-only turn must NOT absorb a subsequent attachment-only queued prompt.
  const afterAnsweredAttachment: TimelineItem[] = [
    { type: 'user', body: '[Image attached]', attachments: [{ kind: 'image' }], _steered: true },
    { type: 'agent', thought: '', body: 'Analyzed first image.' },
  ];
  assertEquals(
    dedupeSteeredUserBubble(afterAnsweredAttachment, '[1 attachment]', [{ kind: 'image' }]),
    false,
  );

  // Active v1-steered attachment-only bubble deduplicates once and clears _steered.
  const activeSteeredAttachment: TimelineItem[] = [
    { type: 'user', body: '[Image attached]', attachments: [{ kind: 'image' }], _steered: true },
  ];
  assertEquals(
    dedupeSteeredUserBubble(activeSteeredAttachment, '[1 attachment]', [{ kind: 'image' }]),
    true,
  );
  assertEquals(
    activeSteeredAttachment[0]?.type === 'user' ? activeSteeredAttachment[0]._steered : true,
    false,
  );
  // Second queued attachment-only prompt no longer collides once _steered is cleared.
  assertEquals(
    dedupeSteeredUserBubble(activeSteeredAttachment, '[1 attachment]', [{ kind: 'image' }]),
    false,
  );
});

Deno.test('R3-2: dispatchPrompt clears _steered when native steer or PassThrough finishes normally', async () => {
  const mockDoc = makeMockDocument({});
  resetAllClientState();
  const prevMode = prefs.busySendMode;
  try {
    prefs.busySendMode = 'interrupt';
    await withBrowserEnv({ document: mockDoc }, async () => {
      await withAppHooks(
        {
          ensureSessionConnectedForSend: () => Promise.resolve(true),
          isHardIncompatibleServer: () => false,
          renderSessions: () => {},
          refreshInspector: () => Promise.resolve(),
          syncTabStatus: () => {},
          renderPromptQueue: () => {},
          setLiveActivity: () => {},
          ttsFlush: () => {},
        },
        async () => {
          await withApiClient(
            {
              get: <T>() => Promise.resolve([] as T),
              rpcCall: <T>(_method: string, _params?: Record<string, unknown>) =>
                Promise.resolve({ stopReason: 'end_turn' } as T),
            },
            async () => {
              state.sessionId = 'sess-steer-clear';
              state.isGenerating = true;
              state.items = [];
              await dispatchPrompt({ text: 'Fix the typo', interrupt: true });
              const sent = state.items[0];
              assertEquals(sent?.type, 'user');
              if (sent?.type === 'user') assertEquals(sent._steered, false);
            },
          );
        },
      );
    });
  } finally {
    prefs.busySendMode = prevMode;
    resetAllClientState();
  }
});

Deno.test('R3-3: live user_message_chunk appends distinct prompts after unanswered host-seeded user bubbles', () => {
  // Distinct text prompt with image after host-seeded text-only bubble must NOT be dropped or grafted.
  const items: TimelineItem[] = [{ type: 'user', body: 'Check foo' }];
  const res = applyUserChunkToTimeline(
    items,
    [{ type: 'text', text: 'Check bar' }, { type: 'image', mimeType: 'image/png' }],
    true,
  );
  assertEquals(res, 'appended');
  assertEquals(items.length, 2);
  assertEquals(items[0]?.type === 'user' ? items[0].body : '', 'Check foo');
  assertEquals(items[0]?.type === 'user' ? (items[0].attachments?.length ?? 0) : -1, 0);
  assertEquals(items[1]?.type === 'user' ? items[1].body : '', 'Check bar');
  assertEquals(items[1]?.type === 'user' ? (items[1].attachments?.length ?? 0) : -1, 1);

  // Image-only remote prompt after host-seeded text-only bubble must append cleanly.
  const imgAfterText: TimelineItem[] = [{ type: 'user', body: 'Check foo' }];
  assertEquals(
    applyUserChunkToTimeline(imgAfterText, { type: 'image', mimeType: 'image/png' }, true),
    'appended',
  );
  assertEquals(imgAfterText.length, 2);
  assertEquals(
    imgAfterText[0]?.type === 'user' ? (imgAfterText[0].attachments?.length ?? 0) : -1,
    0,
  );
  assertEquals(
    imgAfterText[1]?.type === 'user' ? (imgAfterText[1].attachments?.length ?? 0) : -1,
    1,
  );

  // Repeat prompt arriving after full echo of the first prompt was already consumed appends a new turn.
  const repeatAfterEcho: TimelineItem[] = [{ type: 'user', body: 'Check foo' }];
  assertEquals(
    applyUserChunkToTimeline(repeatAfterEcho, { type: 'text', text: 'Check foo' }, true),
    'ignored',
  );
  assertEquals(
    applyUserChunkToTimeline(repeatAfterEcho, { type: 'text', text: 'Check foo' }, true),
    'appended',
  );
  assertEquals(repeatAfterEcho.length, 2);

  // Mismatched trailer after attachment-only host-seeded bubble appends a new turn.
  const voiceAfterImage: TimelineItem[] = [
    { type: 'user', body: '[Image attached]', attachments: [{ kind: 'image' }] },
  ];
  assertEquals(
    applyUserChunkToTimeline(voiceAfterImage, { type: 'text', text: '[Voice clip · 4s]' }, true),
    'appended',
  );
  assertEquals(voiceAfterImage.length, 2);

  // Multi-chunk echo including uploaded file trailer is still cleanly suppressed.
  const multiEcho: TimelineItem[] = [{
    type: 'user',
    body: 'Review this',
    attachments: [{ kind: 'file', label: 'report.pdf' }],
  }];
  assertEquals(
    applyUserChunkToTimeline(multiEcho, { type: 'text', text: 'Review ' }, true),
    'ignored',
  );
  assertEquals(
    applyUserChunkToTimeline(
      multiEcho,
      {
        type: 'text',
        text: 'this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]',
      },
      true,
    ),
    'ignored',
  );
  assertEquals(multiEcho.length, 1);
});
