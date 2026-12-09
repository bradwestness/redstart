/** Pending attachment chips, text-file heuristics, binary upload, and drag/paste ingestion. */
import { authHeaders } from '@rs/api';
import { $, escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import type { PendingFile, PendingImage, SessionDraft } from '@rs/types';

const TEXT_FILE_EXTS: ReadonlySet<string> = new Set(
  'txt md markdown rs kt kts java ts tsx js jsx py go c h cpp hpp cs json toml yaml yml xml html css sh bash sql csv log diff patch'
    .split(' '),
);
const CHIP_STYLE =
  'display:inline-flex;align-items:center;gap:0.4rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
let attachmentEventsBound = false;

function appendChip(
  row: HTMLElement,
  padding: string,
  html: string,
  onRemove: () => void,
  borderColor?: string,
): void {
  const chip = document.createElement('div');
  chip.style.cssText = `${CHIP_STYLE}padding:${padding};`;
  if (borderColor) chip.style.borderColor = borderColor;
  chip.innerHTML = html;
  const rm = document.createElement('button');
  rm.type = 'button';
  rm.className = 'rs-mini-icon-btn';
  rm.title = 'Remove attachment';
  rm.setAttribute('aria-label', 'Remove attachment');
  rm.innerHTML = lucideSvg('x', 13);
  rm.onclick = onRemove;
  chip.appendChild(rm);
  row.appendChild(chip);
}

export function renderPendingAttachments(): void {
  const row = $('rs-pending-row');
  if (!row) return;
  row.innerHTML = '';
  appHooks.syncComposerActionButton();
  if (!state.pendingImages.length && !state.pendingFiles.length) {
    row.hidden = true;
    return;
  }
  appHooks.hideActiveNudge();
  row.hidden = false;
  row.style.cssText = 'display:flex;flex-wrap:wrap;gap:0.4rem;align-items:center;';
  state.pendingImages.forEach((img, idx) => {
    const html = `<img src="data:${
      escapeHtml(img.mimeType)
    };base64,${img.data}" alt="" style="width:24px;height:24px;object-fit:cover;border-radius:0.3rem;"><span class="rs-mono" style="max-width:150px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
      escapeHtml(img.name)
    }</span>`;
    appendChip(row, '0.2rem 0.45rem 0.2rem 0.25rem', html, () => {
      state.pendingImages.splice(idx, 1);
      renderPendingAttachments();
    });
  });
  state.pendingFiles.forEach((f, idx) => {
    const sz = f.size ?? 0;
    const sizeLabel = sz >= 1024 * 1024
      ? `${(sz / (1024 * 1024)).toFixed(1)} MB`
      : `${Math.max(1, Math.round(sz / 1024))} KB`;
    const meta = f.error || (f.uploading ? 'Uploading…' : sizeLabel);
    const html = `${
      lucideSvg('file', 14)
    }<span class="rs-mono" style="max-width:160px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${
      escapeHtml(f.name)
    }">${escapeHtml(f.name)}</span><span class="rs-muted" style="font-size:0.68rem;${
      f.error ? 'color:#f87171;' : ''
    }">${escapeHtml(meta)}</span>`;
    appendChip(row, '0.22rem 0.45rem', html, () => {
      state.pendingFiles.splice(idx, 1);
      renderPendingAttachments();
    }, f.error ? '#f87171' : undefined);
  });
}

export function isLikelyTextFile(file: Pick<File, 'name' | 'type'>): boolean {
  const mime = (file.type || '').toLowerCase();
  if (
    mime.startsWith('text/') || mime === 'application/json' ||
    mime === 'application/xml' || mime === 'application/javascript'
  ) return true;
  return TEXT_FILE_EXTS.has((file.name || '').split('.').pop()?.toLowerCase() ?? '');
}

export async function uploadBinaryAttachment(file: File, entry: PendingFile): Promise<void> {
  try {
    const qs = new URLSearchParams({ filename: file.name || 'upload.bin' });
    const res = await fetch(`${getBasePrefix()}/api/uploads?${qs.toString()}`, {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': file.type || 'application/octet-stream' },
      body: file,
    });
    if (!res.ok) throw new Error((await res.text().catch(() => '')) || `HTTP ${res.status}`);
    const data: unknown = await res.json();
    entry.kind = 'uploaded';
    entry.serverPath = isRecord(data) && typeof data.path === 'string' ? data.path : '';
    entry.mimeType = isRecord(data) && typeof data.mime_type === 'string' && data.mime_type
      ? data.mime_type
      : (file.type || 'application/octet-stream');
    entry.uploading = false;
  } catch (err) {
    entry.uploading = false;
    entry.error = `Upload failed (${getErrorMessage(err, 'error')})`;
  }
  renderPendingAttachments();
}

function readBase64(file: File, onData: (b64: string) => void): void {
  const reader = new FileReader();
  reader.onload = () => {
    const b64 = String(reader.result || '').split(',')[1] || '';
    if (b64) onData(b64);
  };
  reader.readAsDataURL(file);
}

export function attachBrowserFiles(fileList: FileList | readonly File[] | null | undefined): void {
  if (!fileList || !fileList.length) return;
  const targetSid = state.sessionId;
  const push = <T>(live: T[], draftPick: (d: SessionDraft) => T[], item: T): void => {
    if (state.sessionId === targetSid) {
      live.push(item);
      renderPendingAttachments();
    } else if (targetSid) {
      const cur = state.drafts.get(targetSid) ?? { text: '', images: [], files: [] };
      state.drafts.set(targetSid, cur);
      draftPick(cur).push(item);
    }
  };
  const pushImg = (img: PendingImage) => push(state.pendingImages, (d) => d.images, img);
  const pushFile = (entry: PendingFile) => push(state.pendingFiles, (d) => d.files, entry);
  for (const file of Array.from(fileList)) {
    const mime = (file.type || '').toLowerCase();
    const name = file.name || 'attachment';
    if (mime.startsWith('image/') && file.size <= 10 * 1024 * 1024) {
      readBase64(file, (data) => pushImg({ mimeType: mime || 'image/png', data, name }));
    } else if (mime.startsWith('audio/') && file.size <= 8 * 1024 * 1024) {
      readBase64(
        file,
        (data) => pushFile({ kind: 'audio', mimeType: mime, data, name, size: file.size }),
      );
    } else if (isLikelyTextFile(file) && file.size <= 256 * 1024) {
      const r = new FileReader();
      r.onload = () =>
        pushFile({
          kind: 'text',
          mimeType: mime || 'text/plain',
          text: String(r.result || ''),
          name,
          size: file.size,
        });
      r.readAsText(file);
    } else if (file.size <= 50 * 1024 * 1024) {
      const entry: PendingFile = {
        kind: 'uploaded',
        mimeType: mime || 'application/octet-stream',
        name,
        size: file.size,
        uploading: true,
        serverPath: '',
      };
      pushFile(entry);
      void uploadBinaryAttachment(file, entry);
    } else pushFile({ kind: 'error', name, size: file.size, error: 'Too large (>50 MB)' });
  }
}

const hasFiles = (ev: DragEvent): boolean =>
  Boolean(ev.dataTransfer?.types && Array.from(ev.dataTransfer.types).includes('Files'));

export function bindAttachmentEvents(): void {
  if (attachmentEventsBound || typeof document === 'undefined') return;
  attachmentEventsBound = true;
  const imgInp = $<HTMLInputElement>('rs-image-input');
  if (imgInp) {
    imgInp.onchange = () => {
      attachBrowserFiles(imgInp.files);
      imgInp.value = '';
    };
  }
  $<HTMLTextAreaElement>('rs-prompt-input')?.addEventListener('paste', (e: ClipboardEvent) => {
    if (!e.clipboardData?.files?.length) return;
    e.preventDefault();
    attachBrowserFiles(e.clipboardData.files);
  });
  if (typeof globalThis.addEventListener !== 'function') return;
  let dragDepth = 0;
  const setOverlay = (show: boolean): void => {
    const el = $('rs-drop-overlay');
    if (el) el.hidden = !show;
  };
  globalThis.addEventListener('dragenter', (ev: DragEvent) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    dragDepth += 1;
    setOverlay(true);
  });
  globalThis.addEventListener('dragover', (ev: DragEvent) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'copy';
  });
  globalThis.addEventListener('dragleave', () => {
    if (dragDepth > 0 && --dragDepth === 0) setOverlay(false);
  });
  globalThis.addEventListener('drop', (ev: DragEvent) => {
    dragDepth = 0;
    setOverlay(false);
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    attachBrowserFiles(ev.dataTransfer?.files);
    $<HTMLTextAreaElement>('rs-prompt-input')?.focus();
  });
}

appHooks.renderPendingAttachments = renderPendingAttachments;
