/** Raw workspace media resolution, Markdown embed deduplication, and shared-media timeline wiring. */
import { parseLinkDestination } from '@rs/markdown_links';
import { dispatchSessionAction } from '@rs/session_store';
import { scheduleRenderTimeline, state } from '@rs/state';
import { mediaMimeFromExt, normalizePosixPath } from '@rs/tool_media';
import type { TimelineItem } from '@rs/types';
import type { WorkspaceMediaKind, WorkspaceMediaTarget } from '@rs/workspace_media';

const SEND_FILE_VALUE_FLAGS: Record<string, true> = {
  '--label': true,
  '--taildrop-target': true,
  '--taildrop_target': true,
};

export function parseSendFileCommandArgs(
  text: string,
): { path: string; cwd: string | null } | null {
  const m = /(?:^|[\s;&|])(?:mcp__redstart_server_)?send_file_to_phone\b/i.exec(text);
  if (!m) return null;
  const rest = text.slice(m.index + m[0].length);
  const tokens: string[] = [];
  let i = 0;
  while (i < rest.length) {
    while (i < rest.length && /\s/.test(rest[i]!)) i++;
    if (i >= rest.length || rest[i] === ';' || rest[i] === '|' || rest[i] === '&') break;
    const q = rest[i];
    if (q === '"' || q === "'") {
      i++;
      let tok = '';
      while (i < rest.length && rest[i] !== q) tok += rest[i++];
      if (i < rest.length) i++;
      tokens.push(tok);
    } else {
      let tok = '';
      while (i < rest.length && !/[\s;&|]/.test(rest[i]!)) tok += rest[i++];
      tokens.push(tok);
    }
  }
  let pathVal = '';
  let cwdVal: string | null = null;
  for (let idx = 0; idx < tokens.length; idx++) {
    const t = tokens[idx]!;
    if (t === '--path' && idx + 1 < tokens.length) pathVal = tokens[++idx]!;
    else if (t.startsWith('--path=')) pathVal = t.slice(7);
    else if (t === '--cwd' && idx + 1 < tokens.length) cwdVal = tokens[++idx]!;
    else if (t.startsWith('--cwd=')) cwdVal = t.slice(6);
    else if (
      Object.prototype.hasOwnProperty.call(SEND_FILE_VALUE_FLAGS, t) && idx + 1 < tokens.length
    ) {
      idx++;
    } else if (t.startsWith('-')) continue;
    else if (!pathVal) pathVal = t;
  }
  const clean = pathVal.replace(/^["'`]+|["'`]+$/g, '').trim();
  return clean ? { path: clean, cwd: cwdVal?.trim() || null } : null;
}

export function normalizeMediaCwdKey(cwd: string | null | undefined): string {
  return String(cwd || '').replace(/\\/g, '/').replace(/^\/var\/home\//, '/home/').replace(
    /\/+$/,
    '',
  );
}

export function resolveWorkspaceMediaFile(
  rawPath: string | null | undefined,
  sessionCwd: string | null | undefined,
): WorkspaceMediaTarget | null {
  const raw = String(rawPath || '').trim();
  const baseCwd = String(sessionCwd || '').trim();
  if (!raw || !baseCwd) return null;
  for (let i = 0; i < raw.length; i++) if (raw.charCodeAt(i) <= 0x1f) return null;
  const mimeType = mediaMimeFromExt(raw);
  if (!mimeType || mimeType === 'application/pdf') return null;
  const slashPath = raw.replace(/\\/g, '/');
  const isWinAbs = /^[a-zA-Z]:\//.test(slashPath);
  const isAbs = slashPath.startsWith('/') || isWinAbs;
  let fetchPath = '';
  if (isAbs) {
    const normAbs = isWinAbs
      ? `${slashPath.slice(0, 2)}${normalizePosixPath(slashPath.slice(2))}`
      : normalizePosixPath(slashPath);
    if (normAbs.split('/').includes('..')) return null;
    const normCwd = normalizeMediaCwdKey(baseCwd);
    const normTarget = normalizeMediaCwdKey(normAbs);
    fetchPath = normCwd && normTarget.startsWith(`${normCwd}/`)
      ? normTarget.slice(normCwd.length + 1)
      : normAbs;
  } else {
    const normRel = normalizePosixPath(slashPath).replace(/^\/+/, '');
    if (!normRel || normRel === '.' || normRel.startsWith('..') || normRel.includes('/../')) {
      return null;
    }
    fetchPath = normRel;
  }
  const fileName = fetchPath.split('/').pop() || fetchPath;
  const ext = (fileName.split('.').pop() || '').toUpperCase();
  const badgeLabel = ext === 'JPEG'
    ? 'JPG'
    : (ext.length >= 2 && ext.length <= 5 ? ext : (mimeType.split('/')[0] ?? '').toUpperCase());
  const mediaKind: WorkspaceMediaKind = mimeType === 'image/svg+xml'
    ? 'svg'
    : mimeType.startsWith('audio/')
    ? 'audio'
    : mimeType.startsWith('video/')
    ? 'video'
    : 'image';
  return {
    fetchCwd: baseCwd,
    fetchPath,
    fileName,
    mimeType,
    mediaKind,
    badgeLabel,
    key: `${mediaKind}\0${baseCwd}\0${fetchPath}`,
  };
}

export function markdownBodyEmbedsWorkspaceMedia(
  body: string | null | undefined,
  targetCwd: string,
  targetPath: string,
  sessionCwd: string,
): boolean {
  if (!body || !body.includes('![')) return false;
  const wantCwd = normalizeMediaCwdKey(targetCwd);
  const wantPath = normalizePosixPath(targetPath).replace(/^\/+/, '');
  let i = 0;
  while (i < body.length) {
    const idx = body.indexOf('![', i);
    if (idx < 0) break;
    const closeBracket = body.indexOf(']', idx + 2);
    if (closeBracket < 0 || body[closeBracket + 1] !== '(') {
      i = idx + 2;
      continue;
    }
    const dest = parseLinkDestination(body, closeBracket + 1, true);
    if (!dest) {
      i = closeBracket + 2;
      continue;
    }
    let u = dest.text.trim();
    if (u.startsWith('<') && u.endsWith('>') && u.length >= 2) u = u.slice(1, -1).trim();
    if (/^file:\/\/\//i.test(u)) u = u.replace(/^file:\/\//i, '');
    try {
      u = decodeURIComponent(u.split('#')[0]?.split('?')[0] ?? '');
    } catch {
      u = u.split('#')[0]?.split('?')[0] ?? '';
    }
    const resolved = resolveWorkspaceMediaFile(u, sessionCwd);
    if (
      resolved &&
      normalizeMediaCwdKey(resolved.fetchCwd) === wantCwd &&
      normalizePosixPath(resolved.fetchPath).replace(/^\/+/, '') === wantPath
    ) return true;
    i = dest.endExclusive;
  }
  return false;
}

export function hasSharedOrEmbeddedMedia(
  items: readonly TimelineItem[],
  cwd: string,
  path: string,
  sessionCwd: string = cwd,
): boolean {
  const wantCwd = normalizeMediaCwdKey(cwd);
  const norm = normalizePosixPath(path).replace(/^\/+/, '');
  return items.some((it) =>
    (it.type === 'shared_media' && normalizeMediaCwdKey(it.cwd) === wantCwd &&
      normalizePosixPath(it.path).replace(/^\/+/, '') === norm) ||
    (it.type === 'agent' && markdownBodyEmbedsWorkspaceMedia(it.body, cwd, norm, sessionCwd))
  );
}

export function appendSharedMediaToTimeline(
  cwd: string,
  path: string,
  filename: string,
  label: string,
): boolean {
  if (!state.sessionId) return false;
  const target = resolveWorkspaceMediaFile(path, cwd);
  if (!target) return false;
  const curCwd = normalizeMediaCwdKey(state.cwd);
  if (curCwd && normalizeMediaCwdKey(target.fetchCwd) !== curCwd) return false;
  const replaying = Boolean(state.isReplaying && Array.isArray(state.replayBuffer));
  const dest = replaying ? state.replayBuffer! : state.items;
  const checkList = replaying ? state.items.concat(dest) : state.items;
  if (
    hasSharedOrEmbeddedMedia(
      checkList,
      target.fetchCwd,
      target.fetchPath,
      state.cwd || target.fetchCwd,
    )
  ) {
    return true;
  }
  dest.push({
    type: 'shared_media',
    id: `media:${target.fetchCwd}:${target.fetchPath}:${checkList.length}`,
    cwd: target.fetchCwd,
    path: target.fetchPath,
    filename,
    label: label || filename,
  });
  dispatchSessionAction({ type: 'ws_live_event' });
  if (!replaying) scheduleRenderTimeline();
  return true;
}
