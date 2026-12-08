import { assert, assertStrictEqual } from './assert.ts';
import {
  createFleetBodyRequestGuard,
  type FleetHtmxEventDetail,
  isSafeFleetJumpUrl,
  readDeepLinkSessionId,
} from '@rs/fleet';

Deno.test('isSafeFleetJumpUrl permits https and loopback http while blocking unsafe schemes', () => {
  assert(isSafeFleetJumpUrl('https://gpu-rig.tail123.ts.net:8444/?session=s1'));
  assert(isSafeFleetJumpUrl('http://127.0.0.1:8444/?session=s1'));
  assert(isSafeFleetJumpUrl('http://localhost:8444/'));
  assert(!isSafeFleetJumpUrl('http://192.168.1.50:8444/'));
  assert(!isSafeFleetJumpUrl('javascript:alert(1)'));
  assert(!isSafeFleetJumpUrl('data:text/html,<script>alert(1)</script>'));
  assert(!isSafeFleetJumpUrl(''));
});

Deno.test('readDeepLinkSessionId parses session query param safely', () => {
  assertStrictEqual(readDeepLinkSessionId('?session=abc-123&foo=bar'), 'abc-123');
  assertStrictEqual(readDeepLinkSessionId('?session=%20sess-9%20'), 'sess-9');
  assertStrictEqual(readDeepLinkSessionId('?other=1'), '');
  assertStrictEqual(readDeepLinkSessionId(''), '');
});

Deno.test('createFleetBodyRequestGuard aborts superseded tab requests and blocks stale swaps', () => {
  const guard = createFleetBodyRequestGuard();
  let abortedHealth = 0;
  let abortedSchedules = 0;
  const healthXhr = {
    abort: () => {
      abortedHealth += 1;
    },
  };
  const schedulesXhr = {
    abort: () => {
      abortedSchedules += 1;
    },
  };
  const syncXhr = {
    abort: () => {
      throw new Error('sync feedback must not be aborted');
    },
  };

  // 1. Slow Health request starts.
  guard.onBeforeRequest({ target: { id: 'rs-fleet-body' }, xhr: healthXhr });
  assertStrictEqual(abortedHealth, 0);

  // Unrelated target (#rs-fleet-feedback) does not interfere with #rs-fleet-body.
  guard.onBeforeRequest({ target: { id: 'rs-fleet-feedback' }, xhr: syncXhr });
  assertStrictEqual(abortedHealth, 0);

  // 2. User quickly clicks Schedules tab -> Health XHR is aborted.
  guard.onBeforeRequest({ target: { id: 'rs-fleet-body' }, xhr: schedulesXhr });
  assertStrictEqual(abortedHealth, 1);
  assertStrictEqual(abortedSchedules, 0);

  // 3. Even if Health finishes late and enters beforeSwap, it is rejected.
  const staleSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-fleet-body' },
    xhr: healthXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(staleSwap, true);
  assertStrictEqual(staleSwap.shouldSwap, false);

  // 4. Active Schedules response is permitted while dialog is open.
  const freshSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-fleet-body' },
    xhr: schedulesXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(freshSwap, true);
  assertStrictEqual(freshSwap.shouldSwap, true);

  // 5. Closing the dialog aborts active requests and blocks late swaps.
  guard.cancelAll();
  assertStrictEqual(abortedSchedules, 1);
  const afterCloseSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-fleet-body' },
    xhr: schedulesXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(afterCloseSwap, false);
  assertStrictEqual(afterCloseSwap.shouldSwap, false);
});
