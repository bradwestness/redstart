/** Zero-dependency strict assertion helpers for offline Deno tests. */

function formatValue(value: unknown): string {
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

function deepEqualValues(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== typeof b || a === null || b === null) return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!deepEqualValues(a[i], b[i])) return false;
    }
    return true;
  }
  if (a instanceof RegExp && b instanceof RegExp) {
    return a.source === b.source && a.flags === b.flags;
  }
  if (typeof a === 'object' && typeof b === 'object') {
    const aObj = a as Record<string, unknown>;
    const bObj = b as Record<string, unknown>;
    const aKeys = Object.keys(aObj);
    const bKeys = Object.keys(bObj);
    if (aKeys.length !== bKeys.length) return false;
    for (const k of aKeys) {
      if (!Object.prototype.hasOwnProperty.call(bObj, k)) return false;
      if (!deepEqualValues(aObj[k], bObj[k])) return false;
    }
    return true;
  }
  return false;
}

export function assert(cond: unknown, msg?: string): asserts cond {
  if (!cond) {
    throw new Error(msg ?? `Expected truthy value, got ${formatValue(cond)}`);
  }
}

export function assertStrictEqual<T>(actual: T, expected: T, msg?: string): void {
  if (!Object.is(actual, expected)) {
    throw new Error(
      msg ?? `Expected ${formatValue(expected)}, got ${formatValue(actual)}`,
    );
  }
}

export function assertNotStrictEqual<T>(actual: T, unexpected: T, msg?: string): void {
  if (Object.is(actual, unexpected)) {
    throw new Error(msg ?? `Expected value not strictly equal to ${formatValue(unexpected)}`);
  }
}

export function assertDeepEqual(actual: unknown, expected: unknown, msg?: string): void {
  if (!deepEqualValues(actual, expected)) {
    throw new Error(
      msg ??
        `Deep equality failed.\nExpected: ${formatValue(expected)}\nActual:   ${
          formatValue(actual)
        }`,
    );
  }
}

export function assertMatch(actual: string, pattern: RegExp, msg?: string): void {
  if (!pattern.test(actual)) {
    throw new Error(msg ?? `Expected ${formatValue(actual)} to match ${pattern}`);
  }
}

export function fail(msg?: string): never {
  throw new Error(msg ?? 'Assertion failed');
}

export interface AssertCompat {
  ok: (cond: unknown, msg?: string) => asserts cond;
  strictEqual: <T>(actual: T, expected: T, msg?: string) => void;
  notStrictEqual: <T>(actual: T, unexpected: T, msg?: string) => void;
  deepStrictEqual: (actual: unknown, expected: unknown, msg?: string) => void;
  match: (actual: string, pattern: RegExp, msg?: string) => void;
  fail: (msg?: string) => never;
}

export const assertCompat: AssertCompat = {
  ok: assert,
  strictEqual: assertStrictEqual,
  notStrictEqual: assertNotStrictEqual,
  deepStrictEqual: assertDeepEqual,
  match: assertMatch,
  fail,
};
