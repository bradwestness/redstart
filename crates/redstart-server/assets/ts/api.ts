/** HTTP / WebSocket transport, token auth helpers, and authenticated image loading. */
import { getBasePrefix, getToken, isRecord } from '@rs/dom';
import { isAbortError } from '@rs/effect_slots';
import { appHooks, state } from '@rs/state';
import type { RpcErrorLike } from '@rs/types';

export function authHeaders(): Record<string, string> {
  const tok = getToken();
  return tok ? { Authorization: `Bearer ${tok}` } : {};
}

export function withToken(url: string): string {
  const tok = getToken();
  if (!tok) return url;
  return url + (url.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(tok);
}

interface HtmxConfigEvent extends Event {
  detail?: { headers?: Record<string, string> };
}

let htmxAuthBound = false;

export function bindHtmxAuthHeaders(): void {
  if (htmxAuthBound || typeof document === 'undefined' || !document.body) return;
  htmxAuthBound = true;
  document.body.addEventListener('htmx:configRequest', (ev: Event) => {
    const tok = getToken();
    const detail = (ev as HtmxConfigEvent).detail;
    if (tok && detail?.headers) {
      detail.headers['Authorization'] = `Bearer ${tok}`;
    }
  });
}

export class ApiHttpError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = 'ApiHttpError';
    this.status = status;
  }
}

async function readApiError(res: Response, signal?: AbortSignal): Promise<ApiHttpError> {
  if (signal?.aborted) {
    throw signal.reason ?? new DOMException('Aborted', 'AbortError');
  }
  let detail = '';
  try {
    const raw = (await res.text()).trim();
    if (signal?.aborted) {
      throw signal.reason ?? new DOMException('Aborted', 'AbortError');
    }
    if (raw) {
      try {
        const parsed: unknown = JSON.parse(raw);
        if (isRecord(parsed) && typeof parsed.error === 'string' && parsed.error.trim()) {
          detail = parsed.error.trim();
        }
      } catch {
        if (raw.length <= 300 && !raw.startsWith('<')) detail = raw;
      }
    }
  } catch (err) {
    if (signal?.aborted || isAbortError(err)) throw err;
    /* ignore non-abort response body read errors */
  }
  return new ApiHttpError(res.status, detail || `${res.status}`);
}

export interface ApiRequestOptions {
  signal?: AbortSignal;
}

async function defaultApiGet<T = unknown>(path: string, options?: ApiRequestOptions): Promise<T> {
  const init: RequestInit = options?.signal
    ? { headers: authHeaders(), signal: options.signal }
    : { headers: authHeaders() };
  const res = await fetch(getBasePrefix() + path, init);
  if (!res.ok) throw await readApiError(res, options?.signal);
  return (await res.json()) as T;
}

async function defaultApiPost<T = unknown>(
  path: string,
  body: unknown,
  options?: ApiRequestOptions,
): Promise<T | null> {
  const init: RequestInit = {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
    ...(options?.signal ? { signal: options.signal } : {}),
  };
  const res = await fetch(getBasePrefix() + path, init);
  if (!res.ok) throw await readApiError(res, options?.signal);
  const txt = await res.text();
  return txt ? (JSON.parse(txt) as T) : null;
}

function defaultRpcCall<T = unknown>(
  method: string,
  params?: Record<string, unknown>,
): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
      reject(new Error('Not connected'));
      return;
    }
    const id = state.rpcId++;
    let wirePayload: string;
    try {
      wirePayload = JSON.stringify({ jsonrpc: '2.0', id, method, params });
    } catch (err) {
      reject(err instanceof Error ? err : new Error(String(err)));
      return;
    }
    const sessionId = isRecord(params) && typeof params.sessionId === 'string'
      ? params.sessionId
      : null;
    state.pendingRpc.set(id, {
      resolve: (v) => resolve(v as T),
      reject,
      sessionId,
    });
    try {
      state.ws.send(wirePayload);
    } catch (err) {
      state.pendingRpc.delete(id);
      reject(err instanceof Error ? err : new Error(String(err)));
    }
  });
}

export interface ApiClient {
  get: <T = unknown>(path: string, options?: ApiRequestOptions) => Promise<T>;
  post: <T = unknown>(
    path: string,
    body: unknown,
    options?: ApiRequestOptions,
  ) => Promise<T | null>;
  rpcCall: <T = unknown>(method: string, params?: Record<string, unknown>) => Promise<T>;
}

export const apiClient: ApiClient = {
  get: defaultApiGet,
  post: defaultApiPost,
  rpcCall: defaultRpcCall,
};

export function resetApiClient(): void {
  apiClient.get = defaultApiGet;
  apiClient.post = defaultApiPost;
  apiClient.rpcCall = defaultRpcCall;
}

export function apiGet<T = unknown>(path: string, options?: ApiRequestOptions): Promise<T> {
  return apiClient.get<T>(path, options);
}

export function apiPost<T = unknown>(
  path: string,
  body: unknown,
  options?: ApiRequestOptions,
): Promise<T | null> {
  return apiClient.post<T>(path, body, options);
}

export function rpcCall<T = unknown>(
  method: string,
  params?: Record<string, unknown>,
): Promise<T> {
  return apiClient.rpcCall<T>(method, params);
}

appHooks.apiPost = (path, body) => apiPost(path, body);

export interface AuthImageElement {
  isConnected: boolean;
  src?: string;
  dataset: Record<string, string | undefined>;
  removeAttribute: (name: string) => void;
  _rsBlobSeq?: number;
}

export function revokeAuthImageBlob(imgEl: AuthImageElement | null | undefined): void {
  if (!imgEl) return;
  imgEl._rsBlobSeq = (imgEl._rsBlobSeq || 0) + 1;
  if (imgEl.dataset?.blobUrl) {
    try {
      URL.revokeObjectURL(imgEl.dataset.blobUrl);
    } catch {
      /* ignore revoke error */
    }
    delete imgEl.dataset.blobUrl;
    imgEl.removeAttribute('src');
  }
}

export async function loadAuthImageInto(
  imgEl: AuthImageElement | null | undefined,
  path: string,
): Promise<void> {
  if (!imgEl) return;
  const seq = (imgEl._rsBlobSeq = (imgEl._rsBlobSeq || 0) + 1);
  try {
    const res = await fetch(getBasePrefix() + path, { headers: authHeaders() });
    if (!res.ok || !imgEl.isConnected || imgEl._rsBlobSeq !== seq) return;
    const blob = await res.blob();
    if (!imgEl.isConnected || imgEl._rsBlobSeq !== seq) return;
    const objUrl = URL.createObjectURL(blob);
    if (imgEl.dataset.blobUrl) {
      try {
        URL.revokeObjectURL(imgEl.dataset.blobUrl);
      } catch {
        /* ignore revoke error */
      }
    }
    imgEl.dataset.blobUrl = objUrl;
    imgEl.src = objUrl;
  } catch {
    /* ignore network error */
  }
}

export function wsUrlForAgent(agentId: string | null | undefined): string {
  const loc = globalThis.location;
  const proto = loc?.protocol === 'https:' ? 'wss:' : 'ws:';
  const basePrefix = getBasePrefix();
  const wsBase = basePrefix === '/acp' || basePrefix.endsWith('/acp')
    ? basePrefix
    : `${basePrefix}/acp`;
  const path = agentId ? `${wsBase}/${encodeURIComponent(agentId)}` : wsBase;
  return withToken(`${proto}//${loc?.host ?? ''}${path}`);
}

export function rejectPendingRpcs(reason: string): void {
  for (const [, pending] of state.pendingRpc.entries()) {
    pending.reject(new Error(reason));
  }
  state.pendingRpc.clear();
}

export function formatRpcErrorMessage(err: unknown): string {
  if (!isRecord(err)) return String(err || 'RPC error');
  const e = err as RpcErrorLike;
  const dataObj = isRecord(e.data) ? e.data : null;
  const detailsStr = typeof e.data === 'string'
    ? e.data.trim()
    : (typeof dataObj?.details === 'string'
      ? dataObj.details.trim()
      : (typeof dataObj?.message === 'string' ? dataObj.message.trim() : ''));
  const reasonStr = typeof dataObj?.reason === 'string' ? dataObj.reason.trim() : '';
  const m = (typeof e.message === 'string' ? e.message : '').trim();
  const isGeneric = !m || /^(internal error|server error|invalid params)$/i.test(m);
  let base = detailsStr && isGeneric
    ? detailsStr
    : (m && detailsStr && detailsStr !== m ? `${m} (${detailsStr})` : (m || detailsStr));
  if (reasonStr && !base.toLowerCase().includes(reasonStr.toLowerCase())) {
    base = base ? `${base} (${reasonStr})` : reasonStr;
  }
  if (e.code === -32003 && !base.toLowerCase().includes('session_busy')) {
    base = base ? `${base} (session_busy)` : 'session_busy';
  }
  return base || JSON.stringify(err);
}
