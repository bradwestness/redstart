/**
 * Multi-tab persistent Private Shell REST helpers, OSC 7501 program status codec/formatters,
 * and tab strip DOM rendering (zero third-party deps, strictly Lucide SVG icons).
 */

import { authHeaders } from '@rs/api';
import { $, escapeHtml, getBasePrefix, lucideSvg } from '@rs/dom';

export type PtyProgramStatus = 'working' | 'idle' | 'needs_input' | 'done' | 'error';

export const MAX_PTY_LABEL_CHARS = 48;
export const MAX_PTY_STATUS_DETAIL_CHARS = 80;

const PROGRAM_STATUS_CODES: readonly PtyProgramStatus[] = [
  'working',
  'idle',
  'needs_input',
  'done',
  'error',
];

export interface PtyTabSummary {
  session_id: string;
  label: string;
  shell: string;
  cwd: string;
  attached: boolean;
  persistent: boolean;
  foreground_process?: string | null;
  program_status?: PtyProgramStatus | null;
  status_detail?: string | null;
  created_at_ms: number;
  last_activity_ms: number;
}

export interface PtyHandoffToken {
  session_id: string;
  resume_token: string;
  expires_in_secs: number;
}

export interface PtyTabStripCallbacks {
  onSelect: (sessionId: string) => void;
  onNewTab: () => void;
  onRename: (sessionId: string, currentLabel: string) => void;
  onClose: (sessionId: string) => void;
}

function isUnsafeTerminalCodePoint(cp: number): boolean {
  return (
    cp <= 0x1f || cp === 0x7f || (cp >= 0x80 && cp <= 0x9f) ||
    cp === 0x00ad || cp === 0x034f || cp === 0x061c ||
    (cp >= 0x200b && cp <= 0x200f) || cp === 0x2028 || cp === 0x2029 ||
    (cp >= 0x202a && cp <= 0x202e) || (cp >= 0x2060 && cp <= 0x2064) ||
    (cp >= 0x2066 && cp <= 0x2069) || cp === 0xfeff || (cp >= 0xe0000 && cp <= 0xe007f)
  );
}

function sanitizeBoundedText(raw: string, maxChars: number): string | null {
  let out = '';
  let count = 0;
  for (const ch of raw) {
    const cp = ch.codePointAt(0);
    if (cp === undefined || isUnsafeTerminalCodePoint(cp)) continue;
    out += ch;
    count += 1;
    if (count >= maxChars) break;
  }
  const trimmed = out.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function sanitizePtyLabel(raw: string): string | null {
  return sanitizeBoundedText(raw, MAX_PTY_LABEL_CHARS);
}

export function sanitizePtyStatusDetail(raw: string): string | null {
  return sanitizeBoundedText(raw, MAX_PTY_STATUS_DETAIL_CHARS);
}

export function parsePtyProgramStatus(raw: unknown): PtyProgramStatus | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase().replace(/-/g, '_');
  if (
    norm === 'working' || norm === 'idle' || norm === 'needs_input' || norm === 'done' ||
    norm === 'error'
  ) {
    return norm;
  }
  return null;
}

export function ptyStatusNeedsAttention(status: PtyProgramStatus | null | undefined): boolean {
  return status === 'needs_input' || status === 'error';
}

export function anyPtyTabNeedsAttention(tabs: readonly PtyTabSummary[]): boolean {
  return tabs.some((t) => ptyStatusNeedsAttention(t.program_status));
}

export function encodeProgramStatusPayload(
  tag: number,
  status: PtyProgramStatus | null,
  detail: string | null,
): Uint8Array {
  if (!status) return new Uint8Array([tag]);
  const code = PROGRAM_STATUS_CODES.indexOf(status) + 1;
  if (code <= 0) throw new Error('Invalid program_status PTY frame');
  const cleanDetail = detail ? sanitizePtyStatusDetail(detail) : null;
  const detailBytes = cleanDetail ? new TextEncoder().encode(cleanDetail) : new Uint8Array(0);
  const out = new Uint8Array(2 + detailBytes.length);
  out[0] = tag;
  out[1] = code;
  if (detailBytes.length > 0) out.set(detailBytes, 2);
  return out;
}

export function decodeProgramStatusPayload(
  bytes: Uint8Array,
): { status: PtyProgramStatus | null; detail: string | null } {
  if (bytes.length === 1) return { status: null, detail: null };
  const code = bytes[1] ?? 0;
  const status = code >= 1 && code <= PROGRAM_STATUS_CODES.length
    ? (PROGRAM_STATUS_CODES[code - 1] ?? null)
    : null;
  if (!status) throw new Error('Invalid program_status PTY frame');
  if (bytes.length === 2) return { status, detail: null };
  const raw = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes.subarray(2));
  return { status, detail: sanitizePtyStatusDetail(raw) };
}

export interface ProgramStatusBadgeMeta {
  icon: string;
  label: string;
  tone: PtyProgramStatus;
}

export function formatProgramStatusMeta(
  status: PtyProgramStatus | null | undefined,
  detail?: string | null,
): ProgramStatusBadgeMeta | null {
  if (!status) return null;
  const cleanDetail = detail ? sanitizePtyStatusDetail(detail) : null;
  const baseLabel = status === 'working'
    ? 'Working'
    : status === 'idle'
    ? 'Idle'
    : status === 'needs_input'
    ? 'Needs input'
    : status === 'done'
    ? 'Done'
    : 'Error';
  const icon = status === 'working'
    ? 'activity'
    : status === 'needs_input'
    ? 'alertTriangle'
    : status === 'done'
    ? 'checkCircle'
    : status === 'error'
    ? 'alertCircle'
    : 'terminal';
  return {
    icon,
    label: cleanDetail ? `${baseLabel} · ${cleanDetail}` : baseLabel,
    tone: status,
  };
}

function ptyTabsUrl(pathSuffix = ''): string {
  return `${getBasePrefix()}/api/pty/tabs${pathSuffix}`;
}

export async function fetchPtyTabs(): Promise<PtyTabSummary[]> {
  const resp = await fetch(ptyTabsUrl(), {
    method: 'GET',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...authHeaders() },
  });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  const body = (await resp.json()) as { tabs?: PtyTabSummary[] };
  return Array.isArray(body.tabs) ? body.tabs : [];
}

export async function requestPtyHandoff(sessionId: string): Promise<PtyHandoffToken> {
  const resp = await fetch(ptyTabsUrl(`/${encodeURIComponent(sessionId)}/handoff`), {
    method: 'POST',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...authHeaders() },
  });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  return (await resp.json()) as PtyHandoffToken;
}

export async function updatePtyTab(
  sessionId: string,
  patch: { label?: string; persistent?: boolean },
): Promise<PtyTabSummary> {
  const resp = await fetch(ptyTabsUrl(`/${encodeURIComponent(sessionId)}`), {
    method: 'PATCH',
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify(patch),
  });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  return (await resp.json()) as PtyTabSummary;
}

export async function deletePtyTab(sessionId: string): Promise<boolean> {
  const resp = await fetch(ptyTabsUrl(`/${encodeURIComponent(sessionId)}`), {
    method: 'DELETE',
    credentials: 'same-origin',
    headers: { Accept: 'application/json', ...authHeaders() },
  });
  if (resp.status === 404) return false;
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  const body = (await resp.json()) as { removed?: boolean };
  return Boolean(body.removed);
}

export function renderPtyProgramStatusPill(
  el: HTMLElement | null,
  status: PtyProgramStatus | null,
  detail: string | null,
): void {
  if (!el) return;
  const meta = formatProgramStatusMeta(status, detail);
  if (!meta) {
    el.hidden = true;
    el.innerHTML = '';
    delete el.dataset.programStatus;
    return;
  }
  el.hidden = false;
  el.dataset.programStatus = meta.tone;
  el.innerHTML = `${lucideSvg(meta.icon, 12)}<span>${escapeHtml(meta.label)}</span>`;
}

export function syncPtyAttentionBadge(
  tabs: readonly PtyTabSummary[],
  activeStatus: PtyProgramStatus | null,
): void {
  const needsAttn = ptyStatusNeedsAttention(activeStatus) || anyPtyTabNeedsAttention(tabs);
  $('rs-pty-btn')?.classList.toggle('has-pty-attention', needsAttn);
}

export function renderPtyTabStrip(
  container: HTMLElement,
  tabs: readonly PtyTabSummary[],
  activeSessionId: string | null,
  callbacks: PtyTabStripCallbacks,
): void {
  container.innerHTML = '';
  for (const tab of tabs) {
    const isActive = tab.session_id === activeSessionId;
    const chip = document.createElement('div');
    chip.className = `rs-pty-tab${isActive ? ' active' : ''}${tab.attached ? '' : ' is-detached'}`;
    chip.dataset.sessionId = tab.session_id;
    chip.setAttribute('role', 'tab');
    chip.setAttribute('aria-selected', isActive ? 'true' : 'false');

    const selectBtn = document.createElement('button');
    selectBtn.type = 'button';
    selectBtn.className = 'rs-pty-tab-main';
    const status = tab.program_status ?? null;
    const statusMeta = formatProgramStatusMeta(status, tab.status_detail);
    selectBtn.title = statusMeta
      ? `${tab.label} — ${statusMeta.label}${tab.attached ? '' : ' (detached)'}`
      : `${tab.label}${tab.attached ? '' : ' (detached)'}`;

    const iconName = statusMeta ? statusMeta.icon : 'terminal';
    const dotClass = status ? `rs-pty-tab-icon is-${status}` : 'rs-pty-tab-icon';
    selectBtn.innerHTML = `<span class="${dotClass}">${lucideSvg(iconName, 12)}</span>` +
      `<span class="rs-pty-tab-label">${escapeHtml(tab.label)}</span>`;
    selectBtn.addEventListener('click', () => callbacks.onSelect(tab.session_id));
    selectBtn.addEventListener('dblclick', (ev) => {
      ev.stopPropagation();
      callbacks.onRename(tab.session_id, tab.label);
    });
    chip.appendChild(selectBtn);

    const renameBtn = document.createElement('button');
    renameBtn.type = 'button';
    renameBtn.className = 'rs-pty-tab-act';
    renameBtn.title = `Rename ${tab.label}`;
    renameBtn.setAttribute('aria-label', `Rename ${tab.label}`);
    renameBtn.innerHTML = lucideSvg('pencil', 11);
    renameBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      callbacks.onRename(tab.session_id, tab.label);
    });
    chip.appendChild(renameBtn);

    const closeBtn = document.createElement('button');
    closeBtn.type = 'button';
    closeBtn.className = 'rs-pty-tab-act rs-pty-tab-close';
    closeBtn.title = `Close ${tab.label}`;
    closeBtn.setAttribute('aria-label', `Close ${tab.label}`);
    closeBtn.innerHTML = lucideSvg('x', 11);
    closeBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      callbacks.onClose(tab.session_id);
    });
    chip.appendChild(closeBtn);

    container.appendChild(chip);
  }

  const addBtn = document.createElement('button');
  addBtn.type = 'button';
  addBtn.className = 'rs-pty-tab-add';
  addBtn.id = 'rs-pty-new-tab-btn';
  addBtn.title = 'New persistent shell tab';
  addBtn.setAttribute('aria-label', 'New shell tab');
  addBtn.innerHTML = `${lucideSvg('plus', 13)}<span>New</span>`;
  addBtn.addEventListener('click', () => callbacks.onNewTab());
  container.appendChild(addBtn);
}

export function applyProgramStatusToTabs(
  tabs: readonly PtyTabSummary[],
  sessionId: string | null,
  status: PtyProgramStatus | null,
  detail: string | null,
): PtyTabSummary[] {
  if (!sessionId) return [...tabs];
  return tabs.map((t) =>
    t.session_id === sessionId ? { ...t, program_status: status, status_detail: detail } : t
  );
}

export async function promptRenamePtyTab(
  sessionId: string,
  currentLabel: string,
): Promise<boolean> {
  if (typeof globalThis.prompt !== 'function') return false;
  const raw = globalThis.prompt('Rename Private Shell tab', currentLabel);
  if (raw === null) return false;
  const clean = sanitizePtyLabel(raw);
  if (!clean || clean === currentLabel) return false;
  await updatePtyTab(sessionId, { label: clean });
  return true;
}

export class PtyTabsStore {
  tabs: PtyTabSummary[] = [];
  activeSessionId: string | null = null;
  activeStatus: PtyProgramStatus | null = null;
  activeDetail: string | null = null;
  private refreshSeq = 0;
  private latestRefresh: Promise<PtyTabSummary[]> | null = null;

  render(callbacks: PtyTabStripCallbacks): void {
    const bar = $('rs-pty-tabbar');
    if (bar) renderPtyTabStrip(bar, this.tabs, this.activeSessionId, callbacks);
    renderPtyProgramStatusPill($('rs-pty-prog-status'), this.activeStatus, this.activeDetail);
    syncPtyAttentionBadge(this.tabs, this.activeStatus);
  }

  refresh(callbacks: PtyTabStripCallbacks): Promise<PtyTabSummary[]> {
    const seq = ++this.refreshSeq;
    let currentRun: Promise<PtyTabSummary[]> | null = null;
    const run = (async (): Promise<PtyTabSummary[]> => {
      try {
        const next = await fetchPtyTabs();
        if (seq !== this.refreshSeq) {
          const newer = this.latestRefresh;
          return newer && newer !== currentRun ? await newer : this.tabs;
        }
        this.tabs = next;
        this.render(callbacks);
        return next;
      } catch {
        if (seq !== this.refreshSeq) {
          const newer = this.latestRefresh;
          return newer && newer !== currentRun ? await newer : this.tabs;
        }
        return this.tabs;
      } finally {
        if (this.latestRefresh === currentRun) {
          this.latestRefresh = null;
        }
      }
    })();
    currentRun = run;
    this.latestRefresh = run;
    return run;
  }

  onAttached(sessionId: string | null, callbacks: PtyTabStripCallbacks): void {
    this.activeSessionId = sessionId;
    this.activeStatus = null;
    this.activeDetail = null;
    this.render(callbacks);
    void this.refresh(callbacks);
  }

  onProgramStatus(
    status: PtyProgramStatus | null,
    detail: string | null,
    callbacks: PtyTabStripCallbacks,
  ): void {
    this.activeStatus = status;
    this.activeDetail = detail;
    this.tabs = applyProgramStatusToTabs(this.tabs, this.activeSessionId, status, detail);
    this.render(callbacks);
  }

  clearActive(callbacks: PtyTabStripCallbacks): void {
    this.activeSessionId = null;
    this.activeStatus = null;
    this.activeDetail = null;
    this.render(callbacks);
  }

  async rename(
    sessionId: string,
    currentLabel: string,
    callbacks: PtyTabStripCallbacks,
  ): Promise<void> {
    try {
      if (await promptRenamePtyTab(sessionId, currentLabel)) {
        await this.refresh(callbacks);
      }
    } catch {
      // ignore transient rename failure
    }
  }

  async deleteInactive(sessionId: string, callbacks: PtyTabStripCallbacks): Promise<void> {
    try {
      await deletePtyTab(sessionId);
      await this.refresh(callbacks);
    } catch {
      // ignore transient delete failure
    }
  }

  async attachExistingTab(
    sessionId: string,
    attach: (sessionId: string, resumeToken: string) => Promise<void>,
    isCurrent: () => boolean = () => true,
  ): Promise<'attached' | 'stale' | 'failed'> {
    try {
      const handoff = await requestPtyHandoff(sessionId);
      if (!isCurrent()) return 'stale';
      await attach(handoff.session_id, handoff.resume_token);
      return isCurrent() ? 'attached' : 'stale';
    } catch {
      return isCurrent() ? 'failed' : 'stale';
    }
  }

  async openFirstOrCreate(
    callbacks: PtyTabStripCallbacks,
    attach: (sessionId: string, resumeToken: string) => Promise<void>,
    createFresh: () => Promise<void>,
    isCurrent: () => boolean = () => true,
  ): Promise<void> {
    const existing = await this.refresh(callbacks);
    if (!isCurrent()) return;
    const preferred = existing.find((t) => t.session_id === this.activeSessionId) ?? existing[0];
    if (preferred) {
      const res = await this.attachExistingTab(preferred.session_id, attach, isCurrent);
      if (res === 'attached' || res === 'stale' || !isCurrent()) return;
    }
    if (!isCurrent()) return;
    await createFresh();
  }

  async closeAndSelectNext(
    closingId: string | null,
    callbacks: PtyTabStripCallbacks,
    isCurrent: () => boolean,
    onSelectNext: (sessionId: string) => void,
    onAllClosed: () => void,
  ): Promise<void> {
    if (closingId) {
      try {
        await deletePtyTab(closingId);
      } catch {
        // ignore transient delete error; refresh reconciles remaining tabs
      }
      if (!isCurrent()) return;
    }
    const fetched = await this.refresh(callbacks);
    if (!isCurrent()) return;
    const remaining = closingId ? fetched.filter((t) => t.session_id !== closingId) : fetched;
    const next = remaining[0];
    if (next) {
      onSelectNext(next.session_id);
      return;
    }
    onAllClosed();
  }
}
