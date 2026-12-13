import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  bytesToBase64,
  clampPtyDimensions,
  createPtyHandshake,
  derivePtyCipherFromShared,
  finishPtyHandshake,
  sanitizeSuggestedCommand,
} from '@rs/pty_crypto';

async function assertRejects(fn: () => Promise<unknown>, label: string): Promise<void> {
  let threw = false;
  try {
    await fn();
  } catch {
    threw = true;
  }
  assert(threw, `expected rejection: ${label}`);
}

Deno.test('P-256 ECDH + HKDF-SHA256 + AES-256-GCM round-trip and replay/direction rejection', async () => {
  const clientKp = await createPtyHandshake();
  const serverKp = await createPtyHandshake();
  assertStrictEqual(clientKp.privateKey.extractable, false);
  assertStrictEqual(serverKp.privateKey.extractable, false);

  const clientSide = await finishPtyHandshake(
    clientKp,
    'client',
    serverKp.pubKeyB64,
    serverKp.saltB64,
  );
  const serverSide = await finishPtyHandshake(
    serverKp,
    'server',
    clientKp.pubKeyB64,
    clientKp.saltB64,
  );

  assertStrictEqual(clientSide.fingerprint, serverSide.fingerprint);
  assertStrictEqual(clientSide.fingerprint.length, 9);

  const wire0 = await clientSide.cipher.sealFrame({
    kind: 'data',
    bytes: new TextEncoder().encode('gh auth login\r'),
  });
  const wire1 = await clientSide.cipher.sealFrame({ kind: 'resize', cols: 120, rows: 36 });

  // Out-of-order frame rejected without advancing seq.
  await assertRejects(() => serverSide.cipher.openFrame(wire1), 'out-of-order');

  // Tampered ciphertext rejected without advancing seq.
  const tampered = wire0.slice();
  tampered[tampered.length - 1] = (tampered[tampered.length - 1] ?? 0) ^ 0x01;
  await assertRejects(() => serverSide.cipher.openFrame(tampered), 'tampered');

  // Activity frames round-trip with short process name or null.
  const actWire0 = await serverSide.cipher.sealFrame({ kind: 'activity', process: 'omp' });
  const actWire1 = await serverSide.cipher.sealFrame({ kind: 'activity', process: null });
  const actOpen0 = await clientSide.cipher.openFrame(actWire0);
  const actOpen1 = await clientSide.cipher.openFrame(actWire1);
  assertDeepEqual(actOpen0, { kind: 'activity', process: 'omp' });
  assertDeepEqual(actOpen1, { kind: 'activity', process: null });

  // Valid frame 0 succeeds, then replay is rejected.
  const opened0 = await serverSide.cipher.openFrame(wire0);
  assertStrictEqual(opened0.kind, 'data');
  if (opened0.kind === 'data') {
    assertStrictEqual(new TextDecoder().decode(opened0.bytes), 'gh auth login\r');
  }
  await assertRejects(() => serverSide.cipher.openFrame(wire0), 'replay');

  // Valid frame 1 succeeds.
  const opened1 = await serverSide.cipher.openFrame(wire1);
  assertDeepEqual(opened1, { kind: 'resize', cols: 120, rows: 36 });

  // Direction isolation: reflecting client->server ciphertext back to client fails.
  await assertRejects(() => clientSide.cipher.openFrame(wire0), 'direction-isolation');

  // Server -> client exit frame round-trips.
  const exitWire = await serverSide.cipher.sealFrame({ kind: 'exit', code: 0 });
  assertDeepEqual(await clientSide.cipher.openFrame(exitWire), { kind: 'exit', code: 0 });

  clientSide.cipher.destroy();
  serverSide.cipher.destroy();
  await assertRejects(() => clientSide.cipher.sealFrame({ kind: 'keepalive' }), 'destroyed');
});

Deno.test('deterministic HKDF + AES-GCM vector matches Rust redstart-protocol bit-for-bit', async () => {
  const shared = new Uint8Array(32).fill(0x11);
  const clientPub = new Uint8Array(65).fill(0x22);
  clientPub[0] = 0x04;
  const serverPub = new Uint8Array(65).fill(0x33);
  serverPub[0] = 0x04;
  const clientSalt = new Uint8Array(32).fill(0x44);
  const serverSalt = new Uint8Array(32).fill(0x55);

  const client = await derivePtyCipherFromShared(
    'client',
    shared,
    clientPub,
    serverPub,
    clientSalt,
    serverSalt,
  );
  const server = await derivePtyCipherFromShared(
    'server',
    shared,
    clientPub,
    serverPub,
    clientSalt,
    serverSalt,
  );

  assertStrictEqual(client.fingerprint, '1C10-0EEB');
  assertStrictEqual(server.fingerprint, '1C10-0EEB');
  const wire = await client.cipher.sealFrame({
    kind: 'data',
    bytes: new TextEncoder().encode('echo secret'),
  });
  assertStrictEqual(
    bytesToBase64(wire),
    'AAAAAAAAAACoMCQeEmcSV8lQHeZmxtPHj99KlEAaPlHkEc/c',
  );
  const opened = await server.cipher.openFrame(wire);
  assertStrictEqual(opened.kind, 'data');
  if (opened.kind === 'data') {
    assertStrictEqual(new TextDecoder().decode(opened.bytes), 'echo secret');
  }
});

Deno.test('concurrent sealFrame reserves strictly monotonic distinct sequences with zero nonce reuse', async () => {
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

  const enc = new TextEncoder();
  const [wireA, wireB] = await Promise.all([
    client.cipher.sealFrame({ kind: 'data', bytes: enc.encode('first') }),
    client.cipher.sealFrame({ kind: 'data', bytes: enc.encode('second') }),
  ]);

  const seqA = new DataView(wireA.buffer, wireA.byteOffset, 8).getBigUint64(0, false);
  const seqB = new DataView(wireB.buffer, wireB.byteOffset, 8).getBigUint64(0, false);
  assertStrictEqual(seqA, 0n);
  assertStrictEqual(seqB, 1n);

  const dec = new TextDecoder();
  const openedA = await server.cipher.openFrame(wireA);
  const openedB = await server.cipher.openFrame(wireB);
  assertStrictEqual(openedA.kind, 'data');
  assertStrictEqual(openedB.kind, 'data');
  if (openedA.kind === 'data' && openedB.kind === 'data') {
    assertStrictEqual(dec.decode(openedA.bytes), 'first');
    assertStrictEqual(dec.decode(openedB.bytes), 'second');
  }
});

Deno.test('sanitizeSuggestedCommand strips CR/LF/ESC/bidi/invisible Unicode and clamps dimensions', () => {
  assertStrictEqual(
    sanitizeSuggestedCommand('  gh auth login\r\nrm -rf /\x1b[31m\u202E  '),
    'gh auth loginrm -rf /[31m',
  );
  assertStrictEqual(
    sanitizeSuggestedCommand(
      'echo\u200B \uFEFFok\u00AD\u034F\u200C\u200D\u2060\u2064\u{E0001}\u{E007F}',
    ),
    'echo ok',
  );
  assertStrictEqual(sanitizeSuggestedCommand('\u200B\uFEFF\u00AD\u{E0001}'), null);
  assertStrictEqual(sanitizeSuggestedCommand('\r\n\t\x03\x1b'), null);
  assertDeepEqual(clampPtyDimensions(2, 999), [10, 200]);
});
