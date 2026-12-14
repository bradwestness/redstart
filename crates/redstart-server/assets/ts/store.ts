/** Zero-dependency single-writer synchronous store with queued re-entrant dispatch and slice subscriptions. */

export type StoreReducer<S, A> = (state: S, action: A) => S;
export type StoreListener<S> = (next: S, prev: S) => void;
export type SliceSelector<S, T> = (state: S) => T;
export type EqualityFn<T> = (a: T, b: T) => boolean;

export interface StoreResetOptions {
  notify?: boolean;
}

export interface Store<S, A> {
  getState(): S;
  dispatch(action: A): S;
  subscribe(listener: StoreListener<S>): () => void;
  subscribeSlice<T>(
    selector: SliceSelector<S, T>,
    listener: (next: T, prev: T) => void,
    isEqual?: EqualityFn<T>,
  ): () => void;
  reset(options?: StoreResetOptions): S;
}

/**
 * Creates a single-writer synchronous state store.
 *
 * All state transitions pass sequentially through `reducer(state, action)`. If a subscriber
 * dispatches another action synchronously during notification, that action is queued FIFO and
 * reduced only after the current notification pass finishes so listeners never observe torn or
 * out-of-order state.
 */
export function createStore<S, A>(
  createInitialState: () => S,
  reducer: StoreReducer<S, A>,
): Store<S, A> {
  let current = createInitialState();
  const listeners = new Set<StoreListener<S>>();
  const queue: A[] = [];
  let isReducing = false;
  let isNotifying = false;

  const notifyAll = (next: S, prev: S): void => {
    if (listeners.size === 0) return;
    isNotifying = true;
    try {
      for (const listener of Array.from(listeners)) {
        if (listeners.has(listener)) listener(next, prev);
      }
    } finally {
      isNotifying = false;
    }
  };

  const applyOne = (action: A): void => {
    const prev = current;
    isReducing = true;
    let next: S;
    try {
      next = reducer(prev, action);
    } finally {
      isReducing = false;
    }
    if (!Object.is(next, prev)) {
      current = next;
      notifyAll(next, prev);
    }
  };

  const drainQueue = (): void => {
    try {
      while (queue.length > 0) {
        const nextAction = queue.shift();
        if (nextAction !== undefined) applyOne(nextAction);
      }
    } catch (err) {
      queue.length = 0;
      throw err;
    }
  };

  const dispatch = (action: A): S => {
    if (isReducing) {
      throw new Error('Store reducer must not dispatch actions synchronously');
    }
    queue.push(action);
    if (isNotifying) return current;
    drainQueue();
    return current;
  };

  const subscribe = (listener: StoreListener<S>): () => void => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const subscribeSlice = <T>(
    selector: SliceSelector<S, T>,
    listener: (next: T, prev: T) => void,
    isEqual: EqualityFn<T> = Object.is,
  ): () => void => {
    let lastState = current;
    let lastSelected = selector(current);
    return subscribe((nextState, prevState) => {
      if (!Object.is(prevState, lastState)) {
        lastSelected = selector(prevState);
      }
      lastState = nextState;
      const nextSelected = selector(nextState);
      if (!isEqual(nextSelected, lastSelected)) {
        const prevSelected = lastSelected;
        lastSelected = nextSelected;
        listener(nextSelected, prevSelected);
      }
    });
  };

  const reset = (options?: StoreResetOptions): S => {
    if (isReducing || isNotifying) {
      throw new Error('Store cannot be reset synchronously during reduction or notification');
    }
    const prev = current;
    queue.length = 0;
    current = createInitialState();
    if (options?.notify && !Object.is(current, prev)) {
      try {
        notifyAll(current, prev);
      } catch (err) {
        queue.length = 0;
        throw err;
      }
      drainQueue();
    }
    return current;
  };

  return {
    getState: () => current,
    dispatch,
    subscribe,
    subscribeSlice,
    reset,
  };
}
