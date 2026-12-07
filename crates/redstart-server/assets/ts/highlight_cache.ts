/** Highlight LRU cache, error backoff cache, in-flight deduplication, and bounded fetch queue. */
import type { SemanticHighlight } from '@rs/types';

export const HL_CACHE_MAX_ENTRIES = 128;
export const HL_CACHE_MAX_BYTES = 2 * 1024 * 1024;
export const HL_ERROR_CACHE_MAX = 64;
export const HL_ERROR_CACHE_MAX_BYTES = 512 * 1024;
export const HL_ERROR_TTL_MS = 30_000;
export const HL_TRANSIENT_ERROR_TTL_MS = 2_000;
export const HL_MAX_CLIENT_BYTES = 256 * 1024;
export const HL_MAX_CONCURRENT = 4;
export const HL_MAX_QUEUE = 64;
export const HL_FETCH_TIMEOUT_MS = 10_000;

export interface HighlightWaiter {
  check: () => boolean;
  seenAlive: boolean;
  epoch: number;
}

export interface HighlightInFlightEntry {
  promise: Promise<SemanticHighlight | null> | null;
  alwaysAlive: boolean;
  waiters: HighlightWaiter[];
}

export interface HighlightErrorEntry {
  ts: number;
  ttl: number;
  bytes: number;
}

interface HighlightCacheEntry {
  value: SemanticHighlight;
  bytes: number;
}

interface QueuedHighlightTask {
  run: () => void;
  cancel: () => void;
  shouldRun: (() => boolean) | null;
}

export interface ScheduleHighlightOptions {
  shouldRun?: (() => boolean) | null;
  onCancel?: (() => void) | null;
}

export interface HighlightCacheStats {
  cacheSize: number;
  errorCacheSize: number;
  inFlightSize: number;
  queueLength: number;
  activeFetches: number;
}

const hlCache = new Map<string, HighlightCacheEntry>();
const hlInFlight = new Map<string, HighlightInFlightEntry>();
const hlErrorCache = new Map<string, HighlightErrorEntry>();
const hlFetchQueue: QueuedHighlightTask[] = [];
let hlCacheBytes = 0;
let hlErrorCacheBytes = 0;
let hlActiveFetches = 0;
let hlSyncEpoch = 0;
let hlEpochScheduled = false;

function currentHighlightEpoch(): number {
  if (!hlEpochScheduled) {
    hlEpochScheduled = true;
    Promise.resolve().then(() => {
      hlSyncEpoch += 1;
      hlEpochScheduled = false;
    });
  }
  return hlSyncEpoch;
}

export function createHighlightInFlightEntry(): HighlightInFlightEntry {
  return { promise: null, alwaysAlive: false, waiters: [] };
}

export function getHighlightInFlight(key: string): HighlightInFlightEntry | undefined {
  return hlInFlight.get(key);
}

export function setHighlightInFlight(key: string, entry: HighlightInFlightEntry): void {
  hlInFlight.set(key, entry);
}

export function deleteHighlightInFlightIfSame(key: string, entry: HighlightInFlightEntry): void {
  if (hlInFlight.get(key) === entry) {
    hlInFlight.delete(key);
  }
}

export function addHighlightWaiter(
  entry: HighlightInFlightEntry | null | undefined,
  isAlive: (() => boolean) | null | undefined,
): void {
  if (!entry || entry.alwaysAlive) return;
  if (typeof isAlive !== 'function') {
    entry.alwaysAlive = true;
    return;
  }
  let initiallyAlive = false;
  try {
    initiallyAlive = Boolean(isAlive());
  } catch {
    initiallyAlive = false;
  }
  entry.waiters.push({
    check: isAlive,
    seenAlive: initiallyAlive,
    epoch: initiallyAlive ? -1 : currentHighlightEpoch(),
  });
}

export function isHighlightEntryAlive(entry: HighlightInFlightEntry | null | undefined): boolean {
  if (!entry) return false;
  if (entry.alwaysAlive) return true;
  for (let i = 0; i < entry.waiters.length; i++) {
    const w = entry.waiters[i];
    if (!w) continue;
    let alive = false;
    try {
      alive = Boolean(w.check());
    } catch {
      alive = false;
    }
    if (alive) {
      w.seenAlive = true;
      return true;
    }
    if (!w.seenAlive && w.epoch === hlSyncEpoch) {
      return true;
    }
  }
  return false;
}

function pruneDeadHighlightQueue(): void {
  if (hlFetchQueue.length === 0) return;
  let writeIdx = 0;
  for (let i = 0; i < hlFetchQueue.length; i++) {
    const item = hlFetchQueue[i];
    if (!item) continue;
    if (item.shouldRun && !item.shouldRun()) {
      item.cancel();
    } else {
      hlFetchQueue[writeIdx++] = item;
    }
  }
  hlFetchQueue.length = writeIdx;
}

function pumpHighlightQueue(): void {
  while (hlFetchQueue.length > 0 && hlActiveFetches < HL_MAX_CONCURRENT) {
    const next = hlFetchQueue.shift();
    if (!next) continue;
    if (next.shouldRun && !next.shouldRun()) {
      next.cancel();
      continue;
    }
    next.run();
  }
}

export function scheduleHighlightFetch<T>(
  task: () => Promise<T>,
  options: ScheduleHighlightOptions = {},
): Promise<T | null> | null {
  const shouldRun = typeof options.shouldRun === 'function' ? options.shouldRun : null;
  const onCancel = typeof options.onCancel === 'function' ? options.onCancel : null;
  if (hlActiveFetches >= HL_MAX_CONCURRENT) {
    pruneDeadHighlightQueue();
    if (hlFetchQueue.length >= HL_MAX_QUEUE) {
      return null;
    }
  }
  return new Promise<T | null>((resolve, reject) => {
    let settled = false;
    const cancel = (): void => {
      if (settled) return;
      settled = true;
      if (onCancel) onCancel();
      resolve(null);
    };
    const run = (): void => {
      if (settled) return;
      hlActiveFetches += 1;
      Promise.resolve()
        .then((): Promise<T | null> | null => {
          if (settled) return null;
          if (shouldRun && !shouldRun()) {
            settled = true;
            if (onCancel) onCancel();
            return null;
          }
          return task();
        })
        .then(
          (val) => {
            settled = true;
            resolve(val);
          },
          (err) => {
            settled = true;
            reject(err);
          },
        )
        .finally(() => {
          hlActiveFetches = Math.max(0, hlActiveFetches - 1);
          pumpHighlightQueue();
        });
    };
    if (hlActiveFetches < HL_MAX_CONCURRENT) {
      run();
    } else {
      hlFetchQueue.push({ run, cancel, shouldRun });
    }
  });
}

export function getHighlightErrorEntry(key: string): HighlightErrorEntry | undefined {
  return hlErrorCache.get(key);
}

export function deleteHighlightError(key: string): void {
  const prev = hlErrorCache.get(key);
  if (!prev) return;
  hlErrorCache.delete(key);
  hlErrorCacheBytes = Math.max(0, hlErrorCacheBytes - prev.bytes);
}

export function putHighlightError(key: string, ttlMs = HL_ERROR_TTL_MS): void {
  const bytes = String(key || '').length * 2 + 64;
  if (bytes > HL_ERROR_CACHE_MAX_BYTES) return;
  deleteHighlightError(key);
  while (
    hlErrorCache.size >= HL_ERROR_CACHE_MAX ||
    (hlErrorCacheBytes + bytes > HL_ERROR_CACHE_MAX_BYTES && hlErrorCache.size > 0)
  ) {
    const oldestKey = hlErrorCache.keys().next().value;
    if (oldestKey === undefined) break;
    deleteHighlightError(oldestKey);
  }
  hlErrorCache.set(key, { ts: Date.now(), ttl: ttlMs, bytes });
  hlErrorCacheBytes += bytes;
}

function estimateHighlightBytes(key: string, hl: SemanticHighlight | null | undefined): number {
  let spans = 0;
  if (hl && Array.isArray(hl.lines)) {
    for (let i = 0; i < hl.lines.length; i++) {
      const row = hl.lines[i];
      if (Array.isArray(row)) spans += row.length;
    }
  }
  return String(key || '').length * 2 + spans * 24 + 128;
}

export function makeHighlightCacheKey(
  code: string,
  language = '',
  path = '',
  isDiff = false,
): string {
  return `${isDiff ? 1 : 0}\0${String(language || '').trim().toLowerCase()}\0${
    String(path || '').trim()
  }\0${String(code || '')}`;
}

export function getCachedHostHighlight(
  code: string,
  language = '',
  path = '',
  isDiff = false,
): SemanticHighlight | null {
  const key = makeHighlightCacheKey(code, language, path, isDiff);
  const entry = hlCache.get(key);
  if (!entry) return null;
  // Refresh LRU recency.
  hlCache.delete(key);
  hlCache.set(key, entry);
  return entry.value;
}

export function putHostHighlightCache(key: string, value: SemanticHighlight): void {
  const bytes = estimateHighlightBytes(key, value);
  if (bytes > HL_CACHE_MAX_BYTES) return;
  const existing = hlCache.get(key);
  if (existing) {
    hlCacheBytes = Math.max(0, hlCacheBytes - existing.bytes);
    hlCache.delete(key);
  }
  while (
    hlCache.size >= HL_CACHE_MAX_ENTRIES ||
    (hlCacheBytes + bytes > HL_CACHE_MAX_BYTES && hlCache.size > 0)
  ) {
    const oldestKey = hlCache.keys().next().value;
    if (oldestKey === undefined) break;
    const oldest = hlCache.get(oldestKey);
    hlCache.delete(oldestKey);
    if (oldest) hlCacheBytes = Math.max(0, hlCacheBytes - oldest.bytes);
  }
  hlCache.set(key, { value, bytes });
  hlCacheBytes += bytes;
}

export function getHighlightCacheStatsForTest(): HighlightCacheStats {
  return {
    cacheSize: hlCache.size,
    errorCacheSize: hlErrorCache.size,
    inFlightSize: hlInFlight.size,
    queueLength: hlFetchQueue.length,
    activeFetches: hlActiveFetches,
  };
}

export function resetHighlightCachesForTest(): void {
  const queued = hlFetchQueue.splice(0, hlFetchQueue.length);
  for (const item of queued) {
    item.cancel();
  }
  hlCache.clear();
  hlInFlight.clear();
  hlErrorCache.clear();
  hlCacheBytes = 0;
  hlErrorCacheBytes = 0;
  hlActiveFetches = 0;
  hlSyncEpoch = 0;
  hlEpochScheduled = false;
}
