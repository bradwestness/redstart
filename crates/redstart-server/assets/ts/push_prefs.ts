/** Zero-relay wake-up push notifications (ntfy / UnifiedPush / Webhook / Cast) preferences panel. */
import { apiGet, apiPost, authHeaders } from '@rs/api';
import { $, getBasePrefix, isRecord } from '@rs/dom';
import { runSpeakerScan } from '@rs/speaker_scan';

export interface PushEndpointItem {
  id: string;
  label: string;
  kind: 'ntfy' | 'unifiedpush' | 'webhook' | 'cast' | string;
  url: string;
  has_auth_token: boolean;
  events: string[];
  enabled: boolean;
  device_id?: string;
  last_sent_at?: number;
  last_status?: string;
  last_error?: string;
}

interface PushEndpointsResponse {
  host_id?: string;
  host_name?: string;
  has_enabled_endpoints?: boolean;
  endpoints?: PushEndpointItem[];
}

interface PushTestResponse {
  ok?: boolean;
  status_code?: number;
  message?: string;
}

const DEFAULT_EVENTS = [
  'permission',
  'elicitation',
  'turn_completed',
  'schedule',
  'notify',
  'watch',
];

let pushEndpoints: PushEndpointItem[] = [];
let refreshSeq = 0;
const boundPushRoots = new WeakSet<HTMLElement>();

function formatKindLabel(kind: string): string {
  if (kind === 'unifiedpush') return 'UnifiedPush';
  if (kind === 'webhook') return 'Webhook';
  if (kind === 'cast') return 'Google Cast';
  return 'ntfy';
}

function syncPushKindFields(): void {
  const kind = $<HTMLSelectElement>('rs-push-kind')?.value || 'ntfy';
  const label = $<HTMLInputElement>('rs-push-label');
  const url = $<HTMLInputElement>('rs-push-url');
  const token = $<HTMLInputElement>('rs-push-token');
  const isCast = kind === 'cast';
  if (label) {
    label.placeholder = isCast
      ? 'Speaker name (e.g. Office Nest Mini)'
      : 'Target label (e.g. Tailnet ntfy)';
  }
  if (url) {
    url.placeholder = isCast
      ? 'cast://192.168.1.42:8009'
      : 'https://ntfy.my-tailnet.ts.net/redstart';
  }
  if (token) {
    token.hidden = isCast;
    if (isCast) token.value = '';
  }
}

function syncPushSectionVisibility(): void {
  const section = $('rs-pref-push-section');
  if (!section) return;
  const form = $<HTMLFormElement>('rs-pref-push-form');
  const statusEl = $('rs-pref-push-status');
  const scanEl = $('rs-speaker-scan-results');
  const hasFormOpen = Boolean(form && !form.hidden);
  const hasStatus = Boolean(statusEl && !statusEl.hidden && statusEl.textContent?.trim());
  const hasScan = Boolean(scanEl && !scanEl.hidden && scanEl.children.length > 0);
  section.hidden = pushEndpoints.length === 0 && !hasFormOpen && !hasStatus && !hasScan;
}

function setStatusMessage(msg: string, isError = false): void {
  const el = $('rs-pref-push-status');
  if (!el) return;
  el.textContent = msg;
  el.hidden = !msg;
  el.classList.toggle('rs-err-text', isError);
  syncPushSectionVisibility();
}

function updatePushBadge(endpoints: PushEndpointItem[]): void {
  const badge = $('rs-pref-push-badge');
  if (!badge) return;
  const activeCount = endpoints.filter((ep) => ep.enabled).length;
  badge.textContent = activeCount === 0 ? 'Off' : `${activeCount} active`;
}

function collectSelectedEvents(): string[] {
  const root = $('rs-push-events');
  if (!root) return [...DEFAULT_EVENTS];
  const checked: string[] = [];
  root.querySelectorAll<HTMLInputElement>('input[data-push-event]').forEach((cb) => {
    const ev = cb.dataset.pushEvent;
    if (cb.checked && ev) checked.push(ev);
  });
  return checked;
}

function resetPushForm(): void {
  const form = $<HTMLFormElement>('rs-pref-push-form');
  if (form) form.hidden = true;
  const label = $<HTMLInputElement>('rs-push-label');
  if (label) label.value = '';
  const url = $<HTMLInputElement>('rs-push-url');
  if (url) url.value = '';
  const token = $<HTMLInputElement>('rs-push-token');
  if (token) token.value = '';
  const kind = $<HTMLSelectElement>('rs-push-kind');
  if (kind) kind.value = 'ntfy';
  syncPushKindFields();
  $('rs-push-events')?.querySelectorAll<HTMLInputElement>('input[data-push-event]').forEach(
    (cb) => {
      cb.checked = true;
    },
  );
}

function renderPushList(): void {
  const listEl = $('rs-pref-push-list');
  if (!listEl) return;
  listEl.innerHTML = '';
  updatePushBadge(pushEndpoints);
  if (pushEndpoints.length === 0) {
    syncPushSectionVisibility();
    return;
  }
  syncPushSectionVisibility();

  for (const ep of pushEndpoints) {
    const row = document.createElement('div');
    row.className = 'rs-push-row';
    row.dataset.pushId = ep.id;

    const info = document.createElement('div');
    info.className = 'rs-push-info';

    const titleLine = document.createElement('div');
    titleLine.className = 'rs-push-title-line';
    const strong = document.createElement('strong');
    strong.textContent = ep.label;
    titleLine.appendChild(strong);

    const kindBadge = document.createElement('span');
    kindBadge.className = 'rs-pref-sync-badge';
    kindBadge.textContent = formatKindLabel(ep.kind);
    titleLine.appendChild(kindBadge);

    if (ep.has_auth_token) {
      const tokBadge = document.createElement('span');
      tokBadge.className = 'rs-pref-sync-badge';
      tokBadge.textContent = 'Auth';
      titleLine.appendChild(tokBadge);
    }

    if (!ep.enabled) {
      const disBadge = document.createElement('span');
      disBadge.className = 'rs-pref-sync-badge';
      disBadge.textContent = 'Paused';
      titleLine.appendChild(disBadge);
    } else if (ep.last_status === 'error') {
      const errBadge = document.createElement('span');
      errBadge.className = 'rs-pref-sync-badge';
      errBadge.textContent = 'Error';
      titleLine.appendChild(errBadge);
    }

    info.appendChild(titleLine);

    const urlLine = document.createElement('div');
    urlLine.className = 'rs-muted rs-mono';
    urlLine.textContent = ep.url;
    info.appendChild(urlLine);

    if (ep.last_status === 'error' && ep.last_error) {
      const errLine = document.createElement('div');
      errLine.className = 'rs-muted';
      errLine.textContent = `Last error: ${ep.last_error}`;
      info.appendChild(errLine);
    }

    const actions = document.createElement('div');
    actions.className = 'rs-pref-inline-ctrl';

    const testBtn = document.createElement('button');
    testBtn.type = 'button';
    testBtn.className = 'rs-sm-btn';
    testBtn.dataset.pushAction = 'test';
    testBtn.textContent = 'Test';
    testBtn.addEventListener('click', () => {
      void handleTestEndpoint(ep, testBtn);
    });
    actions.appendChild(testBtn);

    const toggleBtn = document.createElement('button');
    toggleBtn.type = 'button';
    toggleBtn.className = 'rs-sm-btn';
    toggleBtn.dataset.pushAction = 'toggle';
    toggleBtn.textContent = ep.enabled ? 'Pause' : 'Enable';
    toggleBtn.addEventListener('click', () => {
      void handleToggleEndpoint(ep, toggleBtn);
    });
    actions.appendChild(toggleBtn);

    const delBtn = document.createElement('button');
    delBtn.type = 'button';
    delBtn.className = 'rs-sm-btn';
    delBtn.dataset.pushAction = 'delete';
    delBtn.textContent = 'Delete';
    delBtn.addEventListener('click', () => {
      void handleDeleteEndpoint(ep, delBtn);
    });
    actions.appendChild(delBtn);

    row.appendChild(info);
    row.appendChild(actions);
    listEl.appendChild(row);
  }
}

async function handleTestEndpoint(
  ep: PushEndpointItem,
  btn: HTMLButtonElement,
): Promise<void> {
  btn.disabled = true;
  setStatusMessage(`Sending test push to ${ep.label}…`);
  try {
    const res = await apiPost<PushTestResponse>(
      `/api/push/endpoints/${encodeURIComponent(ep.id)}/test`,
      {},
    );
    if (res?.ok) {
      setStatusMessage(`${ep.label}: ${res.message || 'Test delivered.'}`);
    } else {
      setStatusMessage(`${ep.label}: ${res?.message || 'Delivery failed.'}`, true);
    }
    await refreshPushEndpoints({ preserveStatus: true });
  } catch (err) {
    setStatusMessage(
      err instanceof Error ? err.message : 'Failed sending test push.',
      true,
    );
  } finally {
    btn.disabled = false;
  }
}

async function handleToggleEndpoint(
  ep: PushEndpointItem,
  btn: HTMLButtonElement,
): Promise<void> {
  btn.disabled = true;
  try {
    await apiPost('/api/push/endpoints', {
      id: ep.id,
      label: ep.label,
      kind: ep.kind,
      url: ep.url,
      events: ep.events,
      enabled: !ep.enabled,
      device_id: ep.device_id,
    });
    setStatusMessage(`${ep.label} ${ep.enabled ? 'paused' : 'enabled'}.`);
    await refreshPushEndpoints({ preserveStatus: true });
  } catch (err) {
    setStatusMessage(
      err instanceof Error ? err.message : 'Failed updating push target.',
      true,
    );
  } finally {
    btn.disabled = false;
  }
}

async function handleDeleteEndpoint(
  ep: PushEndpointItem,
  btn: HTMLButtonElement,
): Promise<void> {
  btn.disabled = true;
  try {
    const res = await fetch(
      `${getBasePrefix()}/api/push/endpoints/${encodeURIComponent(ep.id)}`,
      { method: 'DELETE', headers: authHeaders() },
    );
    if (!res.ok) {
      let detail = `HTTP ${res.status}`;
      try {
        const parsed: unknown = await res.json();
        if (isRecord(parsed) && typeof parsed.error === 'string' && parsed.error) {
          detail = parsed.error;
        }
      } catch { /* ignore */ }
      throw new Error(detail);
    }
    setStatusMessage(`Removed ${ep.label}.`);
    await refreshPushEndpoints({ preserveStatus: true });
  } catch (err) {
    setStatusMessage(
      err instanceof Error ? err.message : 'Failed deleting push target.',
      true,
    );
  } finally {
    btn.disabled = false;
  }
}

async function handleSaveEndpoint(ev: Event): Promise<void> {
  ev.preventDefault();
  const kind = $<HTMLSelectElement>('rs-push-kind')?.value || 'ntfy';
  const label = $<HTMLInputElement>('rs-push-label')?.value.trim() || '';
  const url = $<HTMLInputElement>('rs-push-url')?.value.trim() || '';
  const authToken = $<HTMLInputElement>('rs-push-token')?.value.trim() || '';
  const events = collectSelectedEvents();
  if (!label || !url) {
    setStatusMessage('Label and endpoint URL are required.', true);
    return;
  }
  if (events.length === 0) {
    setStatusMessage('Select at least one push event.', true);
    return;
  }
  const saveBtn = $<HTMLButtonElement>('rs-push-save');
  if (saveBtn) saveBtn.disabled = true;
  try {
    await apiPost('/api/push/endpoints', {
      label,
      kind,
      url,
      auth_token: authToken || undefined,
      events,
      enabled: true,
    });
    resetPushForm();
    setStatusMessage(`Saved push target "${label}".`);
    await refreshPushEndpoints({ preserveStatus: true });
  } catch (err) {
    setStatusMessage(
      err instanceof Error ? err.message : 'Failed saving push target.',
      true,
    );
  } finally {
    if (saveBtn) saveBtn.disabled = false;
  }
}

export async function refreshPushEndpoints(
  opts?: { preserveStatus?: boolean },
): Promise<void> {
  const seq = ++refreshSeq;
  if (!opts?.preserveStatus) setStatusMessage('');
  try {
    const data = await apiGet<PushEndpointsResponse>('/api/push/endpoints');
    if (seq !== refreshSeq) return;
    pushEndpoints = Array.isArray(data?.endpoints) ? data.endpoints : [];
    renderPushList();
  } catch (err) {
    if (seq !== refreshSeq) return;
    setStatusMessage(
      err instanceof Error ? err.message : 'Unable to load push targets.',
      true,
    );
  }
}

export function initPushPrefs(): void {
  const section = $('rs-pref-push-section');
  if (!section || boundPushRoots.has(section)) return;
  boundPushRoots.add(section);

  const scanBtn = $<HTMLButtonElement>('rs-speaker-scan-btn');
  if (scanBtn) {
    scanBtn.addEventListener('click', () => {
      void runSpeakerScan(scanBtn, {
        defaultEvents: DEFAULT_EVENTS,
        existingUrls: () => new Set(pushEndpoints.map((ep) => ep.url)),
        setStatus: setStatusMessage,
        onAdded: () => refreshPushEndpoints({ preserveStatus: true }),
      });
    });
  }
  const kindSel = $<HTMLSelectElement>('rs-push-kind');
  if (kindSel) {
    kindSel.addEventListener('change', syncPushKindFields);
    syncPushKindFields();
  }

  const toggleBtn = $('rs-pref-push-add-toggle');
  if (toggleBtn) {
    toggleBtn.addEventListener('click', () => {
      const form = $<HTMLFormElement>('rs-pref-push-form');
      if (form) form.hidden = !form.hidden;
      syncPushSectionVisibility();
    });
  }
  const cancelBtn = $('rs-push-cancel');
  if (cancelBtn) {
    cancelBtn.addEventListener('click', () => {
      resetPushForm();
      setStatusMessage('');
      syncPushSectionVisibility();
    });
  }
  const form = $<HTMLFormElement>('rs-pref-push-form');
  if (form) {
    form.addEventListener('submit', (ev) => {
      void handleSaveEndpoint(ev);
    });
  }
}

export function resetPushPrefsStateForTests(): void {
  pushEndpoints = [];
  refreshSeq = 0;
}
