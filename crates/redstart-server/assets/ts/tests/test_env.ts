/// <reference lib="deno.ns" />
/**
 * Strongly-typed pure-Deno test environment helpers for direct ES-module testing
 * of `@rs/*` modules (zero Node.js, zero `new Function`, zero `any`/`as unknown`).
 */
import { apiClient, resetApiClient } from '@rs/api';
import { resetChangesPillForTest } from '@rs/changes_pill';
import { resetComposerHistoryNav, resetComposerWrapMirrorForTest } from '@rs/composer_wrap';
import { resetConfigPopoverForTest } from '@rs/config_popover';
import { type EnvConfigOverride, setEnvConfigForTest } from '@rs/dom';
import { resetExternalCliBannerForTest } from '@rs/external_cli_banner';
import { resetFleetForTest } from '@rs/fleet';
import { resetHighlightCachesForTest } from '@rs/highlight_cache';
import { resetHostStatsForTest } from '@rs/host_stats';
import { resetInlineReviewForTest } from '@rs/inline_review';
import { resetInspectorForTest } from '@rs/inspector';
import { resetMentionsForTest } from '@rs/mentions';
import { resetNudgesForTest } from '@rs/nudges';
import { resetPushPrefsStateForTests } from '@rs/push_prefs';
import { resetPwaStateForTests } from '@rs/pwa';
import { resetServerUpdateForTest } from '@rs/server_update';
import { resetSessionsUiForTest } from '@rs/sessions';
import { resetSidebarSearchForTest } from '@rs/sidebar_search';
import { type AppHooks, appHooks, resetState } from '@rs/state';
import { resetSvgCachesForTest } from '@rs/svg_cards';
import { resetSvgExportStateForTest } from '@rs/svg_export';
import { resetTabStatusForTest } from '@rs/tab_status';
import { resetStreamSmoother } from '@rs/stream_smooth';
import { clearSmoothScrollFollow } from '@rs/timeline_scroll';
import { clearTurnTelemetryCache } from '@rs/turn_telemetry';
import { resetPrefsForTest, resetTtsForTest } from '@rs/tts';
import { resetAgentQuotaState } from '@rs/usage';
import { resetPttForTest } from '@rs/voice';
import { resetWorktreesForTest } from '@rs/worktrees';
import { resetWsReconnectForTest } from '@rs/ws_reconnect';

export {
  makeMockDocument,
  makeMockEl,
  type MockClassList,
  type MockDocument,
  type MockElement,
} from './mock_dom.ts';

export function flushAsync(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

export function resetAllClientState(envOverride: EnvConfigOverride | null = null): void {
  resetState();
  resetApiClient();
  setEnvConfigForTest(envOverride);
  resetHighlightCachesForTest();
  resetSvgCachesForTest();
  resetSvgExportStateForTest();
  resetTabStatusForTest();
  resetSessionsUiForTest();
  resetSidebarSearchForTest();
  resetConfigPopoverForTest();
  resetMentionsForTest();
  resetFleetForTest();
  resetNudgesForTest();
  resetPushPrefsStateForTests();
  resetPwaStateForTests();
  resetServerUpdateForTest();
  resetComposerHistoryNav();
  resetComposerWrapMirrorForTest();
  resetHostStatsForTest();
  resetInlineReviewForTest();
  resetChangesPillForTest();
  resetInspectorForTest();
  resetPrefsForTest();
  resetTtsForTest();
  resetPttForTest();
  resetWorktreesForTest();
  resetStreamSmoother();
  clearSmoothScrollFollow();
  clearTurnTelemetryCache();
  resetAgentQuotaState();
  resetExternalCliBannerForTest();
  resetWsReconnectForTest();
}

export async function withBrowserEnv<T>(
  overrides: Record<string, unknown>,
  fn: () => T | Promise<T>,
): Promise<T> {
  const saved = new Map<string, PropertyDescriptor | undefined>();
  for (const [key, value] of Object.entries(overrides)) {
    saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, {
      value,
      configurable: true,
      writable: true,
      enumerable: true,
    });
  }
  try {
    return await fn();
  } finally {
    for (const [key, desc] of saved.entries()) {
      if (desc) {
        Object.defineProperty(globalThis, key, desc);
      } else {
        Reflect.deleteProperty(globalThis, key);
      }
    }
  }
}

export async function withAppHooks<T>(
  overrides: Partial<AppHooks>,
  fn: () => T | Promise<T>,
): Promise<T> {
  const prev: Partial<AppHooks> = {};
  const keys = Object.keys(overrides) as Array<keyof AppHooks>;
  for (const key of keys) {
    assignHook(prev, key, appHooks[key]);
    const next = overrides[key];
    if (next !== undefined) assignHook(appHooks, key, next);
  }
  try {
    return await fn();
  } finally {
    for (const key of keys) {
      const oldVal = prev[key];
      if (oldVal !== undefined) assignHook(appHooks, key, oldVal);
    }
  }
}

function assignHook<K extends keyof AppHooks>(
  target: Partial<AppHooks>,
  key: K,
  value: AppHooks[K],
): void {
  target[key] = value;
}

export interface ApiClientOverrides {
  get?: typeof apiClient.get;
  post?: typeof apiClient.post;
  rpcCall?: typeof apiClient.rpcCall;
}

export async function withApiClient<T>(
  overrides: ApiClientOverrides,
  fn: () => T | Promise<T>,
): Promise<T> {
  const prevGet = apiClient.get;
  const prevPost = apiClient.post;
  const prevRpc = apiClient.rpcCall;
  if (overrides.get) apiClient.get = overrides.get;
  if (overrides.post) apiClient.post = overrides.post;
  if (overrides.rpcCall) apiClient.rpcCall = overrides.rpcCall;
  try {
    return await fn();
  } finally {
    apiClient.get = prevGet;
    apiClient.post = prevPost;
    apiClient.rpcCall = prevRpc;
  }
}
