/** Single-writer session, active-turns, and unified-menu coordination store. */
import { EffectSlotManager } from '@rs/effect_slots';
import { createStore } from '@rs/store';
import type { FleetSessionsPayload, UnifiedMenuFilters } from '@rs/unified_menu_logic';

export const EFFECT_SLOTS = {
  SESSION_OPEN: 'session-open',
  SILENT_SNAPSHOT: 'silent-snapshot',
  CATALOG_REFRESH: 'catalog-refresh',
  ACTIVE_TURNS: 'active-turns',
  UNIFIED_SESSIONS: 'unified-sessions',
} as const;

export type UnifiedFetchStatus = 'idle' | 'loading' | 'ready' | 'unsupported';

export interface SessionStoreState {
  readonly loadGen: number;
  readonly wsLiveEventRev: number;
  readonly activeTurnsRev: number;
  readonly activeTurnsSynced: boolean;
  readonly activeTurnsSyncedRev: number;
  readonly unifiedPayload: FleetSessionsPayload | null;
  readonly unifiedPayloadTurnsRev: number;
  readonly unifiedPayloadSyncedRev: number;
  readonly unifiedFetchStatus: UnifiedFetchStatus;
  readonly unifiedFilters: Readonly<UnifiedMenuFilters>;
}

export type SessionStoreAction =
  | { readonly type: 'session_transition_started' }
  | { readonly type: 'ws_live_event' }
  | { readonly type: 'active_turns_changed' }
  | { readonly type: 'active_turns_synced' }
  | { readonly type: 'active_turns_disconnected' }
  | { readonly type: 'agent_connect_started' }
  | { readonly type: 'unified_fetch_started' }
  | {
    readonly type: 'unified_payload_loaded';
    readonly payload: FleetSessionsPayload;
    readonly turnsRev: number;
    readonly syncedRev: number;
  }
  | {
    readonly type: 'unified_payload_patched';
    readonly payload: FleetSessionsPayload | null;
  }
  | { readonly type: 'unified_fetch_unsupported' }
  | {
    readonly type: 'unified_filters_updated';
    readonly patch: Partial<UnifiedMenuFilters>;
  }
  | { readonly type: 'unified_filters_reset_advanced' }
  | { readonly type: 'unified_menu_reset' };

function createInitialSessionStoreState(): SessionStoreState {
  return {
    loadGen: 0,
    wsLiveEventRev: 0,
    activeTurnsRev: 0,
    activeTurnsSynced: false,
    activeTurnsSyncedRev: 0,
    unifiedPayload: null,
    unifiedPayloadTurnsRev: 0,
    unifiedPayloadSyncedRev: 0,
    unifiedFetchStatus: 'idle',
    unifiedFilters: {
      tab: 'recent',
      hostId: null,
      agentId: null,
      includeArchived: false,
    },
  };
}

export function reduceSessionStore(
  prev: SessionStoreState,
  action: SessionStoreAction,
): SessionStoreState {
  switch (action.type) {
    case 'session_transition_started':
      return { ...prev, loadGen: prev.loadGen + 1 };
    case 'ws_live_event':
      return { ...prev, wsLiveEventRev: prev.wsLiveEventRev + 1 };
    case 'active_turns_changed':
      return { ...prev, activeTurnsRev: prev.activeTurnsRev + 1 };
    case 'active_turns_synced':
      return {
        ...prev,
        activeTurnsSynced: true,
        activeTurnsSyncedRev: prev.activeTurnsSyncedRev + 1,
      };
    case 'active_turns_disconnected':
      return {
        ...prev,
        activeTurnsRev: prev.activeTurnsRev + 1,
        activeTurnsSynced: false,
      };
    case 'agent_connect_started':
      return {
        ...prev,
        loadGen: prev.loadGen + 1,
        activeTurnsSynced: false,
      };
    case 'unified_fetch_started':
      if (prev.unifiedPayload || prev.unifiedFetchStatus !== 'idle') return prev;
      return { ...prev, unifiedFetchStatus: 'loading' };
    case 'unified_payload_loaded':
      return {
        ...prev,
        unifiedPayload: action.payload,
        unifiedPayloadTurnsRev: action.turnsRev,
        unifiedPayloadSyncedRev: action.syncedRev,
        unifiedFetchStatus: 'ready',
      };
    case 'unified_payload_patched':
      if (Object.is(action.payload, prev.unifiedPayload)) return prev;
      if (action.payload === null) {
        return {
          ...prev,
          unifiedPayload: null,
          unifiedPayloadTurnsRev: 0,
          unifiedPayloadSyncedRev: 0,
          unifiedFetchStatus: 'idle',
        };
      }
      return {
        ...prev,
        unifiedPayload: action.payload,
        unifiedFetchStatus: 'ready',
      };
    case 'unified_fetch_unsupported':
      if (prev.unifiedPayload || prev.unifiedFetchStatus === 'unsupported') return prev;
      return { ...prev, unifiedFetchStatus: 'unsupported' };
    case 'unified_filters_updated': {
      const nextFilters: UnifiedMenuFilters = {
        tab: action.patch.tab ?? prev.unifiedFilters.tab,
        hostId: action.patch.hostId !== undefined
          ? action.patch.hostId
          : prev.unifiedFilters.hostId,
        agentId: action.patch.agentId !== undefined
          ? action.patch.agentId
          : prev.unifiedFilters.agentId,
        includeArchived: action.patch.includeArchived ?? prev.unifiedFilters.includeArchived,
      };
      if (
        nextFilters.tab === prev.unifiedFilters.tab &&
        nextFilters.hostId === prev.unifiedFilters.hostId &&
        nextFilters.agentId === prev.unifiedFilters.agentId &&
        nextFilters.includeArchived === prev.unifiedFilters.includeArchived
      ) {
        return prev;
      }
      return { ...prev, unifiedFilters: nextFilters };
    }
    case 'unified_filters_reset_advanced':
      if (
        prev.unifiedFilters.hostId === null &&
        prev.unifiedFilters.agentId === null &&
        !prev.unifiedFilters.includeArchived
      ) {
        return prev;
      }
      return {
        ...prev,
        unifiedFilters: {
          ...prev.unifiedFilters,
          hostId: null,
          agentId: null,
          includeArchived: false,
        },
      };
    case 'unified_menu_reset':
      return {
        ...prev,
        unifiedPayload: null,
        unifiedPayloadTurnsRev: 0,
        unifiedPayloadSyncedRev: 0,
        unifiedFetchStatus: 'idle',
        unifiedFilters: {
          tab: 'recent',
          hostId: null,
          agentId: null,
          includeArchived: false,
        },
      };
  }
}

export const sessionStore = createStore(createInitialSessionStoreState, reduceSessionStore);
export const sessionEffects = new EffectSlotManager();

const wsScopeIds = new WeakMap<WebSocket, number>();
let nextWsScopeId = 1;

/** Returns a stable numeric identity for a WebSocket instance (0 when disconnected/null). */
export function getWsScopeId(ws: WebSocket | null | undefined): number {
  if (!ws) return 0;
  let id = wsScopeIds.get(ws);
  if (id === undefined) {
    id = nextWsScopeId++;
    wsScopeIds.set(ws, id);
  }
  return id;
}

export function getSessionStoreState(): SessionStoreState {
  return sessionStore.getState();
}

export function dispatchSessionAction(action: SessionStoreAction): SessionStoreState {
  return sessionStore.dispatch(action);
}

export function resetSessionStore(): void {
  sessionEffects.reset();
  sessionStore.reset();
}
