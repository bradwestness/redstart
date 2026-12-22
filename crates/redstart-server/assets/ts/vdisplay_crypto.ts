/**
 * End-to-end encrypted WebCrypto layer (P-256 ECDH + HKDF-SHA256 + AES-256-GCM) for `/ws/vdisplay`.
 * Mirrors `crates/redstart-protocol/src/virtual_display/crypto.rs` bit-for-bit.
 */

export {
  decodeVdisplayFrame,
  type DisplayControlMode,
  type DisplayInputEvent,
  type DisplayReticle,
  encodeVdisplayFrame,
  mapClientPointToViewport,
  MAX_VDISPLAY_PLAINTEXT_BYTES,
  MAX_VDISPLAY_WIRE_FRAME_BYTES,
  validateSandboxUrl,
  VDISPLAY_PROTOCOL_VERSION,
  videoFormatMime,
  type VideoFrameFormat,
  type VirtualDisplayFrame,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_frames';

import {
  decodeVdisplayFrame,
  encodeVdisplayFrame,
  MAX_VDISPLAY_PLAINTEXT_BYTES,
  MAX_VDISPLAY_WIRE_FRAME_BYTES,
  VDISPLAY_PROTOCOL_VERSION,
  type VirtualDisplayFrame,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_frames';

const TRANSCRIPT_DOMAIN = new TextEncoder().encode('redstart-vdisplay-v1');
const INFO_C2S_KEY = new TextEncoder().encode('redstart-vdisplay-v1-c2s-key');
const INFO_S2C_KEY = new TextEncoder().encode('redstart-vdisplay-v1-s2c-key');
const INFO_C2S_IV = new TextEncoder().encode('redstart-vdisplay-v1-c2s-iv');
const INFO_S2C_IV = new TextEncoder().encode('redstart-vdisplay-v1-s2c-iv');

const DIR_C2S = 0x43;
const DIR_S2C = 0x53;

export type VdisplayRole = 'client' | 'server';

export interface VdisplayHandshakeKeypair {
  privateKey: CryptoKey;
  pubSec1: Uint8Array;
  salt: Uint8Array;
  pubKeyB64: string;
  saltB64: string;
}

export interface VdisplayServerHello {
  type: 'server_hello';
  v: number;
  pub_key: string;
  salt: string;
  fingerprint: string;
  session: VirtualDisplaySessionSummary;
}

function isSessionSummary(val: unknown): val is VirtualDisplaySessionSummary {
  if (!val || typeof val !== 'object') return false;
  return (
    'id' in val && typeof val.id === 'string' &&
    'url' in val && typeof val.url === 'string' &&
    'control_mode' in val && typeof val.control_mode === 'string'
  );
}

export function parseVdisplayServerHello(
  raw: string,
): VdisplayServerHello | { type: 'error'; message: string } {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error('Malformed virtual display handshake JSON');
  }
  if (!parsed || typeof parsed !== 'object' || !('type' in parsed)) {
    throw new Error('Invalid virtual display handshake payload');
  }
  if (parsed.type === 'error') {
    const message = 'message' in parsed && typeof parsed.message === 'string'
      ? parsed.message
      : 'Handshake rejected';
    return { type: 'error', message };
  }
  if (
    parsed.type !== 'server_hello' ||
    !('v' in parsed) || parsed.v !== VDISPLAY_PROTOCOL_VERSION ||
    !('pub_key' in parsed) || typeof parsed.pub_key !== 'string' ||
    !('salt' in parsed) || typeof parsed.salt !== 'string' ||
    !('fingerprint' in parsed) || typeof parsed.fingerprint !== 'string' ||
    !('session' in parsed) || !isSessionSummary(parsed.session)
  ) {
    throw new Error('Invalid or unsupported virtual display server_hello');
  }
  return {
    type: 'server_hello',
    v: parsed.v,
    pub_key: parsed.pub_key,
    salt: parsed.salt,
    fingerprint: parsed.fingerprint,
    session: parsed.session,
  };
}

function bytesToBase64(bytes: Uint8Array): string {
  let bin = '';
  for (let i = 0; i < bytes.length; i += 1) bin += String.fromCharCode(bytes[i] ?? 0);
  return btoa(bin);
}

function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64.trim());
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) out[i] = bin.charCodeAt(i);
  return out;
}

function concatBytes(...parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  let total = 0;
  for (const p of parts) total += p.length;
  const out = new Uint8Array(new ArrayBuffer(total));
  let offset = 0;
  for (const p of parts) {
    out.set(p, offset);
    offset += p.length;
  }
  return out;
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function encodeU64Be(seq: bigint): Uint8Array {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, seq, false);
  return out;
}

function decodeU64Be(bytes: Uint8Array, offset: number): bigint {
  return new DataView(bytes.buffer, bytes.byteOffset + offset, 8).getBigUint64(0, false);
}

export async function createVdisplayHandshake(): Promise<VdisplayHandshakeKeypair> {
  const kp = await crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    ['deriveBits'],
  );
  const rawPub = new Uint8Array(await crypto.subtle.exportKey('raw', kp.publicKey));
  if (rawPub.length !== 65 || rawPub[0] !== 0x04) {
    throw new Error('Unexpected P-256 public key format');
  }
  const salt = new Uint8Array(32);
  crypto.getRandomValues(salt);
  return {
    privateKey: kp.privateKey,
    pubSec1: rawPub,
    salt,
    pubKeyB64: bytesToBase64(rawPub),
    saltB64: bytesToBase64(salt),
  };
}

export async function finishVdisplayHandshake(
  local: VdisplayHandshakeKeypair,
  role: VdisplayRole,
  peerPubB64: string,
  peerSaltB64: string,
): Promise<{ cipher: VdisplayCipher; fingerprint: string }> {
  const peerPub = base64ToBytes(peerPubB64);
  if (peerPub.length !== 65 || peerPub[0] !== 0x04) throw new Error('Invalid peer P-256 key');
  const peerSalt = base64ToBytes(peerSaltB64);
  if (peerSalt.length !== 32) throw new Error('Invalid peer salt');
  const peerKey = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(peerPub),
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    [],
  );
  const sharedBits = new Uint8Array(
    await crypto.subtle.deriveBits({ name: 'ECDH', public: peerKey }, local.privateKey, 256),
  );
  const clientPub = role === 'client' ? local.pubSec1 : peerPub;
  const serverPub = role === 'client' ? peerPub : local.pubSec1;
  const clientSalt = role === 'client' ? local.salt : peerSalt;
  const serverSalt = role === 'client' ? peerSalt : local.salt;
  try {
    return await deriveVdisplayCipherFromShared(
      role,
      sharedBits,
      clientPub,
      serverPub,
      clientSalt,
      serverSalt,
    );
  } finally {
    sharedBits.fill(0);
  }
}

export async function deriveVdisplayCipherFromShared(
  role: VdisplayRole,
  sharedSecret: Uint8Array,
  clientPub: Uint8Array,
  serverPub: Uint8Array,
  clientSalt: Uint8Array,
  serverSalt: Uint8Array,
): Promise<{ cipher: VdisplayCipher; fingerprint: string }> {
  const transcript = concatBytes(TRANSCRIPT_DOMAIN, clientPub, serverPub, clientSalt, serverSalt);
  const transcriptHash = new Uint8Array(
    await crypto.subtle.digest('SHA-256', toArrayBuffer(transcript)),
  );
  const hkdfSalt = concatBytes(clientSalt, serverSalt);
  const hkdfBase = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(sharedSecret),
    { name: 'HKDF' },
    false,
    ['deriveBits'],
  );
  const expand = async (label: Uint8Array, len: number): Promise<Uint8Array> => {
    const info = concatBytes(label, transcriptHash);
    const bits = await crypto.subtle.deriveBits(
      { name: 'HKDF', hash: 'SHA-256', salt: toArrayBuffer(hkdfSalt), info: toArrayBuffer(info) },
      hkdfBase,
      len * 8,
    );
    return new Uint8Array(bits);
  };
  const [c2sKeyBytes, s2cKeyBytes, c2sIv, s2cIv] = await Promise.all([
    expand(INFO_C2S_KEY, 32),
    expand(INFO_S2C_KEY, 32),
    expand(INFO_C2S_IV, 4),
    expand(INFO_S2C_IV, 4),
  ]);
  const sendRaw = role === 'client' ? c2sKeyBytes : s2cKeyBytes;
  const recvRaw = role === 'client' ? s2cKeyBytes : c2sKeyBytes;
  const sendIv = role === 'client' ? c2sIv : s2cIv;
  const recvIv = role === 'client' ? s2cIv : c2sIv;
  let sendKey: CryptoKey;
  let recvKey: CryptoKey;
  try {
    [sendKey, recvKey] = await Promise.all([
      crypto.subtle.importKey('raw', toArrayBuffer(sendRaw), { name: 'AES-GCM' }, false, [
        'encrypt',
      ]),
      crypto.subtle.importKey('raw', toArrayBuffer(recvRaw), { name: 'AES-GCM' }, false, [
        'decrypt',
      ]),
    ]);
  } finally {
    c2sKeyBytes.fill(0);
    s2cKeyBytes.fill(0);
  }
  const hex = (b: number | undefined): string =>
    (b ?? 0).toString(16).padStart(2, '0').toUpperCase();
  const fingerprint = `${hex(transcriptHash[0])}${hex(transcriptHash[1])}-${
    hex(transcriptHash[2])
  }${hex(transcriptHash[3])}`;
  return {
    cipher: new VdisplayCipher(
      sendKey,
      recvKey,
      sendIv,
      recvIv,
      role === 'client' ? DIR_C2S : DIR_S2C,
      role === 'client' ? DIR_S2C : DIR_C2S,
    ),
    fingerprint,
  };
}

export class VdisplayCipher {
  private sendKey: CryptoKey | null;
  private recvKey: CryptoKey | null;
  private sendIvPrefix: Uint8Array;
  private recvIvPrefix: Uint8Array;
  private readonly sendDir: number;
  private readonly recvDir: number;
  private sendSeq = 0n;
  private recvSeq = 0n;

  constructor(
    sendKey: CryptoKey,
    recvKey: CryptoKey,
    sendIvPrefix: Uint8Array,
    recvIvPrefix: Uint8Array,
    sendDir: number,
    recvDir: number,
  ) {
    this.sendKey = sendKey;
    this.recvKey = recvKey;
    this.sendIvPrefix = sendIvPrefix;
    this.recvIvPrefix = recvIvPrefix;
    this.sendDir = sendDir;
    this.recvDir = recvDir;
  }

  async sealFrame(frame: VirtualDisplayFrame): Promise<Uint8Array<ArrayBuffer>> {
    if (!this.sendKey) throw new Error('Virtual Display cipher closed');
    const pt = encodeVdisplayFrame(frame);
    if (pt.length > MAX_VDISPLAY_PLAINTEXT_BYTES) throw new Error('Frame too large');
    const seq = this.sendSeq;
    this.sendSeq = seq + 1n;
    const seqBytes = encodeU64Be(seq);
    const nonce = concatBytes(this.sendIvPrefix, seqBytes);
    const aad = concatBytes(new Uint8Array([this.sendDir]), seqBytes);
    try {
      const ct = new Uint8Array(
        await crypto.subtle.encrypt(
          { name: 'AES-GCM', iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(aad) },
          this.sendKey,
          toArrayBuffer(pt),
        ),
      );
      return concatBytes(seqBytes, ct);
    } finally {
      pt.fill(0);
    }
  }

  async openFrame(wire: Uint8Array): Promise<VirtualDisplayFrame> {
    if (!this.recvKey) throw new Error('Virtual Display cipher closed');
    if (wire.length > MAX_VDISPLAY_WIRE_FRAME_BYTES) throw new Error('Frame too large');
    if (wire.length < 24) throw new Error('Frame too short');
    const seq = decodeU64Be(wire, 0);
    if (seq !== this.recvSeq) {
      throw new Error(`Virtual Display sequence mismatch: expected ${this.recvSeq}, got ${seq}`);
    }
    const seqBytes = wire.subarray(0, 8);
    const nonce = concatBytes(this.recvIvPrefix, seqBytes);
    const aad = concatBytes(new Uint8Array([this.recvDir]), seqBytes);
    const pt = new Uint8Array(
      await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(aad) },
        this.recvKey,
        toArrayBuffer(wire.subarray(8)),
      ),
    );
    try {
      this.recvSeq = seq + 1n;
      return decodeVdisplayFrame(pt);
    } finally {
      pt.fill(0);
    }
  }

  destroy(): void {
    this.sendKey = null;
    this.recvKey = null;
    this.sendIvPrefix.fill(0);
    this.recvIvPrefix.fill(0);
  }
}
