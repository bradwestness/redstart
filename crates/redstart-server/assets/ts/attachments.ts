/** Pending attachment chips, text-file heuristics, binary upload, and drag/paste ingestion. */
import { authHeaders } from '@rs/api';
import { $, escapeHtml, getBasePrefix, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import { saveDraft } from '@rs/plan';
import { appHooks, state } from '@rs/state';
import type {
  PendingFile,
  PendingImage,
  SessionDraft,
  TimelineItem,
  UserAttachment,
} from '@rs/types';
import { mergeUserAttachments, stripAttachmentTrailers } from '@rs/user_attachments';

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
  const targetAgentId = state.activeAgentId;
  const push = <T>(live: T[], draftPick: (d: SessionDraft) => T[], item: T): void => {
    const sameTarget = state.sessionId === targetSid &&
      (targetAgentId == null || state.activeAgentId == null ||
        state.activeAgentId === targetAgentId);
    if (sameTarget) {
      live.push(item);
      renderPendingAttachments();
    } else if (targetSid) {
      const prev = state.drafts.get(targetSid);
      const cur: SessionDraft = prev
        ? {
          ...prev,
          images: prev.images.slice(),
          files: prev.files.slice(),
          agentId: prev.agentId ?? targetAgentId,
        }
        : { text: '', images: [], files: [], agentId: targetAgentId };
      draftPick(cur).push(item);
      saveDraft(targetSid, cur);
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

export interface QueuePromptEntry {
  text?: string;
  images?: PendingImage[];
  files?: PendingFile[];
}

export type QueueContentBlock =
  | { type: 'image'; mimeType: string; data: string }
  | { type: 'audio'; mimeType?: string; data?: string }
  | { type: 'resource'; resource: { uri: string; mimeType: string; text: string } }
  | { type: 'text'; text: string };

export interface QueueBlocksResult {
  blocks: QueueContentBlock[];
  combinedText: string;
  attachCount: number;
}

function isPendingImage(v: unknown): v is PendingImage {
  return isRecord(v) && typeof v.name === 'string' && typeof v.mimeType === 'string' &&
    typeof v.data === 'string';
}
const isPendingFile = (v: unknown): v is PendingFile => isRecord(v) && typeof v.name === 'string';

export function coerceQueueEntry(payload: Record<string, unknown>): QueuePromptEntry {
  return {
    text: typeof payload.text === 'string' ? payload.text : '',
    images: Array.isArray(payload.images) ? payload.images.filter(isPendingImage) : [],
    files: Array.isArray(payload.files) ? payload.files.filter(isPendingFile) : [],
  };
}

export function buildQueueBlocks(entry: QueuePromptEntry): QueueBlocksResult {
  const images = entry.images || [];
  const files = entry.files || [];
  const blocks: QueueContentBlock[] = images.map((img) => ({
    type: 'image',
    mimeType: img.mimeType,
    data: img.data,
  }));
  const uploadedNotes: string[] = [];
  let attachCount = images.length;
  for (const f of files) {
    if (f.uploading || f.error) continue;
    attachCount += 1;
    if (f.kind === 'audio') {
      blocks.push({ type: 'audio', mimeType: f.mimeType, data: f.data });
    } else if (f.kind === 'uploaded' && f.serverPath) {
      uploadedNotes.push(
        `[Attached file: ${f.serverPath} (${f.mimeType || 'application/octet-stream'})]`,
      );
    } else {
      blocks.push({
        type: 'resource',
        resource: {
          uri: `attachment://${encodeURIComponent(f.name)}`,
          mimeType: f.mimeType || 'text/plain',
          text: f.text || '',
        },
      });
    }
  }
  const combinedText = [entry.text || '', ...uploadedNotes].filter(Boolean).join('\n');
  if (combinedText) blocks.push({ type: 'text', text: combinedText });
  return { blocks, combinedText, attachCount };
}

export function restoreFailedComposerDraft(
  rawText: string,
  images: readonly PendingImage[],
  files: readonly PendingFile[],
  targetSid: string | null = null,
  targetAgentId: string | null = state.activeAgentId,
): void {
  const switchedAgent = targetAgentId != null && state.activeAgentId != null &&
    state.activeAgentId !== targetAgentId;
  if (targetSid && (state.sessionId !== targetSid || switchedAgent)) {
    const prev = state.drafts.get(targetSid) ?? { text: '', images: [], files: [] };
    saveDraft(targetSid, {
      text: prev.text.trim() ? prev.text : (rawText || ''),
      images: prev.images.length ? prev.images : images.slice(),
      files: prev.files.length ? prev.files : files.slice(),
      agentId: prev.agentId ?? targetAgentId,
    });
    return;
  }
  if (switchedAgent) return;
  const input = $<HTMLTextAreaElement>('rs-prompt-input');
  if (input && !input.value.trim() && rawText) input.value = rawText;
  if (!state.pendingImages.length && images.length) state.pendingImages = images.slice();
  if (!state.pendingFiles.length && files.length) state.pendingFiles = files.slice();
  renderPendingAttachments();
}

const UPLOADED_FILE_TRAILER_RE = /^\[Attached file:\s*(.+?)(?:\s+\(([^)]+)\))?\]$/;

export function parseQueuedRecordForEdit(
  rec: Record<string, unknown>,
  fallback: { text: string; images: readonly PendingImage[]; files: readonly PendingFile[] },
): { text: string; images: PendingImage[]; files: PendingFile[] } {
  let text = typeof rec.text === 'string' ? rec.text : fallback.text;
  const images: PendingImage[] = [];
  const files: PendingFile[] = [];
  let parsedBlocks = false;
  if (typeof rec.blocks_json === 'string' && rec.blocks_json.trim()) {
    try {
      const rawBlocks: unknown = JSON.parse(rec.blocks_json);
      if (Array.isArray(rawBlocks)) {
        parsedBlocks = true;
        const blockTexts: string[] = [];
        for (const b of rawBlocks) {
          if (!isRecord(b) || typeof b.type !== 'string') continue;
          if (b.type === 'image' && typeof b.mimeType === 'string' && typeof b.data === 'string') {
            const ext = (b.mimeType.split('/')[1] || 'png').replace(/[^a-z0-9]/gi, '') || 'png';
            images.push({
              name: `image-${images.length + 1}.${ext}`,
              mimeType: b.mimeType,
              data: b.data,
            });
          } else if (b.type === 'audio' && typeof b.data === 'string') {
            const mime = typeof b.mimeType === 'string' && b.mimeType ? b.mimeType : 'audio/webm';
            const ext = (mime.split('/')[1] || 'webm').replace(/[^a-z0-9]/gi, '') || 'webm';
            files.push({
              name: `audio-${files.length + 1}.${ext}`,
              kind: 'audio',
              mimeType: mime,
              data: b.data,
            });
          } else if (b.type === 'resource' && isRecord(b.resource)) {
            const r = b.resource;
            const rawName = typeof r.uri === 'string' ? r.uri.replace(/^attachment:\/\//i, '') : '';
            let name = rawName || `attachment-${files.length + 1}.txt`;
            try {
              name = decodeURIComponent(name);
            } catch { /* keep raw */ }
            const content = typeof r.text === 'string' ? r.text : '';
            const mime = typeof r.mimeType === 'string' && r.mimeType ? r.mimeType : 'text/plain';
            files.push({ name, kind: 'text', mimeType: mime, text: content, size: content.length });
          } else if (b.type === 'text' && typeof b.text === 'string' && b.text) {
            blockTexts.push(b.text);
          }
        }
        if (!text && blockTexts.length) text = blockTexts.join('\n');
      }
    } catch { /* keep fallback attachments */ }
  }
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const uploadedSuffix: PendingFile[] = [];
  while (lines.length > 0) {
    const m = UPLOADED_FILE_TRAILER_RE.exec((lines[lines.length - 1] ?? '').trim());
    if (!m) break;
    lines.pop();
    const serverPath = (m[1] ?? '').trim();
    if (!serverPath) continue;
    const name = serverPath.split(/[\\/]/).pop() || serverPath;
    const mimeType = (m[2] ?? '').trim() || 'application/octet-stream';
    uploadedSuffix.push({ name, kind: 'uploaded', serverPath, mimeType });
  }
  if (uploadedSuffix.length) {
    text = lines.join('\n');
    for (let i = uploadedSuffix.length - 1; i >= 0; i -= 1) {
      const uf = uploadedSuffix[i];
      if (uf) files.push(uf);
    }
  }
  return {
    text,
    images: parsedBlocks ? images : fallback.images.slice(),
    files: parsedBlocks || uploadedSuffix.length ? files : fallback.files.slice(),
  };
}

function hasFollowingTurnBody(list: readonly TimelineItem[], idx: number): boolean {
  for (let k = idx + 1; k < list.length; k += 1) {
    const next = list[k];
    if (next && (next.type === 'agent' || next.type === 'tool' || next.type === 'subagent')) {
      return true;
    }
  }
  return false;
}

function matchesQueuedPromptCandidate(
  list: readonly TimelineItem[],
  idx: number,
  trimmed: string,
  attachments?: readonly UserAttachment[],
): boolean {
  const it = list[idx];
  if (!it || it.type !== 'user') return false;
  const itTrimmed = stripAttachmentTrailers(String(it.body || ''));
  if (trimmed) {
    return itTrimmed === trimmed && (Boolean(it._steered) || !hasFollowingTurnBody(list, idx));
  }
  if (!it._steered || itTrimmed || hasFollowingTurnBody(list, idx)) return false;
  if (!attachments?.length) return Boolean(it.attachments?.length);
  return Boolean(it.attachments?.length) && it.attachments?.[0]?.kind === attachments[0]?.kind;
}

export function dedupeSteeredUserBubble(
  list: TimelineItem[] | null | undefined,
  body: string,
  attachments?: readonly UserAttachment[],
): boolean {
  if (!Array.isArray(list)) return false;
  const trimmed = stripAttachmentTrailers(String(body || ''));
  const tailStart = Math.max(0, list.length - 4);
  for (let i = list.length - 1; i >= tailStart; i -= 1) {
    const it = list[i];
    if (it && it.type === 'user' && matchesQueuedPromptCandidate(list, i, trimmed, attachments)) {
      it._steered = false;
      const merged = mergeUserAttachments(it.attachments, attachments);
      if (merged.length) it.attachments = merged;
      return true;
    }
  }
  return false;
}
