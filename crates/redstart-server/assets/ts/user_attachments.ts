/** Structured user prompt attachment parsing, trailer cleanup, and chip rendering. */
import { escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import type { PendingFile, PendingImage } from '@rs/types';

export type UserAttachmentKind = 'image' | 'audio' | 'file';

export interface UserAttachment {
  kind: UserAttachmentKind;
  label?: string;
  mimeType?: string;
}

export interface AttachmentChipSpec {
  icon: 'image' | 'mic' | 'file';
  text: string;
  title?: string;
}

export const MAX_USER_ATTACHMENTS = 32;
const MAX_VISIBLE_FILE_CHIPS = 4;

function sanitizeText(raw: unknown, maxLen: number): string | undefined {
  if (typeof raw !== 'string') return undefined;
  let cleaned = '';
  for (let i = 0; i < raw.length; i += 1) {
    const code = raw.charCodeAt(i);
    if (code >= 0x20 && code !== 0x7f) cleaned += raw[i];
  }
  const trimmed = cleaned.trim();
  if (!trimmed) return undefined;
  return trimmed.length > maxLen ? trimmed.slice(0, maxLen) : trimmed;
}

function normalizeKind(raw: unknown): UserAttachmentKind | null {
  if (typeof raw !== 'string') return null;
  const low = raw.trim().toLowerCase();
  if (low === 'image') return 'image';
  if (low === 'audio') return 'audio';
  if (low === 'file' || low === 'resource' || low === 'resource_link') return 'file';
  return null;
}

export function labelFromUri(raw: string): string | undefined {
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  const noQuery = trimmed.split(/[?#]/, 1)[0] ?? trimmed;
  const stripped = noQuery.replace(/^(?:attachment|file):\/\//i, '');
  if (!stripped.replace(/[/\\]+/g, '')) return undefined;
  const parts = stripped.split(/[/\\]/).filter(Boolean);
  const base = parts[parts.length - 1] ?? stripped;
  let decoded = base;
  try {
    decoded = decodeURIComponent(base);
  } catch {
    /* keep raw basename on malformed percent-encoding */
  }
  return sanitizeText(decoded, 160);
}

export function parseUserAttachments(raw: unknown): UserAttachment[] {
  if (!Array.isArray(raw)) return [];
  const out: UserAttachment[] = [];
  for (const item of raw) {
    if (out.length >= MAX_USER_ATTACHMENTS) break;
    if (!isRecord(item)) continue;
    const kind = normalizeKind(item.kind);
    if (!kind) continue;
    const label = sanitizeText(item.label, 160);
    const mimeType = sanitizeText(item.mimeType ?? item.mime_type, 96);
    const att: UserAttachment = { kind };
    if (label) att.label = label;
    if (mimeType) att.mimeType = mimeType;
    out.push(att);
  }
  return out;
}

export function extractComposerAttachments(
  images: readonly PendingImage[],
  files: readonly PendingFile[],
): UserAttachment[] {
  const out: UserAttachment[] = [];
  for (const img of images) {
    if (out.length >= MAX_USER_ATTACHMENTS) break;
    const att: UserAttachment = { kind: 'image' };
    const mime = sanitizeText(img.mimeType, 96);
    if (mime) att.mimeType = mime;
    out.push(att);
  }
  for (const f of files) {
    if (out.length >= MAX_USER_ATTACHMENTS) break;
    if (f.uploading || f.error) continue;
    const kind: UserAttachmentKind = f.kind === 'audio' ? 'audio' : 'file';
    const att: UserAttachment = { kind };
    const label = sanitizeText(f.name, 160);
    const mime = sanitizeText(f.mimeType, 96);
    if (label) att.label = label;
    if (mime) att.mimeType = mime;
    out.push(att);
  }
  return out;
}

function attachmentFromContentBlock(block: Record<string, unknown>): UserAttachment | null {
  const t = typeof block.type === 'string' ? block.type : '';
  if (t === 'image') {
    const att: UserAttachment = { kind: 'image' };
    const mime = sanitizeText(block.mimeType ?? block.mime_type, 96);
    if (mime) att.mimeType = mime;
    return att;
  }
  if (t === 'audio') {
    const att: UserAttachment = { kind: 'audio' };
    const label = sanitizeText(block.name, 160);
    const mime = sanitizeText(block.mimeType ?? block.mime_type, 96);
    if (label) att.label = label;
    if (mime) att.mimeType = mime;
    return att;
  }
  if (t === 'resource' && isRecord(block.resource)) {
    const res = block.resource;
    const att: UserAttachment = { kind: 'file' };
    const label = typeof res.uri === 'string' ? labelFromUri(res.uri) : undefined;
    const mime = sanitizeText(res.mimeType ?? res.mime_type, 96);
    if (label) att.label = label;
    if (mime) att.mimeType = mime;
    return att;
  }
  if (t === 'resource_link') {
    const att: UserAttachment = { kind: 'file' };
    const label = sanitizeText(block.name, 160) ??
      (typeof block.uri === 'string' ? labelFromUri(block.uri) : undefined);
    const mime = sanitizeText(block.mimeType ?? block.mime_type, 96);
    if (label) att.label = label;
    if (mime) att.mimeType = mime;
    return att;
  }
  return null;
}

export function extractUserChunkUpdate(
  content: unknown,
): { text: string; attachments: UserAttachment[] } {
  const blocks = Array.isArray(content) ? content : (isRecord(content) ? [content] : []);
  let text = '';
  const attachments: UserAttachment[] = [];
  for (const raw of blocks) {
    if (!isRecord(raw)) continue;
    const att = attachmentFromContentBlock(raw);
    if (att) {
      if (attachments.length < MAX_USER_ATTACHMENTS) attachments.push(att);
    } else if (typeof raw.text === 'string' && raw.text) {
      text += raw.text;
      for (const line of raw.text.replace(/\r\n/g, '\n').split('\n')) {
        if (attachments.length >= MAX_USER_ATTACHMENTS) break;
        const uploaded = parseUploadedFileNote(line.trim());
        if (uploaded) attachments.push(uploaded);
      }
    }
  }
  return { text, attachments };
}

function parseImageCountMarker(trimmed: string): number {
  if (/^\[Image attached\]$/i.test(trimmed)) return 1;
  const m = /^\[(\d+)\s+images attached\]$/i.exec(trimmed);
  if (!m) return 0;
  const n = Number(m[1]);
  return Number.isFinite(n) && n > 0 ? Math.min(n, MAX_USER_ATTACHMENTS) : 0;
}

function isVoiceClipMarker(trimmed: string): boolean {
  return trimmed === '[Voice clip]' || /^\[Voice clip\s+·\s+[^\]]+\]$/.test(trimmed);
}

function isGenericAttachmentCountMarker(trimmed: string): boolean {
  if (/^\[1 attachment\]$/i.test(trimmed)) return true;
  const m = /^\[(\d+)\s+attachments\]$/i.exec(trimmed);
  if (!m) return false;
  const n = Number(m[1]);
  return Number.isFinite(n) && n > 0;
}

function parseUploadedFileNote(trimmed: string): UserAttachment | null {
  if (!trimmed.startsWith('[Attached file:') || !trimmed.endsWith(']')) return null;
  const inner = trimmed.slice('[Attached file:'.length, -1).trim();
  if (!inner) return null;
  let pathPart = inner;
  let mimePart: string | undefined;
  const parenIdx = inner.lastIndexOf(' (');
  if (parenIdx >= 0 && inner.endsWith(')')) {
    pathPart = inner.slice(0, parenIdx).trim();
    mimePart = sanitizeText(inner.slice(parenIdx + 2, -1), 96);
  }
  const att: UserAttachment = { kind: 'file' };
  const label = labelFromUri(pathPart);
  if (label) att.label = label;
  if (mimePart) att.mimeType = mimePart;
  return att;
}

function inferLineAttachments(trimmed: string): UserAttachment[] {
  const imgCount = parseImageCountMarker(trimmed);
  if (imgCount > 0) {
    return Array.from({ length: imgCount }, () => ({ kind: 'image' as const }));
  }
  if (isVoiceClipMarker(trimmed)) return [{ kind: 'audio' }];
  const uploaded = parseUploadedFileNote(trimmed);
  if (uploaded) return [uploaded];
  if (trimmed.startsWith('[Attached:') && trimmed.endsWith(']')) {
    const inner = trimmed.slice('[Attached:'.length, -1);
    return inner.split(',').map((part) => {
      const label = labelFromUri(part);
      const att: UserAttachment = { kind: 'file' };
      if (label) att.label = label;
      return att;
    }).filter((a) => Boolean(a.label)).slice(0, MAX_USER_ATTACHMENTS);
  }
  if (trimmed.startsWith('[Attached ') && trimmed.endsWith(']')) {
    const inner = trimmed.slice('[Attached '.length, -1);
    const label = labelFromUri(inner);
    if (!label) return [];
    return [{ kind: 'file', label }];
  }
  return [];
}

function isAttachmentTrailerLine(trimmed: string): boolean {
  return (
    (trimmed.startsWith('[Attached ') && trimmed.endsWith(']')) ||
    (trimmed.startsWith('[Attached:') && trimmed.endsWith(']')) ||
    parseImageCountMarker(trimmed) > 0 ||
    isGenericAttachmentCountMarker(trimmed) ||
    isVoiceClipMarker(trimmed)
  );
}

export function inferLegacyAttachmentsFromBody(body: string): UserAttachment[] {
  const lines = body.replace(/\r\n/g, '\n').replace(/\n+$/, '').split('\n');
  const groups: UserAttachment[][] = [];
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const trimmed = (lines[i] ?? '').trim();
    const found = inferLineAttachments(trimmed);
    if (found.length) {
      groups.push(found);
      continue;
    }
    if (trimmed.endsWith('[Image attached]') && trimmed.length > '[Image attached]'.length) {
      groups.push([{ kind: 'image' }]);
    }
    break;
  }
  const out: UserAttachment[] = [];
  for (let g = groups.length - 1; g >= 0; g -= 1) {
    for (const att of groups[g] ?? []) {
      if (out.length >= MAX_USER_ATTACHMENTS) break;
      out.push(att);
    }
  }
  return out;
}

export function stripAttachmentTrailers(body: string): string {
  const lines = body.replace(/\r\n/g, '\n').replace(/\n+$/, '').split('\n');
  let end = lines.length;
  while (end > 0 && isAttachmentTrailerLine((lines[end - 1] ?? '').trim())) {
    end -= 1;
  }
  if (end === 0) return '';
  let result = lines.slice(0, end).join('\n').trim();
  if (result.endsWith('[Image attached]')) {
    result = result.slice(0, -'[Image attached]'.length).trim();
  }
  return result;
}

export function sameUserTurnItem(
  a: { body?: string; attachments?: readonly UserAttachment[] },
  b: { body?: string; attachments?: readonly UserAttachment[] },
): boolean {
  const aNorm = stripAttachmentTrailers(String(a.body || ''));
  const bNorm = stripAttachmentTrailers(String(b.body || ''));
  if (aNorm && bNorm) return aNorm === bNorm;
  return !aNorm && !bNorm && Boolean(a.attachments?.length) && Boolean(b.attachments?.length) &&
    a.attachments?.[0]?.kind === b.attachments?.[0]?.kind;
}

export function mergeUserAttachments(
  existing: readonly UserAttachment[] | undefined,
  incoming: readonly UserAttachment[] | undefined,
): UserAttachment[] {
  const a = Array.isArray(existing) ? existing : [];
  const b = Array.isArray(incoming) ? incoming : [];
  if (!a.length) return b.slice(0, MAX_USER_ATTACHMENTS);
  if (!b.length) return a.slice(0, MAX_USER_ATTACHMENTS);
  return b.length > a.length ? b.slice(0, MAX_USER_ATTACHMENTS) : a.slice(0, MAX_USER_ATTACHMENTS);
}

export function resolveUserDisplay(
  body: string,
  attachments?: readonly UserAttachment[],
): { text: string; attachments: UserAttachment[] } {
  const explicit = Array.isArray(attachments) && attachments.length
    ? attachments.slice(0, MAX_USER_ATTACHMENTS)
    : [];
  const resolved = explicit.length ? explicit : inferLegacyAttachmentsFromBody(body);
  if (!resolved.length) return { text: body, attachments: [] };
  return {
    text: stripAttachmentTrailers(body),
    attachments: resolved,
  };
}

export function userAttachmentsSignature(attachments?: readonly UserAttachment[]): string {
  if (!Array.isArray(attachments) || !attachments.length) return '';
  return attachments.map((a) => `${a.kind}:${a.label || ''}`).join(',');
}

export function summarizeAttachmentChips(
  attachments: readonly UserAttachment[],
): AttachmentChipSpec[] {
  let imageCount = 0;
  let audioCount = 0;
  const files: UserAttachment[] = [];
  for (const att of attachments) {
    if (att.kind === 'image') imageCount += 1;
    else if (att.kind === 'audio') audioCount += 1;
    else files.push(att);
  }
  const chips: AttachmentChipSpec[] = [];
  if (imageCount > 0) {
    chips.push({
      icon: 'image',
      text: imageCount === 1 ? '1 image attached' : `${imageCount} images attached`,
    });
  }
  if (audioCount > 0) {
    chips.push({
      icon: 'mic',
      text: audioCount === 1 ? 'Voice clip' : `${audioCount} voice clips`,
    });
  }
  const shownFiles = files.slice(0, MAX_VISIBLE_FILE_CHIPS);
  for (const f of shownFiles) {
    const label = f.label || 'Attached file';
    chips.push({
      icon: 'file',
      text: label,
      title: f.mimeType ? `${label} (${f.mimeType})` : label,
    });
  }
  if (files.length > MAX_VISIBLE_FILE_CHIPS) {
    const rem = files.length - MAX_VISIBLE_FILE_CHIPS;
    chips.push({
      icon: 'file',
      text: `+${rem} more ${rem === 1 ? 'file' : 'files'}`,
    });
  }
  return chips;
}

export function renderUserAttachmentsHtml(attachments: readonly UserAttachment[]): string {
  const chips = summarizeAttachmentChips(attachments);
  if (!chips.length) return '';
  const inner = chips.map((c) => {
    const titleAttr = c.title ? ` title="${escapeHtml(c.title)}"` : '';
    return `<span class="rs-user-att-chip rs-mono"${titleAttr}>${lucideSvg(c.icon, 13)}<span>${
      escapeHtml(c.text)
    }</span></span>`;
  }).join('');
  return `<div class="rs-user-attachments">${inner}</div>`;
}

function matchHostSeededTextEcho(
  lastBody: string,
  lastAttachments: readonly UserAttachment[],
  cursor: number,
  rawText: string,
): number | null {
  const normalized = rawText.replace(/\r\n/g, '\n');
  const target = stripAttachmentTrailers(lastBody).replace(/\r\n/g, '\n');
  const strippedIncoming = stripAttachmentTrailers(normalized);
  if (!strippedIncoming) {
    if (!normalized.trim()) return cursor;
    const inferred = inferLegacyAttachmentsFromBody(normalized);
    const existingAtts = lastAttachments.length
      ? lastAttachments
      : inferLegacyAttachmentsFromBody(lastBody);
    const matchesAtts = inferred.length > 0 &&
      existingAtts.length > 0 &&
      inferred.every((att) => existingAtts.some((cur) => cur.kind === att.kind));
    if (matchesAtts || (!target && lastBody.trim() === normalized.trim())) return cursor;
    return null;
  }
  if (!target) return null;
  const safeCursor = Math.min(Math.max(cursor, 0), target.length);
  const remaining = target.slice(safeCursor);
  if (remaining.startsWith(normalized)) return safeCursor + normalized.length;
  if (safeCursor === 0 && strippedIncoming === target) return target.length;
  if (
    remaining.length > 0 &&
    (strippedIncoming === remaining ||
      (normalized.startsWith(remaining) &&
        !stripAttachmentTrailers(normalized.slice(remaining.length))))
  ) {
    return target.length;
  }
  return null;
}

function tryConsumeHostSeededEcho(
  last: {
    body?: string;
    attachments?: UserAttachment[];
    _echoTextCursor?: number;
    _echoAttCount?: number;
  },
  chunk: { text: string; attachments: UserAttachment[] },
): 'ignored' | 'updated' | 'mismatch' {
  const lastBody = String(last.body || '');
  const lastAtts = Array.isArray(last.attachments) ? last.attachments : [];
  const curCursor = last._echoTextCursor ?? 0;
  const curEchoAtts = last._echoAttCount ?? 0;
  const hasRealText = Boolean(chunk.text && stripAttachmentTrailers(chunk.text));
  let nextCursor = curCursor;
  if (chunk.text) {
    const matched = matchHostSeededTextEcho(lastBody, lastAtts, curCursor, chunk.text);
    if (matched === null) return 'mismatch';
    nextCursor = matched;
  }
  if (!chunk.attachments.length) {
    last._echoTextCursor = nextCursor;
    return 'ignored';
  }
  if (hasRealText) {
    last._echoTextCursor = nextCursor;
    if (!lastAtts.length) {
      last.attachments = chunk.attachments.slice(0, MAX_USER_ATTACHMENTS);
      last._echoAttCount = last.attachments.length;
      return 'updated';
    }
    last._echoAttCount = Math.min(lastAtts.length, curEchoAtts + chunk.attachments.length);
    return 'ignored';
  }
  const kindsMatch = lastAtts.length > 0 &&
    curEchoAtts + chunk.attachments.length <= lastAtts.length &&
    chunk.attachments.every((att) => lastAtts.some((cur) => cur.kind === att.kind));
  if (!kindsMatch) return 'mismatch';
  last._echoTextCursor = nextCursor;
  last._echoAttCount = curEchoAtts + chunk.attachments.length;
  return 'ignored';
}

export function applyUserChunkToTimeline(
  items: {
    type: string;
    body?: string;
    attachments?: UserAttachment[];
    _dispatchToken?: number;
    _fromUserChunk?: boolean;
    _echoTextCursor?: number;
    _echoAttCount?: number;
  }[],
  content: unknown,
  isLiveEchoWindow: boolean,
): 'ignored' | 'updated' | 'appended' {
  const chunk = extractUserChunkUpdate(content);
  if (!chunk.text && !chunk.attachments.length) return 'ignored';
  const last = items[items.length - 1];
  if (last && last.type === 'user') {
    if (isLiveEchoWindow && !last._fromUserChunk) {
      const echoRes = tryConsumeHostSeededEcho(last, chunk);
      if (echoRes !== 'mismatch') return echoRes;
    } else {
      let changed = false;
      if (chunk.text) {
        last.body = `${last.body || ''}${chunk.text}`;
        changed = true;
      }
      if (chunk.attachments.length) {
        const cur = Array.isArray(last.attachments) ? last.attachments.slice() : [];
        for (const att of chunk.attachments) {
          if (cur.length >= MAX_USER_ATTACHMENTS) break;
          cur.push(att);
        }
        last.attachments = cur;
        changed = true;
      }
      return changed ? 'updated' : 'ignored';
    }
  }
  items.push({
    type: 'user',
    body: chunk.text,
    ...(chunk.attachments.length ? { attachments: chunk.attachments } : {}),
    _fromUserChunk: true,
  });
  return 'appended';
}
