/** Keyed AbortController async effect slots and generalized per-key FIFO queues. */

export interface EffectContext {
  readonly signal: AbortSignal;
  readonly token: number;
  readonly isCurrent: () => boolean;
}

export interface KeyedFifoContext {
  readonly epoch: number;
  readonly isCurrent: () => boolean;
}

export function isAbortError(err: unknown): boolean {
  if (typeof DOMException !== 'undefined' && err instanceof DOMException) {
    return err.name === 'AbortError';
  }
  return err instanceof Error && err.name === 'AbortError';
}

interface SlotEntry {
  token: number;
  epoch: number;
  controller: AbortController | null;
  scopeKey: string | null;
  promise: Promise<unknown> | null;
  supersedeLink: ((next: Promise<unknown> | null) => void) | null;
  coalescedRunning: boolean;
  coalescedPending: boolean;
  coalescedPromise: Promise<void> | null;
  coalescedFn: ((ctx: EffectContext) => Promise<void>) | null;
}

function makeSlotEntry(): SlotEntry {
  return {
    token: 0,
    epoch: 0,
    controller: null,
    scopeKey: null,
    promise: null,
    supersedeLink: null,
    coalescedRunning: false,
    coalescedPending: false,
    coalescedPromise: null,
    coalescedFn: null,
  };
}

/**
 * Coordinates named asynchronous effects with genuine `AbortController` cancellation,
 * monotonic token fencing, same-scope await-chaining, and single-flight coalescing.
 */
export class EffectSlotManager {
  private readonly slots = new Map<string, SlotEntry>();

  private getOrCreate(slot: string): SlotEntry {
    let entry = this.slots.get(slot);
    if (!entry) {
      entry = makeSlotEntry();
      this.slots.set(slot, entry);
    }
    return entry;
  }

  getToken(slot: string): number {
    return this.slots.get(slot)?.token ?? 0;
  }

  isInFlight(slot: string): boolean {
    const entry = this.slots.get(slot);
    return Boolean(entry && (entry.controller !== null || entry.coalescedRunning));
  }

  cancel(slot: string): void {
    const entry = this.slots.get(slot);
    if (!entry) return;
    entry.token += 1;
    entry.epoch += 1;
    const prevLink = entry.supersedeLink;
    const prevController = entry.controller;
    entry.controller = null;
    entry.scopeKey = null;
    entry.promise = null;
    entry.supersedeLink = null;
    entry.coalescedRunning = false;
    entry.coalescedPending = false;
    entry.coalescedPromise = null;
    entry.coalescedFn = null;
    prevLink?.(null);
    prevController?.abort();
  }

  cancelAll(): void {
    for (const slot of Array.from(this.slots.keys())) {
      this.cancel(slot);
    }
  }

  reset(): void {
    this.cancelAll();
    this.slots.clear();
  }

  private startSlotRun(
    entry: SlotEntry,
    scopeKey: string | null,
    promise: Promise<unknown>,
    supersedeLink: ((next: Promise<unknown> | null) => void) | null = null,
  ): { ctx: EffectContext; token: number } {
    const token = (entry.token += 1);
    entry.epoch += 1;
    const controller = new AbortController();
    const prevScopeKey = entry.scopeKey;
    const prevLink = entry.supersedeLink;
    const prevController = entry.controller;
    entry.controller = controller;
    entry.scopeKey = scopeKey;
    entry.promise = promise;
    entry.supersedeLink = supersedeLink;
    entry.coalescedRunning = false;
    entry.coalescedPending = false;
    entry.coalescedPromise = null;
    entry.coalescedFn = null;
    prevLink?.(scopeKey !== null && prevScopeKey === scopeKey ? promise : null);
    prevController?.abort();
    const ctx: EffectContext = {
      signal: controller.signal,
      token,
      isCurrent: () => entry.token === token && !controller.signal.aborted,
    };
    return { ctx, token };
  }

  private clearSlotIfCurrent(entry: SlotEntry, token: number): void {
    if (entry.token === token) {
      entry.controller = null;
      entry.scopeKey = null;
      entry.promise = null;
      entry.supersedeLink = null;
    }
  }

  /**
   * Aborts any previous run on `slot` and runs `fn` under a fresh `AbortController` and token.
   */
  runLatest<T>(slot: string, fn: (ctx: EffectContext) => Promise<T>): Promise<T> {
    const entry = this.getOrCreate(slot);
    const deferred = Promise.withResolvers<T>();
    const { ctx, token } = this.startSlotRun(entry, null, deferred.promise);
    void (async () => {
      try {
        const value = await fn(ctx);
        deferred.resolve(value);
      } catch (err) {
        deferred.reject(err);
      } finally {
        this.clearSlotIfCurrent(entry, token);
      }
    })();
    return deferred.promise;
  }

  /**
   * Reuses an active in-flight run when `scopeKey` matches and `force` is false; otherwise
   * aborts the previous run and starts a fresh one.
   */
  runLatestOrReuse<T>(
    slot: string,
    scopeKey: string,
    options: { force?: boolean } | undefined,
    fn: (ctx: EffectContext) => Promise<T>,
  ): Promise<T> {
    const entry = this.getOrCreate(slot);
    if (
      !options?.force &&
      entry.promise !== null &&
      entry.controller !== null &&
      entry.scopeKey === scopeKey
    ) {
      return entry.promise as Promise<T>;
    }
    const deferred = Promise.withResolvers<T>();
    const { ctx, token } = this.startSlotRun(entry, scopeKey, deferred.promise);
    void (async () => {
      try {
        const value = await fn(ctx);
        deferred.resolve(value);
      } catch (err) {
        deferred.reject(err);
      } finally {
        this.clearSlotIfCurrent(entry, token);
      }
    })();
    return deferred.promise;
  }

  /**
   * Aborts any previous run on `slot` and runs `fn`. If a run is superseded by a newer run
   * sharing the same `scopeKey`, the superseded caller awaits that superseding run's completion
   * before resolving; if superseded by a different scope or cancelled, it resolves to `fallback`.
   */
  runLatestAwaitScope<T>(
    slot: string,
    scopeKey: string,
    fallback: T,
    fn: (ctx: EffectContext) => Promise<T>,
  ): Promise<T> {
    const entry = this.getOrCreate(slot);
    const deferred = Promise.withResolvers<T>();
    let supersededBy: Promise<unknown> | null = null;
    const { ctx, token } = this.startSlotRun(
      entry,
      scopeKey,
      deferred.promise,
      (nextPromise) => {
        supersededBy = nextPromise;
      },
    );
    void (async () => {
      try {
        if (ctx.isCurrent()) {
          const value = await fn(ctx);
          if (ctx.isCurrent()) {
            this.clearSlotIfCurrent(entry, token);
            deferred.resolve(value);
            return;
          }
        }
      } catch (err) {
        if (ctx.isCurrent()) {
          this.clearSlotIfCurrent(entry, token);
          deferred.reject(err);
          return;
        }
      } finally {
        this.clearSlotIfCurrent(entry, token);
      }
      if (supersededBy !== null && supersededBy !== deferred.promise) {
        try {
          deferred.resolve((await supersededBy) as T);
        } catch (err) {
          deferred.reject(err);
        }
        return;
      }
      deferred.resolve(fallback);
    })();
    return deferred.promise;
  }

  /**
   * Single-flight execution with at-most-one trailing rerun when triggered again while in flight.
   * Calling `cancel(slot)` or `cancelAll()` aborts the active request and drops any pending rerun.
   */
  runCoalesced(slot: string, fn: (ctx: EffectContext) => Promise<void>): Promise<void> {
    const entry = this.getOrCreate(slot);
    if (entry.coalescedRunning && entry.coalescedPromise) {
      entry.coalescedPending = true;
      entry.coalescedFn = fn;
      return entry.coalescedPromise;
    }
    const deferred = Promise.withResolvers<void>();
    const startEpoch = (entry.epoch += 1);
    const prevLink = entry.supersedeLink;
    const prevController = entry.controller;
    entry.controller = null;
    entry.scopeKey = null;
    entry.promise = null;
    entry.supersedeLink = null;
    entry.coalescedRunning = true;
    entry.coalescedPending = false;
    entry.coalescedPromise = deferred.promise;
    entry.coalescedFn = fn;
    prevLink?.(null);
    prevController?.abort();

    void (async () => {
      try {
        let currentFn: ((ctx: EffectContext) => Promise<void>) | null = fn;
        while (currentFn && entry.epoch === startEpoch) {
          entry.coalescedPending = false;
          const token = (entry.token += 1);
          const controller = new AbortController();
          entry.controller = controller;
          const ctx: EffectContext = {
            signal: controller.signal,
            token,
            isCurrent: () =>
              entry.epoch === startEpoch && entry.token === token && !controller.signal.aborted,
          };
          try {
            await currentFn(ctx);
          } catch (err) {
            if (!isAbortError(err) && ctx.isCurrent()) throw err;
          } finally {
            if (entry.token === token) entry.controller = null;
          }
          if (entry.epoch !== startEpoch || !entry.coalescedPending) break;
          currentFn = entry.coalescedFn;
        }
        deferred.resolve();
      } catch (err) {
        deferred.reject(err);
      } finally {
        if (entry.coalescedPromise === deferred.promise) {
          entry.coalescedRunning = false;
          entry.coalescedPending = false;
          entry.coalescedPromise = null;
          entry.coalescedFn = null;
        }
      }
    })();
    return deferred.promise;
  }
}

/**
 * Serializes asynchronous tasks per key in strict FIFO order while allowing distinct keys to
 * execute concurrently. Calling `reset()` bumps the epoch, wakes queued tasks immediately with
 * `staleFallback()`, and clears tails so stale tasks cannot mutate state after reconnects.
 */
export class KeyedFifoQueue {
  private readonly tails = new Map<string, Promise<void>>();
  private epoch = 0;
  private resetSignal = Promise.withResolvers<void>();

  getEpoch(): number {
    return this.epoch;
  }

  hasPending(key?: string): boolean {
    return key !== undefined ? this.tails.has(key) : this.tails.size > 0;
  }

  pendingCount(): number {
    return this.tails.size;
  }

  reset(): void {
    this.epoch += 1;
    this.tails.clear();
    const prevSignal = this.resetSignal;
    this.resetSignal = Promise.withResolvers<void>();
    prevSignal.resolve();
  }

  enqueue<T>(
    key: string,
    task: (ctx: KeyedFifoContext) => Promise<T>,
    staleFallback: () => T,
  ): Promise<T> {
    const epoch = this.epoch;
    const resetPromise = this.resetSignal.promise;
    const ctx: KeyedFifoContext = {
      epoch,
      isCurrent: () => this.epoch === epoch,
    };
    const prev = this.tails.get(key);
    let resolveTail!: () => void;
    const nextTail = new Promise<void>((resolve) => {
      resolveTail = resolve;
    });
    this.tails.set(key, nextTail);
    return (async (): Promise<T> => {
      try {
        if (prev) await Promise.race([prev, resetPromise]);
        if (!ctx.isCurrent()) return staleFallback();
        return await task(ctx);
      } finally {
        resolveTail();
        if (this.epoch === epoch && this.tails.get(key) === nextTail) {
          this.tails.delete(key);
        }
      }
    })();
  }
}
