/**
 * Wire types, URL sandbox validation, coordinate mapping, and binary plaintext frame codec
 * for Redstart's sandboxed virtual browser viewport (`/ws/vdisplay`).
 */

export const VDISPLAY_PROTOCOL_VERSION = 1;
export const MAX_VDISPLAY_PLAINTEXT_BYTES = 2 * 1024 * 1024;
export const MAX_VDISPLAY_WIRE_FRAME_BYTES = 8 + MAX_VDISPLAY_PLAINTEXT_BYTES + 16;

const TAG_VIDEO_FRAME = 0x01;
const TAG_STATE = 0x02;
const TAG_RETICLE = 0x03;
const TAG_INPUT = 0x04;
const TAG_CONTROL = 0x05;
const TAG_RESIZE = 0x06;
const TAG_KEEPALIVE = 0x07;
const TAG_CLOSED = 0x08;
const TAG_ERROR = 0x09;

export type DisplayControlMode = 'agent_autonomous' | 'human_control' | 'paused';
export type VideoFrameFormat = 'jpeg' | 'webp' | 'png';

export interface VirtualDisplaySessionSummary {
  id: string;
  backend: string;
  url: string;
  title: string;
  width: number;
  height: number;
  control_mode: DisplayControlMode;
  computer_use_enabled: boolean;
  viewer_count: number;
  created_at_ms: number;
  last_activity_ms: number;
  takeover_reason?: string | null;
}

export interface DisplayReticle {
  x: number;
  y: number;
  action: string;
  label?: string | null;
  expires_ms: number;
}

export type DisplayInputEvent =
  | {
    kind: 'pointer';
    action: 'move' | 'down' | 'up' | 'click' | 'double_click';
    x: number;
    y: number;
    button?: 'left' | 'middle' | 'right';
  }
  | { kind: 'wheel'; x: number; y: number; delta_x: number; delta_y: number }
  | {
    kind: 'key';
    key: string;
    down?: boolean;
    shift?: boolean;
    ctrl?: boolean;
    alt?: boolean;
    meta?: boolean;
  }
  | { kind: 'text'; text: string }
  | { kind: 'navigate'; url: string }
  | { kind: 'history'; direction: 'back' | 'forward' | 'reload' };

export type VirtualDisplayFrame =
  | {
    kind: 'video_frame';
    format: VideoFrameFormat;
    width: number;
    height: number;
    seq: number;
    payload: Uint8Array;
  }
  | { kind: 'state'; summary: VirtualDisplaySessionSummary }
  | { kind: 'reticle'; reticle: DisplayReticle }
  | { kind: 'input'; event: DisplayInputEvent }
  | { kind: 'control'; mode: DisplayControlMode }
  | { kind: 'resize'; width: number; height: number }
  | { kind: 'keepalive' }
  | { kind: 'closed'; reason: string }
  | { kind: 'error'; message: string };

/** Strictly allows only `http://`, `https://`, and `about:blank` (no userinfo or control chars). */
export function validateSandboxUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 2048) return null;
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x20 || (code >= 0x7f && code <= 0x9f)) return null;
  }
  if (trimmed.toLowerCase() === 'about:blank') return 'about:blank';
  const sep = trimmed.indexOf('://');
  if (sep <= 0) return null;
  const scheme = trimmed.slice(0, sep).toLowerCase();
  if (scheme !== 'http' && scheme !== 'https') return null;
  const rest = trimmed.slice(sep + 3);
  const authority = rest.split(/[/?#]/, 1)[0] ?? '';
  if (!authority || authority.includes('@') || authority.includes('\\')) return null;
  return `${scheme}://${rest}`;
}

/** Maps a pointer client coordinate inside a rendered canvas bounding box to viewport CSS pixels. */
export function mapClientPointToViewport(
  clientX: number,
  clientY: number,
  rect: { left: number; top: number; width: number; height: number },
  viewportW: number,
  viewportH: number,
): { x: number; y: number } {
  const rw = Math.max(1, rect.width);
  const rh = Math.max(1, rect.height);
  const nx = Math.max(0, Math.min(1, (clientX - rect.left) / rw));
  const ny = Math.max(0, Math.min(1, (clientY - rect.top) / rh));
  return {
    x: Math.round(nx * Math.max(1, viewportW) * 100) / 100,
    y: Math.round(ny * Math.max(1, viewportH) * 100) / 100,
  };
}

export function videoFormatMime(format: VideoFrameFormat): string {
  if (format === 'webp') return 'image/webp';
  if (format === 'png') return 'image/png';
  return 'image/jpeg';
}

function formatToByte(format: VideoFrameFormat): number {
  if (format === 'webp') return 2;
  if (format === 'png') return 3;
  return 1;
}

function byteToFormat(b: number): VideoFrameFormat {
  if (b === 1) return 'jpeg';
  if (b === 2) return 'webp';
  if (b === 3) return 'png';
  throw new Error(`Invalid video frame format byte: ${b}`);
}

function tagBytes(tag: number, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(1 + payload.length);
  out[0] = tag;
  out.set(payload, 1);
  return out;
}

export function encodeVdisplayFrame(frame: VirtualDisplayFrame): Uint8Array {
  const enc = new TextEncoder();
  if (frame.kind === 'video_frame') {
    const out = new Uint8Array(10 + frame.payload.length);
    out[0] = TAG_VIDEO_FRAME;
    out[1] = formatToByte(frame.format);
    const view = new DataView(out.buffer);
    view.setUint16(2, frame.width, false);
    view.setUint16(4, frame.height, false);
    view.setUint32(6, frame.seq >>> 0, false);
    out.set(frame.payload, 10);
    return out;
  }
  if (frame.kind === 'state') return tagBytes(TAG_STATE, enc.encode(JSON.stringify(frame.summary)));
  if (frame.kind === 'reticle') {
    return tagBytes(TAG_RETICLE, enc.encode(JSON.stringify(frame.reticle)));
  }
  if (frame.kind === 'input') return tagBytes(TAG_INPUT, enc.encode(JSON.stringify(frame.event)));
  if (frame.kind === 'control') {
    return tagBytes(TAG_CONTROL, enc.encode(JSON.stringify({ mode: frame.mode })));
  }
  if (frame.kind === 'resize') {
    const out = new Uint8Array(5);
    out[0] = TAG_RESIZE;
    const view = new DataView(out.buffer);
    view.setUint16(1, Math.max(320, Math.min(2560, Math.trunc(frame.width))), false);
    view.setUint16(3, Math.max(240, Math.min(1600, Math.trunc(frame.height))), false);
    return out;
  }
  if (frame.kind === 'closed') return tagBytes(TAG_CLOSED, enc.encode(frame.reason.slice(0, 512)));
  if (frame.kind === 'error') return tagBytes(TAG_ERROR, enc.encode(frame.message.slice(0, 512)));
  return new Uint8Array([TAG_KEEPALIVE]);
}

export function decodeVdisplayFrame(bytes: Uint8Array): VirtualDisplayFrame {
  if (bytes.length < 1) throw new Error('Empty virtual display frame');
  const tag = bytes[0];
  const rest = bytes.subarray(1);
  const dec = new TextDecoder('utf-8', { fatal: true });
  if (tag === TAG_VIDEO_FRAME) {
    if (rest.length < 9) throw new Error('Truncated video frame');
    const view = new DataView(rest.buffer, rest.byteOffset, rest.byteLength);
    return {
      kind: 'video_frame',
      format: byteToFormat(rest[0] ?? 0),
      width: view.getUint16(1, false),
      height: view.getUint16(3, false),
      seq: view.getUint32(5, false),
      payload: rest.slice(9),
    };
  }
  if (tag === TAG_STATE) {
    return {
      kind: 'state',
      summary: JSON.parse(dec.decode(rest)) as VirtualDisplaySessionSummary,
    };
  }
  if (tag === TAG_RETICLE) {
    return { kind: 'reticle', reticle: JSON.parse(dec.decode(rest)) as DisplayReticle };
  }
  if (tag === TAG_INPUT) {
    return { kind: 'input', event: JSON.parse(dec.decode(rest)) as DisplayInputEvent };
  }
  if (tag === TAG_CONTROL) {
    const parsed = JSON.parse(dec.decode(rest)) as { mode: DisplayControlMode };
    return { kind: 'control', mode: parsed.mode };
  }
  if (tag === TAG_RESIZE) {
    if (rest.length !== 4) throw new Error('Invalid resize frame');
    const view = new DataView(rest.buffer, rest.byteOffset, rest.byteLength);
    return { kind: 'resize', width: view.getUint16(0, false), height: view.getUint16(2, false) };
  }
  if (tag === TAG_KEEPALIVE && rest.length === 0) return { kind: 'keepalive' };
  if (tag === TAG_CLOSED) return { kind: 'closed', reason: dec.decode(rest) };
  if (tag === TAG_ERROR) return { kind: 'error', message: dec.decode(rest) };
  throw new Error(`Unknown virtual display frame tag: ${String(tag)}`);
}
