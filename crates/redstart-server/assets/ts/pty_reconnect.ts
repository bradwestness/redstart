/**
 * Pure in-memory reconnect supervisor for the Web UI Private Shell (`/ws/pty`).
 *
 * Security invariants:
 * - Resume credentials live strictly in memory (never `localStorage`, `sessionStorage`, or URLs).
 * - Credentials are wiped on explicit close, child exit, session expiry, or grace deadline.
 */

import {
  PTY_PROTOCOL_VERSION,
  type PtyCipher,
  type PtyClientHello,
  type PtyHandshakeKeypair,
  type PtyServerHello,
  sanitizeSuggestedCommand,
} from '@rs/pty_crypto';

export interface PtyResumeCreds {
  sessionId: string;
  resumeToken: string;
}

export function buildPtyClientHello(
  localKp: PtyHandshakeKeypair,
  cols: number,
  rows: number,
  cwd: string,
  resumeCreds: PtyResumeCreds | null,
): PtyClientHello {
  return {
    type: 'client_hello',
    v: PTY_PROTOCOL_VERSION,
    pub_key: localKp.pubKeyB64,
    salt: localKp.saltB64,
    cols,
    rows,
    ...(cwd ? { cwd } : {}),
    ...(resumeCreds
      ? { resume_session_id: resumeCreds.sessionId, resume_token: resumeCreds.resumeToken }
      : {}),
  };
}

export type ParsedServerHandshake =
  | { kind: 'server_hello'; hello: PtyServerHello }
  | { kind: 'session_expired'; message: string }
  | { kind: 'error'; message: string }
  | { kind: 'invalid'; message: string };

export function parsePtyServerHandshake(rawJson: string): ParsedServerHandshake {
  const parsed = JSON.parse(rawJson) as Omit<Partial<PtyServerHello>, 'type'> & {
    type?: string;
    code?: string;
    message?: string;
  };
  if (parsed.type === 'error') {
    if (parsed.code === 'session_expired') {
      return { kind: 'session_expired', message: 'Session expired — click Reconnect' };
    }
    return { kind: 'error', message: parsed.message || 'Handshake rejected' };
  }
  if (
    parsed.type !== 'server_hello' ||
    parsed.v !== PTY_PROTOCOL_VERSION ||
    typeof parsed.pub_key !== 'string' ||
    typeof parsed.salt !== 'string' ||
    typeof parsed.fingerprint !== 'string'
  ) {
    return { kind: 'invalid', message: 'Invalid server_hello' };
  }
  return {
    kind: 'server_hello',
    hello: {
      type: 'server_hello',
      v: parsed.v,
      pub_key: parsed.pub_key,
      salt: parsed.salt,
      shell: parsed.shell || 'shell',
      cwd: parsed.cwd || '',
      fingerprint: parsed.fingerprint,
      ...(parsed.resumed !== undefined ? { resumed: Boolean(parsed.resumed) } : {}),
      ...(typeof parsed.grace_secs === 'number' ? { grace_secs: parsed.grace_secs } : {}),
    },
  };
}

export function closePtySocketGracefully(
  oldWs: WebSocket | null,
  oldCipher: PtyCipher | null,
  prevSend: Promise<void>,
  sendExplicitClose: boolean,
): void {
  if (!oldWs) {
    oldCipher?.destroy();
    return;
  }
  oldWs.onopen =
    oldWs.onmessage =
    oldWs.onerror =
    oldWs.onclose =
      null;
  if (sendExplicitClose && oldCipher && oldWs.readyState === WebSocket.OPEN) {
    void prevSend
      .then(async () => {
        const wire = await oldCipher.sealFrame({ kind: 'close' });
        if (oldWs.readyState === WebSocket.OPEN) oldWs.send(wire);
      })
      .catch(() => {})
      .finally(() => {
        oldCipher.destroy();
        try {
          oldWs.close();
        } catch {
          // ignore close errors
        }
      });
    return;
  }
  oldCipher?.destroy();
  try {
    oldWs.close();
  } catch {
    // ignore close errors
  }
}

export interface PtyToastBridge {
  (opts: {
    icon: string;
    title: string;
    preview: string;
    actionLabel: string;
    onAction: () => void;
  }): void;
}

export function dispatchPtyPhoneBridgeAction(
  params: Record<string, unknown>,
  showToast: PtyToastBridge,
  onOpen: (opts: { cwd?: string; suggestedCommand: string; reason?: string }) => void,
): boolean {
  if (params.action !== 'suggest_terminal_command' || typeof params.command !== 'string') {
    return false;
  }
  const clean = sanitizeSuggestedCommand(params.command);
  if (!clean) return true;
  const reason = typeof params.reason === 'string' ? params.reason : undefined;
  const cwd = typeof params.cwd === 'string' ? params.cwd : undefined;
  showToast({
    icon: 'terminal',
    title: reason ? `Private Shell: ${reason.slice(0, 60)}` : 'Suggested Private Shell command',
    preview: clean.slice(0, 180),
    actionLabel: 'Review',
    onAction: () => onOpen({ cwd, suggestedCommand: clean, reason }),
  });
  return true;
}

const DEFAULT_GRACE_MS = 600_000;
const MIN_GRACE_MS = 10_000;
const MAX_GRACE_MS = 900_000;
const GRACE_SLACK_MS = 15_000;
const PTY_HANDSHAKE_TIMEOUT_MS = 15_000;
const BACKOFF_STEPS_MS = [300, 1_000, 2_000, 4_000, 8_000, 10_000] as const;

export function chunkUtf8ForPty(text: string, maxChunkBytes = 32 * 1024): Uint8Array[] {
  const bytes = new TextEncoder().encode(text);
  const chunks: Uint8Array[] = [];
  for (let i = 0; i < bytes.length; i += maxChunkBytes) {
    chunks.push(bytes.slice(i, i + maxChunkBytes));
  }
  return chunks;
}

export function ptyBackoffDelayMs(attempt: number): number {
  const idx = Math.max(0, Math.min(BACKOFF_STEPS_MS.length - 1, Math.trunc(attempt) - 1));
  return BACKOFF_STEPS_MS[idx] ?? 10_000;
}

export function computePtyGraceMs(graceSecs?: number): number {
  if (typeof graceSecs !== 'number' || !Number.isFinite(graceSecs) || graceSecs <= 0) {
    return DEFAULT_GRACE_MS;
  }
  const raw = Math.trunc(graceSecs * 1_000) + GRACE_SLACK_MS;
  return Math.max(MIN_GRACE_MS, Math.min(MAX_GRACE_MS, raw));
}

export class PtyReconnectController {
  private creds: PtyResumeCreds | null = null;
  private graceMs = DEFAULT_GRACE_MS;
  private attempt = 0;
  private disconnectedAt: number | null = null;
  private timerId: ReturnType<typeof setTimeout> | null = null;
  private handshakeTimerId: ReturnType<typeof setTimeout> | null = null;
  private reconnecting = false;
  private pendingCallbacks: {
    onAttempt: (attempt: number) => void;
    onExpired: () => void;
  } | null = null;
  private readonly now: () => number;

  constructor(now: () => number = () => Date.now()) {
    this.now = now;
  }

  setCredentials(sessionId: string, resumeToken: string): void {
    if (!sessionId || !resumeToken) return;
    this.creds = { sessionId, resumeToken };
  }

  setGraceSecs(graceSecs?: number): void {
    if (graceSecs !== undefined) {
      this.graceMs = computePtyGraceMs(graceSecs);
    }
  }

  hasCredentials(): boolean {
    return this.creds !== null;
  }

  getCredentials(): PtyResumeCreds | null {
    return this.creds ? { ...this.creds } : null;
  }

  isReconnecting(): boolean {
    return this.reconnecting;
  }

  currentAttempt(): number {
    return this.attempt;
  }

  armHandshakeTimeout(onTimeout: () => void, ms = PTY_HANDSHAKE_TIMEOUT_MS): void {
    this.clearHandshakeTimeout();
    this.handshakeTimerId = setTimeout(() => {
      this.handshakeTimerId = null;
      onTimeout();
    }, ms);
  }

  clearHandshakeTimeout(): void {
    if (this.handshakeTimerId !== null) {
      clearTimeout(this.handshakeTimerId);
      this.handshakeTimerId = null;
    }
  }

  onConnected(): void {
    this.clearHandshakeTimeout();
    this.cancelTimer();
    this.attempt = 0;
    this.disconnectedAt = null;
    this.reconnecting = false;
    this.pendingCallbacks = null;
  }

  clearCredentials(): void {
    this.clearHandshakeTimeout();
    this.cancelTimer();
    if (this.creds) {
      this.creds.sessionId = '';
      this.creds.resumeToken = '';
      this.creds = null;
    }
    this.attempt = 0;
    this.disconnectedAt = null;
    this.reconnecting = false;
    this.pendingCallbacks = null;
  }

  scheduleNext(onAttempt: (attempt: number) => void, onExpired: () => void): number | null {
    if (!this.creds) return null;
    this.cancelTimer();
    const nowMs = this.now();
    if (this.disconnectedAt === null) {
      this.disconnectedAt = nowMs;
    }
    if (nowMs - this.disconnectedAt >= this.graceMs) {
      this.clearCredentials();
      onExpired();
      return null;
    }
    this.attempt += 1;
    const nextAttempt = this.attempt;
    this.reconnecting = true;
    this.pendingCallbacks = { onAttempt, onExpired };
    const delay = ptyBackoffDelayMs(nextAttempt);
    this.timerId = setTimeout(() => {
      this.timerId = null;
      if (!this.creds || !this.reconnecting) return;
      if (this.disconnectedAt !== null && this.now() - this.disconnectedAt >= this.graceMs) {
        this.clearCredentials();
        onExpired();
        return;
      }
      onAttempt(nextAttempt);
    }, delay);
    return nextAttempt;
  }

  triggerImmediate(): boolean {
    if (!this.reconnecting || !this.creds || !this.pendingCallbacks) return false;
    const { onAttempt, onExpired } = this.pendingCallbacks;
    if (this.timerId === null) {
      // A resume handshake is already in flight.
      return false;
    }
    this.cancelTimer();
    if (this.disconnectedAt !== null && this.now() - this.disconnectedAt >= this.graceMs) {
      this.clearCredentials();
      onExpired();
      return false;
    }
    onAttempt(this.attempt);
    return true;
  }

  private cancelTimer(): void {
    if (this.timerId !== null) {
      clearTimeout(this.timerId);
      this.timerId = null;
    }
  }
}
