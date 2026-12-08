/** Interactive modals for MCP `request_phone_input` and approval-gated `homelab_op` actions. */
import * as api from '@rs/api';
import { escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { showTransientNotice } from '@rs/state';

export interface PendingHumanOp {
  id: string;
  kind: 'phone_input' | 'homelab_op';
  input_kind?: string;
  title: string;
  prompt: string;
  options: string[];
  op?: string;
  target?: string;
  scope?: string;
  reason?: string;
  command_preview?: string;
  host_name: string;
  created_at: number;
  expires_at: number;
}

export interface HumanOpReplyPayload {
  approved: boolean;
  text?: string;
  selected_option?: string;
  attachment_path?: string;
  mime_type?: string;
}

const DIALOG_ID = 'rs-fleet-op-dialog';
const MAX_RESOLVED_OP_IDS = 128;
let activeOpId: string | null = null;
let activeDialogEl: HTMLDialogElement | null = null;
let syncSeq = 0;
const pendingQueue: PendingHumanOp[] = [];
const resolvedOpIds = new Set<string>();

function rememberResolvedOpId(id: string): void {
  const trimmed = id.trim();
  if (!trimmed) return;
  resolvedOpIds.delete(trimmed);
  resolvedOpIds.add(trimmed);
  while (resolvedOpIds.size > MAX_RESOLVED_OP_IDS) {
    const oldest = resolvedOpIds.values().next().value;
    if (oldest === undefined) break;
    resolvedOpIds.delete(oldest);
  }
}

export function parsePendingHumanOp(raw: unknown): PendingHumanOp | null {
  if (!isRecord(raw)) return null;
  const id = typeof raw.id === 'string' ? raw.id.trim() : '';
  const action = typeof raw.action === 'string' ? raw.action : '';
  const rawKind = typeof raw.kind === 'string' ? raw.kind : '';
  const kind: PendingHumanOp['kind'] | null =
    rawKind === 'homelab_op' || action === 'homelab_op_approval'
      ? 'homelab_op'
      : rawKind === 'phone_input' || action === 'request_phone_input'
      ? 'phone_input'
      : null;
  if (!id || !kind) return null;
  const title = typeof raw.title === 'string' && raw.title.trim()
    ? raw.title.trim()
    : kind === 'homelab_op'
    ? 'Approve Homelab Operation'
    : 'Agent Input Request';
  const prompt = typeof raw.prompt === 'string' && raw.prompt.trim()
    ? raw.prompt.trim()
    : typeof raw.reason === 'string'
    ? raw.reason.trim()
    : '';
  const options = Array.isArray(raw.options)
    ? raw.options.filter((v): v is string => typeof v === 'string' && v.trim().length > 0)
    : [];
  return {
    id,
    kind,
    input_kind: typeof raw.input_kind === 'string' ? raw.input_kind : undefined,
    title,
    prompt,
    options,
    op: typeof raw.op === 'string' ? raw.op : undefined,
    target: typeof raw.target === 'string' ? raw.target : undefined,
    scope: typeof raw.scope === 'string' ? raw.scope : undefined,
    reason: typeof raw.reason === 'string' ? raw.reason : undefined,
    command_preview: typeof raw.command_preview === 'string' ? raw.command_preview : undefined,
    host_name: typeof raw.host_name === 'string' && raw.host_name.trim()
      ? raw.host_name.trim()
      : 'this host',
    created_at: typeof raw.created_at === 'number' ? raw.created_at : 0,
    expires_at: typeof raw.expires_at === 'number' ? raw.expires_at : 0,
  };
}

export function enqueuePendingHumanOp(op: PendingHumanOp): void {
  if (
    resolvedOpIds.has(op.id) ||
    activeOpId === op.id ||
    pendingQueue.some((item) => item.id === op.id)
  ) {
    return;
  }
  pendingQueue.push(op);
  if (!activeOpId) showNextPendingOp();
}

export function dismissPendingHumanOp(id: string): void {
  rememberResolvedOpId(id);
  const idx = pendingQueue.findIndex((item) => item.id === id);
  if (idx >= 0) pendingQueue.splice(idx, 1);
  if (activeOpId === id) {
    closeActiveDialog();
    showNextPendingOp();
  }
}

export function handleFleetOpPhoneAction(params: Record<string, unknown>): boolean {
  const action = typeof params.action === 'string' ? params.action : '';
  if (action === 'human_op_resolved') {
    const id = typeof params.id === 'string' ? params.id : '';
    if (id) dismissPendingHumanOp(id);
    return true;
  }
  if (action === 'request_phone_input' || action === 'homelab_op_approval') {
    const parsed = parsePendingHumanOp(params);
    if (parsed) enqueuePendingHumanOp(parsed);
    return true;
  }
  return false;
}

export async function syncPendingFleetOps(): Promise<void> {
  const seq = ++syncSeq;
  const beforeIds = new Set<string>(pendingQueue.map((item) => item.id));
  if (activeOpId) beforeIds.add(activeOpId);
  try {
    const data = await api.apiGet<unknown>('/api/fleet/ops/pending');
    if (seq !== syncSeq || !isRecord(data) || !Array.isArray(data.pending)) return;
    const liveOps: PendingHumanOp[] = [];
    const liveIds = new Set<string>();
    for (const raw of data.pending) {
      const parsed = parsePendingHumanOp(raw);
      if (parsed && !resolvedOpIds.has(parsed.id) && !liveIds.has(parsed.id)) {
        liveIds.add(parsed.id);
        liveOps.push(parsed);
      }
    }
    for (let i = pendingQueue.length - 1; i >= 0; i--) {
      const item = pendingQueue[i];
      if (item && beforeIds.has(item.id) && !liveIds.has(item.id)) {
        rememberResolvedOpId(item.id);
        pendingQueue.splice(i, 1);
      }
    }
    for (const op of liveOps) {
      if (activeOpId !== op.id && !pendingQueue.some((item) => item.id === op.id)) {
        pendingQueue.push(op);
      }
    }
    if (activeOpId && beforeIds.has(activeOpId) && !liveIds.has(activeOpId)) {
      rememberResolvedOpId(activeOpId);
      closeActiveDialog();
      showNextPendingOp();
    } else if (!activeOpId) {
      showNextPendingOp();
    }
  } catch { /* ignore when offline or older host */ }
}

function isNotFoundError(err: unknown): boolean {
  if (err instanceof api.ApiHttpError && (err.status === 404 || err.status === 410)) return true;
  if (!(err instanceof Error)) return false;
  const msg = err.message.trim();
  return msg === '404' || msg === '410' || /\bHTTP\s*(404|410)\b/i.test(msg);
}

async function submitHumanOpReply(id: string, payload: HumanOpReplyPayload): Promise<void> {
  await api.apiPost(`/api/fleet/ops/${encodeURIComponent(id)}/respond`, payload);
}

async function uploadCapturedMedia(file: File): Promise<{ path: string; mimeType: string }> {
  const qs = new URLSearchParams({ filename: file.name || 'capture.jpg' });
  const res = await fetch(`${getBasePrefix()}/api/uploads?${qs.toString()}`, {
    method: 'POST',
    headers: {
      ...api.authHeaders(),
      'Content-Type': file.type || 'application/octet-stream',
    },
    body: file,
  });
  if (!res.ok) {
    throw new Error((await res.text().catch(() => '')) || `Upload HTTP ${res.status}`);
  }
  const data: unknown = await res.json();
  const path = isRecord(data) && typeof data.path === 'string' ? data.path : '';
  const mimeType = isRecord(data) && typeof data.mime_type === 'string' && data.mime_type
    ? data.mime_type
    : (file.type || 'application/octet-stream');
  if (!path) throw new Error('Server did not return uploaded file path');
  return { path, mimeType };
}

function closeActiveDialog(): void {
  activeOpId = null;
  const dlg = activeDialogEl ??
    (typeof document !== 'undefined'
      ? (document.getElementById(DIALOG_ID) as HTMLDialogElement | null)
      : null);
  activeDialogEl = null;
  if (dlg) {
    if (dlg.open && typeof dlg.close === 'function') dlg.close();
    dlg.remove();
  }
}

function showNextPendingOp(): void {
  if (typeof document === 'undefined' || activeOpId) return;
  const next = pendingQueue.shift();
  if (!next) return;
  activeOpId = next.id;
  renderPendingOpDialog(next);
}

function renderPendingOpDialog(op: PendingHumanOp): void {
  const existing = document.getElementById(DIALOG_ID);
  if (existing) existing.remove();
  const dlg = document.createElement('dialog');
  dlg.id = DIALOG_ID;
  dlg.className = 'rs-modal';
  const isHomelab = op.kind === 'homelab_op';
  const isMedia = op.input_kind === 'photo' || op.input_kind === 'document_scan';
  const isText = op.input_kind === 'text';
  const icon = isHomelab ? 'alertTriangle' : isMedia ? 'image' : 'helpCircle';
  const badge = escapeHtml(op.host_name);
  const cmdHtml = isHomelab && op.command_preview
    ? `<pre class="rs-mono" style="margin:0.5rem 0;padding:0.55rem 0.7rem;border-radius:0.45rem;background:rgba(15,23,42,0.55);border:1px solid var(--rs-border);overflow-x:auto;font-size:0.8rem;">${
      escapeHtml(op.command_preview)
    }</pre>`
    : '';
  const optionsHtml = op.options.length > 0
    ? `<div class="rs-fleet-op-options" style="display:flex;flex-wrap:wrap;gap:0.4rem;margin:0.5rem 0;">${
      op.options.map((opt) =>
        `<button type="button" class="secondary outline" data-op-choice="${
          escapeHtml(opt)
        }" style="margin:0;padding:0.35rem 0.65rem;font-size:0.8rem;">${escapeHtml(opt)}</button>`
      ).join('')
    }</div>`
    : '';
  const mediaHtml = isMedia
    ? `<div style="margin:0.5rem 0;">
        <input type="file" id="rs-fleet-op-file" accept="image/*" capture="environment" style="margin-bottom:0.4rem;">
      </div>`
    : '';
  const textHtml = isText || isMedia
    ? `<textarea id="rs-fleet-op-text" rows="2" placeholder="${
      isMedia ? 'Optional note…' : 'Type your response…'
    }" style="margin:0.4rem 0 0.2rem;"></textarea>`
    : '';

  dlg.innerHTML = `<article style="max-width:480px;width:min(92vw,480px);margin:0;">
    <header style="display:flex;align-items:center;justify-content:space-between;gap:0.5rem;">
      <div style="display:flex;align-items:center;gap:0.45rem;font-weight:600;">
        ${lucideSvg(icon, 16)}
        <span>${escapeHtml(op.title)}</span>
      </div>
      <span class="rs-chip" style="font-size:0.72rem;">${badge}</span>
    </header>
    <p style="margin:0.4rem 0 0.6rem;font-size:0.88rem;">${escapeHtml(op.prompt)}</p>
    ${cmdHtml}
    ${optionsHtml}
    ${mediaHtml}
    ${textHtml}
    <p id="rs-fleet-op-err" class="rs-muted" style="color:#f87171;font-size:0.78rem;margin:0.25rem 0;" hidden></p>
    <footer style="display:flex;justify-content:flex-end;gap:0.5rem;margin-top:0.75rem;">
      <button type="button" class="secondary outline" data-op-deny style="margin:0;">
        ${lucideSvg('x', 14)} ${isHomelab ? 'Deny' : 'Decline'}
      </button>
      <button type="button" data-op-approve style="margin:0;">
        ${lucideSvg('check', 14)} ${
    isHomelab ? 'Approve & Run' : isMedia ? 'Upload & Send' : 'Confirm'
  }
      </button>
    </footer>
  </article>`;
  document.body.appendChild(dlg);
  activeDialogEl = dlg;

  const errEl = dlg.querySelector<HTMLElement>('#rs-fleet-op-err');
  const setErr = (msg: string): void => {
    if (!errEl) return;
    errEl.textContent = msg;
    errEl.hidden = !msg;
  };
  let submitting = false;
  const setBusy = (busy: boolean): void => {
    submitting = busy;
    dlg.querySelectorAll<HTMLButtonElement>('button').forEach((btn) => {
      btn.disabled = busy;
    });
  };
  const submitAndClose = async (payload: HumanOpReplyPayload): Promise<void> => {
    try {
      await submitHumanOpReply(op.id, payload);
      dismissPendingHumanOp(op.id);
      showTransientNotice(payload.approved ? 'Response sent to agent' : 'Request declined');
    } catch (err) {
      if (isNotFoundError(err)) {
        dismissPendingHumanOp(op.id);
        showTransientNotice('Request already expired or resolved');
        return;
      }
      if (activeOpId === op.id) {
        setErr(getErrorMessage(err, 'Failed submitting response'));
      }
    }
  };
  const finish = async (payload: HumanOpReplyPayload): Promise<void> => {
    if (submitting) return;
    setBusy(true);
    setErr('');
    try {
      await submitAndClose(payload);
    } finally {
      if (activeOpId === op.id) setBusy(false);
    }
  };

  dlg.querySelector<HTMLButtonElement>('[data-op-deny]')?.addEventListener('click', () => {
    void finish({ approved: false });
  });
  dlg.querySelectorAll<HTMLButtonElement>('[data-op-choice]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const choice = btn.dataset.opChoice ?? '';
      void finish({ approved: true, selected_option: choice, text: choice });
    });
  });
  dlg.querySelector<HTMLButtonElement>('[data-op-approve]')?.addEventListener('click', async () => {
    if (submitting) return;
    const textVal = dlg.querySelector<HTMLTextAreaElement>('#rs-fleet-op-text')?.value.trim() ?? '';
    if (isMedia) {
      const file = dlg.querySelector<HTMLInputElement>('#rs-fleet-op-file')?.files?.[0];
      if (!file) return setErr('Choose or capture an image first.');
      setBusy(true);
      setErr('');
      try {
        const uploaded = await uploadCapturedMedia(file);
        if (activeOpId !== op.id) return;
        await submitAndClose({
          approved: true,
          text: textVal || undefined,
          attachment_path: uploaded.path,
          mime_type: uploaded.mimeType,
        });
      } catch (err) {
        if (activeOpId === op.id) setErr(getErrorMessage(err, 'Upload failed'));
      } finally {
        if (activeOpId === op.id) setBusy(false);
      }
      return;
    }
    if (isText && !textVal) return setErr('Please enter a response.');
    await finish({ approved: true, text: textVal || undefined });
  });
  dlg.addEventListener('cancel', (ev) => {
    ev.preventDefault();
    void finish({ approved: false });
  });
  if (typeof dlg.showModal === 'function') dlg.showModal();
  else dlg.setAttribute('open', '');
}

export function resetFleetOpsForTest(): void {
  syncSeq = 0;
  resolvedOpIds.clear();
  pendingQueue.length = 0;
  closeActiveDialog();
}
