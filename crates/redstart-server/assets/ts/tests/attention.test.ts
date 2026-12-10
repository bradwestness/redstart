/// <reference lib="deno.ns" />
import {
  bindAttentionEvents,
  buildAttentionPartialUrl,
  handleAttentionJumpElement,
  handleAttentionTurnFinished,
  isAttentionPopoverOpen,
  parseAttentionSummaryDataset,
  refreshAttentionInbox,
  resetAttentionForTest,
  setAttentionPopoverOpen,
  syncAttentionSummaryFromDom,
} from '@rs/attention';
import { state } from '@rs/state';
import { computeTabStatus, resetTabStatusForTest } from '@rs/tab_status';
import { renderViewerLoadingShimmer } from '@rs/viewer';
import { connectAgent, jumpToAgentSession } from '@rs/ws';
import type { SessionRecord } from '@rs/types';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('attention: partial URL, cross-agent tab status, jump handoff, and auto-read', async () => {
  const summaryEl = makeMockEl('div', 'rs-attention-summary');
  summaryEl.dataset = { total: '3', permissions: '1', elicitations: '1', unread: '1' };
  const inboxBtn = makeMockEl('button', 'rs-inbox-btn');
  const popEl = makeMockEl('div', 'rs-attention-popover');
  popEl.hidden = true;
  const doc = makeMockDocument({
    'rs-attention-summary': summaryEl,
    'rs-inbox-btn': inboxBtn,
    'rs-attention-popover': popEl,
  });

  await withBrowserEnv({ document: doc }, async () => {
    resetAllClientState();
    resetTabStatusForTest();
    resetAttentionForTest();

    assert.strictEqual(buildAttentionPartialUrl(null), '/partials/attention');
    assert.strictEqual(
      buildAttentionPartialUrl('sess/1 2'),
      '/partials/attention?active_session=sess%2F1%202',
    );

    assert.deepStrictEqual(
      parseAttentionSummaryDataset(summaryEl as unknown as HTMLElement),
      { total: 3, blocking: 2, unread: 1 },
    );

    // Interrupted durable runs count toward blocking attention as well.
    const interruptedEl = makeMockEl('div', 'rs-attention-summary');
    interruptedEl.dataset = {
      total: '2',
      permissions: '0',
      elicitations: '0',
      interrupted: '1',
      unread: '1',
    };
    assert.deepStrictEqual(
      parseAttentionSummaryDataset(interruptedEl as unknown as HTMLElement),
      { total: 2, blocking: 1, unread: 1 },
    );

    // Human parked waits count as blocking; passive sleeping/event waits only count in total.
    const parkedEl = makeMockEl('div', 'rs-attention-summary');
    parkedEl.dataset = {
      total: '3',
      permissions: '0',
      elicitations: '0',
      interrupted: '0',
      waitingHuman: '1',
      parked: '2',
      unread: '1',
    };
    assert.deepStrictEqual(
      parseAttentionSummaryDataset(parkedEl as unknown as HTMLElement),
      { total: 3, blocking: 1, unread: 1 },
    );

    syncAttentionSummaryFromDom();
    assert.strictEqual(inboxBtn.classList.contains('has-blocking'), true);
    assert.strictEqual(inboxBtn.title, 'Needs attention (3)');
    assert.strictEqual(computeTabStatus().status, 'attention');
    assert.match(computeTabStatus().title, /2 actions needed/);

    // Clear blocking items and leave 1 unread turn while tab is hidden -> ready status.
    summaryEl.dataset.total = '1';
    summaryEl.dataset.permissions = '0';
    summaryEl.dataset.elicitations = '0';
    summaryEl.dataset.unread = '1';
    doc.hidden = true;
    syncAttentionSummaryFromDom();
    assert.strictEqual(inboxBtn.classList.contains('has-blocking'), false);
    assert.strictEqual(inboxBtn.classList.contains('has-unread'), true);
    assert.strictEqual(computeTabStatus().status, 'ready');

    // Jump handler closes popover and invokes jumpToAgentSession with full metadata.
    setAttentionPopoverOpen(true);
    assert.strictEqual(isAttentionPopoverOpen(), true);
    assert.strictEqual(popEl.hidden, false);
    const jumps: Array<{ agentId: string | null; target: SessionRecord }> = [];
    const postedPaths: string[] = [];
    await withAppHooks(
      {
        jumpToAgentSession: (agentId, target) => {
          jumps.push({ agentId, target });
          return Promise.resolve();
        },
        apiPost: (path) => {
          postedPaths.push(path);
          return Promise.resolve({ ok: true });
        },
      },
      async () => {
        const trigger = makeMockEl('button', '');
        trigger.dataset = {
          agentId: 'qwen',
          sessionId: 'sess-99',
          cwd: '/repo/work',
          title: 'Fix tests',
        };
        handleAttentionJumpElement(trigger as unknown as HTMLElement);
        await flushAsync();
        assert.strictEqual(isAttentionPopoverOpen(), false);
        assert.strictEqual(popEl.hidden, true);
        assert.strictEqual(jumps.length, 1);
        assert.strictEqual(jumps[0]?.agentId, 'qwen');
        assert.strictEqual(jumps[0]?.target.sessionId, 'sess-99');
        assert.strictEqual(jumps[0]?.target.cwd, '/repo/work');
        assert.strictEqual(jumps[0]?.target.title, 'Fix tests');

        // Auto-marks active visible session read when its turn finishes.
        doc.hidden = false;
        (doc as unknown as { visibilityState: string }).visibilityState = 'visible';
        state.sessionId = 'sess-active';
        handleAttentionTurnFinished('sess-active');
        await flushAsync();
        assert.ok(postedPaths.includes('/api/attention/sess-active/read'));
      },
    );

    resetAttentionForTest();
    resetTabStatusForTest();
  });
});

Deno.test('viewer: renderViewerLoadingShimmer emits accessible code-line skeleton', () => {
  const html = renderViewerLoadingShimmer('Loading file');
  assert.match(html, /class="rs-viewer-shimmer"/);
  assert.match(html, /role="status"/);
  assert.match(html, /aria-label="Loading file"/);
  assert.match(html, /rs-viewer-shimmer-row/);
  assert.match(html, /rs-viewer-shimmer-num/);
});

Deno.test('attention: closed-popover strip feedback shows transient notice and in-flight HTMX POST defers background GET', async () => {
  const summaryEl = makeMockEl('div', 'rs-attention-summary');
  summaryEl.dataset = {
    total: '0',
    permissions: '0',
    elicitations: '0',
    unread: '0',
    feedback: 'Already resolved on another device.',
  };
  const hostEl = makeMockEl('div', 'rs-attention-host');
  const inboxBtn = makeMockEl('button', 'rs-inbox-btn');
  const popEl = makeMockEl('div', 'rs-attention-popover');
  popEl.hidden = true;
  const activityPill = makeMockEl('span', 'rs-activity-pill');
  activityPill.hidden = true;
  const doc = makeMockDocument({
    'rs-attention-summary': summaryEl,
    'rs-attention-host': hostEl,
    'rs-inbox-btn': inboxBtn,
    'rs-attention-popover': popEl,
    'rs-activity-pill': activityPill,
  });

  const ajaxCalls: Array<{ method: string; path: string }> = [];
  await withBrowserEnv(
    {
      document: doc,
      htmx: {
        ajax: (method: string, path: string) => {
          ajaxCalls.push({ method, path });
          return Promise.resolve();
        },
      },
    },
    async () => {
      resetAllClientState();
      resetTabStatusForTest();
      resetAttentionForTest();
      bindAttentionEvents();

      // 1. Popover closed + data-feedback -> transient notice shown and attribute cleared.
      syncAttentionSummaryFromDom();
      assert.strictEqual(activityPill.hidden, false);
      assert.strictEqual(activityPill.textContent, 'Already resolved on another device.');
      assert.strictEqual(summaryEl.dataset.feedback, undefined);

      // Clear notice timer by resetting pill state before testing HTMX POST deferral.
      const pillWithTimer = activityPill as unknown as {
        _rsNoticeTimer?: ReturnType<typeof setTimeout>;
      };
      if (pillWithTimer._rsNoticeTimer !== undefined) {
        clearTimeout(pillWithTimer._rsNoticeTimer);
        pillWithTimer._rsNoticeTimer = undefined;
      }

      // 2. While an HTMX attention POST is in flight, background refreshAttentionInbox is deferred
      // instead of firing a competing GET that could race or abort the mutation.
      const reqDetail = {
        target: hostEl,
        requestConfig: { verb: 'post', path: '/partials/attention/permission' },
      };
      doc.body.dispatchEvent({ type: 'htmx:beforeRequest', detail: reqDetail });
      refreshAttentionInbox(true);
      assert.strictEqual(ajaxCalls.length, 0);

      // Completing the POST flushes the deferred refresh (when no open-popover feedback is displayed).
      doc.body.dispatchEvent({ type: 'htmx:afterRequest', detail: reqDetail });
      assert.strictEqual(ajaxCalls.length, 1);
      assert.strictEqual(ajaxCalls[0]?.method, 'GET');

      // 3. When popover IS open and the POST swap carried feedback, duplicate OOB htmx:afterSwap
      // from #rs-inbox-badge (with detail.target === hostEl) must NOT reset lastSwapHadFeedback
      // or let afterRequest wipe the open-popover feedback with a deferred GET.
      ajaxCalls.length = 0;
      const badgeEl = makeMockEl('span', 'rs-inbox-badge');
      setAttentionPopoverOpen(true);
      await flushAsync();
      ajaxCalls.length = 0; // clear the open-triggered GET
      doc.body.dispatchEvent({ type: 'htmx:beforeRequest', detail: reqDetail });
      refreshAttentionInbox(true);
      summaryEl.dataset.feedback = 'Already resolved on another device.';
      delete summaryEl.dataset.feedbackConsumed;
      doc.body.dispatchEvent({
        type: 'htmx:afterSwap',
        target: hostEl,
        detail: { target: hostEl },
      });
      doc.body.dispatchEvent({
        type: 'htmx:afterSwap',
        target: badgeEl,
        detail: { target: hostEl },
      });
      doc.body.dispatchEvent({ type: 'htmx:afterRequest', detail: reqDetail });
      assert.strictEqual(ajaxCalls.length, 0);

      await flushAsync();
      resetAttentionForTest();
      resetTabStatusForTest();
    },
  );
});

Deno.test('ws: connectAgent ws.onopen does not clobber a newer same-agent jumpToAgentSession', async () => {
  const tlEl = makeMockEl('div', 'rs-timeline');
  const titleEl = makeMockEl('strong', 'rs-session-title');
  const connEl = makeMockEl('span', 'rs-conn-status');
  const bannerEl = makeMockEl('div', 'rs-continue-banner');
  const doc = makeMockDocument({
    'rs-timeline': tlEl,
    'rs-session-title': titleEl,
    'rs-conn-status': connEl,
    'rs-continue-banner': bannerEl,
  });

  class FakeWebSocket {
    static readonly CONNECTING = 0;
    static readonly OPEN = 1;
    static readonly CLOSING = 2;
    static readonly CLOSED = 3;
    static last: FakeWebSocket | null = null;
    url: string;
    readyState = FakeWebSocket.OPEN;
    onopen: (() => Promise<void> | void) | null = null;
    onclose: (() => void) | null = null;
    onmessage: ((ev: MessageEvent) => void) | null = null;

    constructor(url: string) {
      this.url = url;
      FakeWebSocket.last = this;
    }

    send(_data: string): void {}
    close(): void {
      this.readyState = FakeWebSocket.CLOSED;
    }
  }

  let resolveSessionsList!: (val: unknown) => void;
  const sessionsGate = new Promise<unknown>((resolve) => {
    resolveSessionsList = resolve;
  });
  const openedSessions: string[] = [];

  await withBrowserEnv(
    {
      document: doc,
      WebSocket: FakeWebSocket,
      location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
    },
    async () => {
      resetAllClientState();
      await withApiClient(
        {
          rpcCall: <T>(method: string) => {
            if (method === 'initialize') {
              return Promise.resolve({ agentInfo: { name: 'Qwen', version: '1.0' } } as T);
            }
            return Promise.resolve({} as T);
          },
          get: <T>(path: string) => {
            if (path.startsWith('/api/sessions')) return sessionsGate as Promise<T>;
            if (path.startsWith('/api/active-turns')) return Promise.resolve({ turns: [] } as T);
            return Promise.resolve({} as T);
          },
          post: <T>(path: string) => {
            const m = /\/api\/sessions\/([^/]+)\/open/.exec(path);
            if (m?.[1]) openedSessions.push(decodeURIComponent(m[1]));
            return Promise.resolve({ items: [] } as T);
          },
        },
        async () => {
          await withAppHooks(
            {
              refreshAttentionInbox: () => {},
              renderSessions: () => {},
              renderTimeline: () => {},
              renderConfigOptions: () => {},
              renderUsagePill: () => {},
              syncTabStatus: () => {},
              updateAgentChipActivity: () => {},
              fetchSessionQueue: () => {},
            },
            async () => {
              state.activeAgentId = 'agy';
              await connectAgent('qwen', { sessionId: 'sess-s2', cwd: '/repo', title: 'S2' });
              const ws = FakeWebSocket.last;
              assert.ok(ws && ws.onopen);
              const onOpenPromise = Promise.resolve(ws.onopen!());
              await flushAsync();

              // While ws.onopen is awaiting refreshSessions(), user clicks another Qwen inbox item S3.
              await jumpToAgentSession('qwen', { sessionId: 'sess-s3', cwd: '/repo', title: 'S3' });
              assert.strictEqual(state.sessionId, 'sess-s3');

              // Now refreshSessions() resolves; ws.onopen must NOT overwrite S3 with stale S2.
              resolveSessionsList({
                sessions: [
                  { sessionId: 'sess-s2', cwd: '/repo', title: 'S2' },
                  { sessionId: 'sess-s3', cwd: '/repo', title: 'S3' },
                ],
              });
              await onOpenPromise;
              await flushAsync();

              assert.strictEqual(state.sessionId, 'sess-s3');
              assert.strictEqual(openedSessions[openedSessions.length - 1], 'sess-s3');
              assert.strictEqual(openedSessions.filter((s) => s === 'sess-s2').length <= 1, true);
            },
          );
        },
      );
      resetAllClientState();
    },
  );
});
