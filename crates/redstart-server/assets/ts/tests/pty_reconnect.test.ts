import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  createPtyHandshake,
  decodePtyFrame,
  encodePtyFrame,
  finishPtyHandshake,
} from '@rs/pty_crypto';
import {
  buildPtyClientHello,
  computePtyGraceMs,
  parsePtyServerHandshake,
  ptyBackoffDelayMs,
  PtyReconnectController,
} from '@rs/pty_reconnect';

function assertThrowsSync(fn: () => unknown, label: string): void {
  let threw = false;
  try {
    fn();
  } catch {
    threw = true;
  }
  assert(threw, `expected throw: ${label}`);
}

Deno.test(
  'pty_crypto: session_token and close frames round-trip over AEAD and reject malformed inputs',
  async () => {
    const clientKp = await createPtyHandshake();
    const serverKp = await createPtyHandshake();
    const client = await finishPtyHandshake(
      clientKp,
      'client',
      serverKp.pubKeyB64,
      serverKp.saltB64,
    );
    const server = await finishPtyHandshake(
      serverKp,
      'server',
      clientKp.pubKeyB64,
      clientKp.saltB64,
    );
    assertStrictEqual(client.fingerprint, server.fingerprint);

    const wireTok = await server.cipher.sealFrame({
      kind: 'session_token',
      sessionId: 'sid_web_1',
      resumeToken: 'tok_secret_web_42',
    });
    const openedTok = await client.cipher.openFrame(wireTok);
    assertDeepEqual(openedTok, {
      kind: 'session_token',
      sessionId: 'sid_web_1',
      resumeToken: 'tok_secret_web_42',
    });

    const wireClose = await client.cipher.sealFrame({ kind: 'close' });
    const openedClose = await server.cipher.openFrame(wireClose);
    assertDeepEqual(openedClose, { kind: 'close' });

    assertThrowsSync(
      () => encodePtyFrame({ kind: 'session_token', sessionId: '', resumeToken: 'abc' }),
      'empty sessionId',
    );
    assertThrowsSync(
      () => encodePtyFrame({ kind: 'session_token', sessionId: 'sid', resumeToken: 'bad\ntok' }),
      'control char in resumeToken',
    );
    assertThrowsSync(() => decodePtyFrame(new Uint8Array([0x07, 0x01])), 'trailing close bytes');
    assertThrowsSync(
      () => decodePtyFrame(new Uint8Array([0x06, 0x00, 0x05, 65])),
      'truncated session_token',
    );
    // Reject control characters in decoded session_token payloads.
    assertThrowsSync(
      () => decodePtyFrame(new Uint8Array([0x06, 0x00, 0x02, 65, 10, 66])),
      'control char on decode',
    );

    // Tampered ciphertext is rejected without advancing seq.
    const tampered = await server.cipher.sealFrame({ kind: 'keepalive' });
    tampered[tampered.length - 1] = (tampered[tampered.length - 1] ?? 0) ^ 0xff;
    let tamperThrew = false;
    try {
      await client.cipher.openFrame(tampered);
    } catch {
      tamperThrew = true;
    }
    assert(tamperThrew, 'tampered ciphertext must fail');

    client.cipher.destroy();
    server.cipher.destroy();
  },
);

Deno.test(
  'pty_reconnect: backoff curve, immediate wakeup, credential wipe, and grace expiry',
  async () => {
    assertStrictEqual(ptyBackoffDelayMs(1), 300);
    assertStrictEqual(ptyBackoffDelayMs(2), 1_000);
    assertStrictEqual(ptyBackoffDelayMs(6), 10_000);
    assertStrictEqual(ptyBackoffDelayMs(99), 10_000);
    assertStrictEqual(computePtyGraceMs(600), 615_000);
    assertStrictEqual(computePtyGraceMs(1), 16_000);

    let fakeNow = 1_000;
    const ctrl = new PtyReconnectController(() => fakeNow);
    ctrl.setGraceSecs(10); // effective grace = 25_000ms
    ctrl.setCredentials('sid-1', 'tok-1');
    assert(ctrl.hasCredentials());

    const attempts: number[] = [];
    let expiredCount = 0;
    const first = ctrl.scheduleNext(
      (a) => attempts.push(a),
      () => {
        expiredCount += 1;
      },
    );
    assertStrictEqual(first, 1);
    assert(ctrl.isReconnecting());

    // Online / visibility wakeup immediately fires attempt 1 without waiting for backoff timer.
    assert(ctrl.triggerImmediate());
    assertDeepEqual(attempts, [1]);
    // Calling triggerImmediate again while handshake is in flight is a no-op.
    assertStrictEqual(ctrl.triggerImmediate(), false);

    // Successful resume resets attempt counter and clears reconnecting flag.
    ctrl.onConnected();
    assertStrictEqual(ctrl.isReconnecting(), false);
    assertStrictEqual(ctrl.currentAttempt(), 0);

    // Past grace window expires credentials cleanly.
    const second = ctrl.scheduleNext(
      (a) => attempts.push(a),
      () => {
        expiredCount += 1;
      },
    );
    assertStrictEqual(second, 1);
    fakeNow += 30_000;
    assertStrictEqual(ctrl.triggerImmediate(), false);
    assertStrictEqual(expiredCount, 1);
    assertStrictEqual(ctrl.hasCredentials(), false);

    // Explicit clear wipes credentials and cancels timers cleanly.
    ctrl.setCredentials('sid-2', 'tok-2');
    ctrl.clearCredentials();
    assertStrictEqual(ctrl.getCredentials(), null);
    await Promise.resolve();
  },
);

Deno.test(
  'pty_reconnect: buildPtyClientHello and parsePtyServerHandshake handle resume & expiry',
  async () => {
    const kp = await createPtyHandshake();
    const hello = buildPtyClientHello(kp, 100, 30, '/tmp', {
      sessionId: 'sid-9',
      resumeToken: 'tok-9',
    });
    assertStrictEqual(hello.resume_session_id, 'sid-9');
    assertStrictEqual(hello.resume_token, 'tok-9');

    const okParsed = parsePtyServerHandshake(
      JSON.stringify({
        type: 'server_hello',
        v: 1,
        pub_key: 'P',
        salt: 'S',
        shell: 'zsh',
        cwd: '/work',
        fingerprint: 'AA11-BB22',
        resumed: true,
        grace_secs: 600,
      }),
    );
    assertStrictEqual(okParsed.kind, 'server_hello');
    if (okParsed.kind === 'server_hello') {
      assertStrictEqual(okParsed.hello.resumed, true);
      assertStrictEqual(okParsed.hello.grace_secs, 600);
    }

    const expParsed = parsePtyServerHandshake(
      JSON.stringify({
        type: 'error',
        code: 'session_expired',
        message: 'expired',
      }),
    );
    assertStrictEqual(expParsed.kind, 'session_expired');
  },
);
