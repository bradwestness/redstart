import { assert, assertStrictEqual } from './assert.ts';
import {
  dismissPendingHumanOp,
  handleFleetOpPhoneAction,
  parsePendingHumanOp,
  resetFleetOpsForTest,
  syncPendingFleetOps,
} from '@rs/fleet_ops';
import { flushAsync, makeMockDocument, withApiClient, withBrowserEnv } from './test_env.ts';

Deno.test('parsePendingHumanOp parses homelab_op_approval and request_phone_input', () => {
  const op = parsePendingHumanOp({
    action: 'homelab_op_approval',
    id: 'op-1234',
    kind: 'homelab_op',
    title: 'Approve restart_service: caddy.service',
    reason: 'Reload updated TLS config',
    command_preview: 'systemctl --user restart caddy.service',
    host_name: 'workstation-a',
    created_at: 100,
    expires_at: 220,
  });
  assert(op !== null, 'expected parsed homelab op');
  assertStrictEqual(op.id, 'op-1234');
  assertStrictEqual(op.kind, 'homelab_op');
  assertStrictEqual(op.prompt, 'Reload updated TLS config');
  assertStrictEqual(op.command_preview, 'systemctl --user restart caddy.service');
  assertStrictEqual(op.host_name, 'workstation-a');

  const input = parsePendingHumanOp({
    action: 'request_phone_input',
    id: 'op-5678',
    kind: 'phone_input',
    input_kind: 'confirm',
    prompt: 'Deploy to staging?',
    options: ['Yes, deploy', 'Wait'],
    host_name: 'nas',
  });
  assert(input !== null, 'expected parsed phone input');
  assertStrictEqual(input.kind, 'phone_input');
  assertStrictEqual(input.input_kind, 'confirm');
  assertStrictEqual(input.options.length, 2);
  assertStrictEqual(input.options[0], 'Yes, deploy');

  assertStrictEqual(parsePendingHumanOp({ action: 'speak', text: 'hi' }), null);
});

Deno.test('handleFleetOpPhoneAction renders escaped modal and dismisses on human_op_resolved', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, () => {
    resetFleetOpsForTest();

    const handled = handleFleetOpPhoneAction({
      action: 'homelab_op_approval',
      id: 'op-xss',
      kind: 'homelab_op',
      title: 'Approve <script>alert(1)</script>',
      prompt: 'Restart <b>svc</b>',
      command_preview: 'systemctl --user restart <img src=x>',
      host_name: 'host-<evil>',
    });
    assertStrictEqual(handled, true);
    const dlg = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
    assert(dlg !== null, 'expected dialog to be mounted');
    assert(!dlg.innerHTML.includes('<script>'), 'script tag must be HTML-escaped');
    assert(
      dlg.innerHTML.includes('&lt;script&gt;alert(1)&lt;/script&gt;'),
      'escaped title expected',
    );
    assert(dlg.innerHTML.includes('&lt;img src=x&gt;'), 'escaped command preview expected');

    const resolved = handleFleetOpPhoneAction({
      action: 'human_op_resolved',
      id: 'op-xss',
    });
    assertStrictEqual(resolved, true);
    assertStrictEqual(
      doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null,
      null,
    );

    dismissPendingHumanOp('non-existent');
    resetFleetOpsForTest();
  });
});

Deno.test('syncPendingFleetOps prunes stale active and queued ops while keeping mid-fetch WS ops', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    resetFleetOpsForTest();

    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-stale-active',
      kind: 'phone_input',
      title: 'Stale Active',
      prompt: 'Old active prompt',
    });
    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-stale-queued',
      kind: 'phone_input',
      title: 'Stale Queued',
      prompt: 'Old queued prompt',
    });

    let resolveFetch!: (val: unknown) => void;
    const fetchPromise = new Promise((resolve) => {
      resolveFetch = resolve;
    });

    await withApiClient({
      get: <T>() => fetchPromise as Promise<T>,
    }, async () => {
      const syncPromise = syncPendingFleetOps();

      // Simulate a brand-new op arriving over WebSocket while the HTTP fetch is in flight.
      handleFleetOpPhoneAction({
        action: 'request_phone_input',
        id: 'op-midflight-ws',
        kind: 'phone_input',
        title: 'Fresh WS Op',
        prompt: 'Arrived mid-fetch',
      });

      resolveFetch({
        pending: [
          {
            id: 'op-server-live',
            kind: 'phone_input',
            title: 'Live Server Op',
            prompt: 'Still active on server',
          },
        ],
      });
      await syncPromise;
    });

    const activeDlg = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
    assert(activeDlg !== null, 'expected live op dialog after pruning stale active op');
    assert(
      !activeDlg.innerHTML.includes('Stale Active'),
      'stale active op must be dismissed by syncPendingFleetOps',
    );
    assert(
      activeDlg.innerHTML.includes('Fresh WS Op'),
      'mid-fetch WS op must be preserved ahead of server op',
    );

    dismissPendingHumanOp('op-midflight-ws');
    const nextDlg = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
    assert(nextDlg !== null, 'expected server live op next');
    assert(
      nextDlg.innerHTML.includes('Live Server Op'),
      'stale queued op must have been pruned, advancing straight to Live Server Op',
    );

    resetFleetOpsForTest();
  });
});

Deno.test('fleet_ops dialog dismisses cleanly on HTTP 404 and advances to next queued op', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    resetFleetOpsForTest();

    handleFleetOpPhoneAction({
      action: 'homelab_op_approval',
      id: 'op-expired',
      kind: 'homelab_op',
      title: 'Expired Op',
      prompt: 'Already timed out',
    });
    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-next',
      kind: 'phone_input',
      title: 'Next Live Op',
      prompt: 'Still waiting',
    });

    let postCalls = 0;
    await withApiClient({
      post: () => {
        postCalls += 1;
        return Promise.reject(new Error('404'));
      },
    }, async () => {
      const dlg = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
      assert(dlg !== null, 'expected op-expired dialog');
      assert(dlg.innerHTML.includes('Expired Op'));

      dlg.dispatchEvent({ type: 'cancel', preventDefault: () => {} });
      await flushAsync();
    });

    assertStrictEqual(postCalls, 1);
    const nextDlg = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
    assert(nextDlg !== null, 'expected dialog to advance to op-next after 404');
    assert(
      nextDlg.innerHTML.includes('Next Live Op'),
      'must not remain trapped on expired 404 dialog',
    );

    resetFleetOpsForTest();
  });
});

Deno.test('WS human_op_resolved beating HTTP respond does not close the next queued op and prevents double submit', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    resetFleetOpsForTest();

    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-1',
      kind: 'phone_input',
      title: 'First Op',
      prompt: 'First prompt',
    });
    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-2',
      kind: 'phone_input',
      title: 'Second Op',
      prompt: 'Second prompt',
    });

    let resolvePost!: (val: null) => void;
    const postPromise = new Promise<null>((resolve) => {
      resolvePost = resolve;
    });
    let postCalls = 0;

    await withApiClient({
      post: <T>() => {
        postCalls += 1;
        return postPromise as Promise<T | null>;
      },
    }, async () => {
      const dlg1 = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
      assert(dlg1 !== null && dlg1.innerHTML.includes('First Op'));

      // Fire cancel twice rapidly to verify re-entrancy guard prevents duplicate POSTs.
      dlg1.dispatchEvent({ type: 'cancel', preventDefault: () => {} });
      dlg1.dispatchEvent({ type: 'cancel', preventDefault: () => {} });
      assertStrictEqual(postCalls, 1, 're-entrancy guard must prevent duplicate submissions');

      // WebSocket human_op_resolved arrives BEFORE HTTP POST settles, advancing to op-2.
      handleFleetOpPhoneAction({ action: 'human_op_resolved', id: 'op-1' });
      const dlg2Before = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
      assert(dlg2Before !== null && dlg2Before.innerHTML.includes('Second Op'));

      // Now HTTP POST resolves: must NOT close op-2!
      resolvePost(null);
      await flushAsync();
    });

    const dlg2After = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
    assert(
      dlg2After !== null,
      'Second Op dialog must remain open after op-1 HTTP response settles',
    );
    assert(
      dlg2After.innerHTML.includes('Second Op'),
      'expected Second Op to stay visible without being dropped',
    );

    resetFleetOpsForTest();
  });
});

Deno.test('syncPendingFleetOps does not resurrect ops resolved locally or via WS while fetch is in flight', async () => {
  const doc = makeMockDocument();
  await withBrowserEnv({ document: doc }, async () => {
    resetFleetOpsForTest();

    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-local-submit',
      kind: 'phone_input',
      title: 'Local Submit Op',
      prompt: 'Approve locally?',
    });
    handleFleetOpPhoneAction({
      action: 'request_phone_input',
      id: 'op-ws-resolved',
      kind: 'phone_input',
      title: 'WS Resolved Op',
      prompt: 'Resolved elsewhere',
    });

    let resolveFetch!: (val: unknown) => void;
    const fetchPromise = new Promise((resolve) => {
      resolveFetch = resolve;
    });

    await withApiClient({
      get: <T>() => fetchPromise as Promise<T>,
      post: () => Promise.resolve(null),
    }, async () => {
      const syncPromise = syncPendingFleetOps();

      // User resolves op-local-submit locally while GET /api/fleet/ops/pending is in flight.
      const dlg1 = doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null;
      assert(dlg1 !== null && dlg1.innerHTML.includes('Local Submit Op'));
      dlg1.dispatchEvent({ type: 'cancel', preventDefault: () => {} });
      await flushAsync();

      // Another device resolves op-ws-resolved via WebSocket before GET settles.
      handleFleetOpPhoneAction({ action: 'human_op_resolved', id: 'op-ws-resolved' });
      assertStrictEqual(
        doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null,
        null,
      );

      // Now stale GET response containing both already-resolved ops settles.
      resolveFetch({
        pending: [
          {
            id: 'op-local-submit',
            kind: 'phone_input',
            title: 'Local Submit Op',
            prompt: 'Approve locally?',
          },
          {
            id: 'op-ws-resolved',
            kind: 'phone_input',
            title: 'WS Resolved Op',
            prompt: 'Resolved elsewhere',
          },
        ],
      });
      await syncPromise;
    });

    assertStrictEqual(
      doc.body.children.find((el) => el.id === 'rs-fleet-op-dialog') ?? null,
      null,
      'stale HTTP sync must not resurrect locally or WS-resolved ops',
    );

    resetFleetOpsForTest();
  });
});
