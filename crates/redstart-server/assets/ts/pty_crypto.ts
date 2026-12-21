/**
 * End-to-end encrypted PTY WebCrypto layer (P-256 ECDH + HKDF-SHA256 + AES-256-GCM).
 * Mirrors `crates/redstart-protocol/src/pty_crypto.rs` bit-for-bit with zero third-party deps.
 */

export { MAX_SUGGESTED_COMMAND_CHARS, sanitizeSuggestedCommand } from '@rs/pty_xterm';
import {
  decodeProgramStatusPayload,
  encodeProgramStatusPayload,
  type PtyProgramStatus,
} from '@rs/pty_tabs';
export type { PtyProgramStatus };

export const PTY_PROTOCOL_VERSION = 1;
export const MAX_PTY_PLAINTEXT_BYTES = 64 * 1024;
export const MAX_PTY_WIRE_FRAME_BYTES = 8 + MAX_PTY_PLAINTEXT_BYTES + 16;

const TRANSCRIPT_DOMAIN = new TextEncoder().encode('redstart-pty-v1');
const INFO_C2S_KEY = new TextEncoder().encode('redstart-pty-v1-c2s-key');
const INFO_S2C_KEY = new TextEncoder().encode('redstart-pty-v1-s2c-key');
const INFO_C2S_IV = new TextEncoder().encode('redstart-pty-v1-c2s-iv');
const INFO_S2C_IV = new TextEncoder().encode('redstart-pty-v1-s2c-iv');

const DIR_C2S = 0x43; // 'C'
const DIR_S2C = 0x53; // 'S'

const TAG_DATA = 0x01;
const TAG_RESIZE = 0x02;
const TAG_EXIT = 0x03;
const TAG_KEEPALIVE = 0x04;
const TAG_ACTIVITY = 0x05;
const TAG_SESSION_TOKEN = 0x06;
const TAG_CLOSE = 0x07;
const TAG_PROGRAM_STATUS = 0x08;
const MAX_PTY_SESSION_ID_BYTES = 128;
const MAX_PTY_RESUME_TOKEN_BYTES = 256;

function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (c <= 0x1f || (c >= 0x7f && c <= 0x9f)) return true;
  }
  return false;
}

export type PtyRole = 'client' | 'server';

export type PtyFrame =
  | { kind: 'data'; bytes: Uint8Array }
  | { kind: 'resize'; cols: number; rows: number }
  | { kind: 'exit'; code: number }
  | { kind: 'keepalive' }
  | { kind: 'activity'; process: string | null }
  | { kind: 'session_token'; sessionId: string; resumeToken: string }
  | { kind: 'close' }
  | { kind: 'program_status'; status: PtyProgramStatus | null; detail: string | null };

export interface PtyHandshakeKeypair {
  privateKey: CryptoKey;
  pubSec1: Uint8Array;
  salt: Uint8Array;
  pubKeyB64: string;
  saltB64: string;
}

export interface PtyClientHello {
  type: 'client_hello';
  v: number;
  pub_key: string;
  salt: string;
  cols: number;
  rows: number;
  cwd?: string;
  label?: string;
  persistent?: boolean;
  resume_session_id?: string;
  resume_token?: string;
}

export interface PtyServerHello {
  type: 'server_hello';
  v: number;
  pub_key: string;
  salt: string;
  shell: string;
  cwd: string;
  fingerprint: string;
  resumed?: boolean;
  grace_secs?: number;
  session_id?: string;
  label?: string;
  persistent?: boolean;
}

export function isSecurePtyContext(): boolean {
  const hasSubtle = Boolean(globalThis.crypto && globalThis.crypto.subtle);
  if (!hasSubtle) return false;
  if (typeof globalThis.isSecureContext === 'boolean') {
    return globalThis.isSecureContext;
  }
  return true;
}

export function clampPtyDimensions(cols: number, rows: number): [number, number] {
  const c = Math.max(10, Math.min(500, Math.trunc(cols || 80)));
  const r = Math.max(4, Math.min(200, Math.trunc(rows || 24)));
  return [c, r];
}

export function bytesToBase64(bytes: Uint8Array): string {
  let bin = '';
  for (let i = 0; i < bytes.length; i += 1) {
    bin += String.fromCharCode(bytes[i] ?? 0);
  }
  return btoa(bin);
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64.trim());
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    out[i] = bin.charCodeAt(i);
  }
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
  const view = new DataView(out.buffer);
  view.setBigUint64(0, seq, false);
  return out;
}

function decodeU64Be(bytes: Uint8Array, offset: number): bigint {
  const view = new DataView(bytes.buffer, bytes.byteOffset + offset, 8);
  return view.getBigUint64(0, false);
}

export function encodePtyFrame(frame: PtyFrame): Uint8Array {
  if (frame.kind === 'data') {
    if (frame.bytes.length + 1 > MAX_PTY_PLAINTEXT_BYTES) {
      throw new Error('PTY frame exceeds maximum plaintext size');
    }
    const out = new Uint8Array(1 + frame.bytes.length);
    out[0] = TAG_DATA;
    out.set(frame.bytes, 1);
    return out;
  }
  if (frame.kind === 'resize') {
    const [cols, rows] = clampPtyDimensions(frame.cols, frame.rows);
    const out = new Uint8Array(5);
    out[0] = TAG_RESIZE;
    const view = new DataView(out.buffer);
    view.setUint16(1, cols, false);
    view.setUint16(3, rows, false);
    return out;
  }
  if (frame.kind === 'exit') {
    const out = new Uint8Array(5);
    out[0] = TAG_EXIT;
    const view = new DataView(out.buffer);
    view.setInt32(1, frame.code, false);
    return out;
  }
  if (frame.kind === 'activity') {
    const name = frame.process ? frame.process.trim().slice(0, 64) : '';
    const enc = name ? new TextEncoder().encode(name) : new Uint8Array(0);
    const out = new Uint8Array(1 + enc.length);
    out[0] = TAG_ACTIVITY;
    out.set(enc, 1);
    return out;
  }
  if (frame.kind === 'session_token') {
    const enc = new TextEncoder();
    const sid = enc.encode(frame.sessionId);
    const tok = enc.encode(frame.resumeToken);
    if (
      sid.length === 0 || sid.length > MAX_PTY_SESSION_ID_BYTES ||
      tok.length === 0 || tok.length > MAX_PTY_RESUME_TOKEN_BYTES ||
      hasControlChar(frame.sessionId) || hasControlChar(frame.resumeToken)
    ) {
      throw new Error('Invalid session_token PTY frame');
    }
    const out = new Uint8Array(3 + sid.length + tok.length);
    out[0] = TAG_SESSION_TOKEN;
    new DataView(out.buffer).setUint16(1, sid.length, false);
    out.set(sid, 3);
    out.set(tok, 3 + sid.length);
    return out;
  }
  if (frame.kind === 'close') {
    return new Uint8Array([TAG_CLOSE]);
  }
  if (frame.kind === 'program_status') {
    return encodeProgramStatusPayload(TAG_PROGRAM_STATUS, frame.status, frame.detail);
  }
  return new Uint8Array([TAG_KEEPALIVE]);
}

export function decodePtyFrame(bytes: Uint8Array): PtyFrame {
  if (bytes.length < 1) throw new Error('Empty PTY plaintext frame');
  const tag = bytes[0];
  if (tag === TAG_DATA) {
    return { kind: 'data', bytes: bytes.slice(1) };
  }
  if (tag === TAG_RESIZE) {
    if (bytes.length !== 5) throw new Error('Invalid resize PTY frame');
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const [cols, rows] = clampPtyDimensions(view.getUint16(1, false), view.getUint16(3, false));
    return { kind: 'resize', cols, rows };
  }
  if (tag === TAG_EXIT) {
    if (bytes.length !== 5) throw new Error('Invalid exit PTY frame');
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    return { kind: 'exit', code: view.getInt32(1, false) };
  }
  if (tag === TAG_KEEPALIVE && bytes.length === 1) {
    return { kind: 'keepalive' };
  }
  if (tag === TAG_ACTIVITY) {
    if (bytes.length === 1) return { kind: 'activity', process: null };
    const decoded = new TextDecoder().decode(bytes.subarray(1)).trim().slice(0, 64);
    return { kind: 'activity', process: decoded || null };
  }
  if (tag === TAG_SESSION_TOKEN) {
    if (bytes.length < 4) throw new Error('Invalid session_token PTY frame');
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const sidLen = view.getUint16(1, false);
    const payload = bytes.subarray(3);
    if (
      sidLen === 0 || sidLen > MAX_PTY_SESSION_ID_BYTES ||
      payload.length <= sidLen || payload.length - sidLen > MAX_PTY_RESUME_TOKEN_BYTES
    ) {
      throw new Error('Invalid session_token PTY frame');
    }
    const dec = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
    const sessionId = dec.decode(payload.subarray(0, sidLen));
    const resumeToken = dec.decode(payload.subarray(sidLen));
    if (hasControlChar(sessionId) || hasControlChar(resumeToken)) {
      throw new Error('Invalid session_token PTY frame');
    }
    return { kind: 'session_token', sessionId, resumeToken };
  }
  if (tag === TAG_CLOSE && bytes.length === 1) {
    return { kind: 'close' };
  }
  if (tag === TAG_PROGRAM_STATUS) {
    const { status, detail } = decodeProgramStatusPayload(bytes);
    return { kind: 'program_status', status, detail };
  }
  throw new Error('Unknown PTY frame tag');
}

export async function createPtyHandshake(): Promise<PtyHandshakeKeypair> {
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

export async function finishPtyHandshake(
  local: PtyHandshakeKeypair,
  role: PtyRole,
  peerPubB64: string,
  peerSaltB64: string,
): Promise<{ cipher: PtyCipher; fingerprint: string }> {
  const peerPub = base64ToBytes(peerPubB64);
  if (peerPub.length !== 65 || peerPub[0] !== 0x04) {
    throw new Error('Invalid peer P-256 public key');
  }
  const peerSalt = base64ToBytes(peerSaltB64);
  if (peerSalt.length !== 32) {
    throw new Error('Invalid peer handshake salt');
  }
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
    return await derivePtyCipherFromShared(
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

export async function derivePtyCipherFromShared(
  role: PtyRole,
  sharedSecret: Uint8Array,
  clientPub: Uint8Array,
  serverPub: Uint8Array,
  clientSalt: Uint8Array,
  serverSalt: Uint8Array,
): Promise<{ cipher: PtyCipher; fingerprint: string }> {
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

  const expand = async (label: Uint8Array, byteLen: number): Promise<Uint8Array> => {
    const info = concatBytes(label, transcriptHash);
    const bits = await crypto.subtle.deriveBits(
      { name: 'HKDF', hash: 'SHA-256', salt: toArrayBuffer(hkdfSalt), info: toArrayBuffer(info) },
      hkdfBase,
      byteLen * 8,
    );
    return new Uint8Array(bits);
  };

  const [c2sKeyBytes, s2cKeyBytes, c2sIv, s2cIv] = await Promise.all([
    expand(INFO_C2S_KEY, 32),
    expand(INFO_S2C_KEY, 32),
    expand(INFO_C2S_IV, 4),
    expand(INFO_S2C_IV, 4),
  ]);
  const sendKeyRaw = role === 'client' ? c2sKeyBytes : s2cKeyBytes;
  const recvKeyRaw = role === 'client' ? s2cKeyBytes : c2sKeyBytes;
  const sendIv = role === 'client' ? c2sIv : s2cIv;
  const recvIv = role === 'client' ? s2cIv : c2sIv;
  let sendKey: CryptoKey;
  let recvKey: CryptoKey;
  try {
    [sendKey, recvKey] = await Promise.all([
      crypto.subtle.importKey('raw', toArrayBuffer(sendKeyRaw), { name: 'AES-GCM' }, false, [
        'encrypt',
      ]),
      crypto.subtle.importKey('raw', toArrayBuffer(recvKeyRaw), { name: 'AES-GCM' }, false, [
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
    cipher: new PtyCipher(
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

export class PtyCipher {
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

  async sealFrame(frame: PtyFrame): Promise<Uint8Array<ArrayBuffer>> {
    if (!this.sendKey) throw new Error('PTY cipher closed');
    if (this.sendSeq >= 0xffff_ffff_ffff_ffffn) {
      throw new Error('PTY sequence overflow');
    }
    const pt = encodePtyFrame(frame);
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
    } catch (err) {
      this.destroy();
      throw err;
    } finally {
      pt.fill(0);
    }
  }

  async openFrame(wire: Uint8Array): Promise<PtyFrame> {
    if (!this.recvKey) throw new Error('PTY cipher closed');
    if (this.recvSeq >= 0xffff_ffff_ffff_ffffn) throw new Error('PTY sequence overflow');
    if (wire.length > MAX_PTY_WIRE_FRAME_BYTES) throw new Error('PTY frame too large');
    if (wire.length < 24) throw new Error('PTY frame too short');
    const seq = decodeU64Be(wire, 0);
    if (seq !== this.recvSeq) {
      throw new Error(`PTY sequence mismatch: expected ${this.recvSeq}, got ${seq}`);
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
      return decodePtyFrame(pt);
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
