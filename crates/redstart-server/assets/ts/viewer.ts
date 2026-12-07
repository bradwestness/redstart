/** Modal preview dialog for workspace files, working-tree diffs, commits, and downloads. */
import { $, escapeHtml, getBasePrefix, getErrorMessage, getToken, lucideSvg } from '@rs/dom';
import { apiGet, authHeaders, loadAuthImageInto, revokeAuthImageBlob } from '@rs/api';
import { appHooks, showTransientNotice, state } from '@rs/state';
import {
  type CommitFileStat,
  type GitCommitDetailResponse,
  renderCommitDetailHtml,
  renderWorkingTreeDiffHtml,
} from '@rs/diff_table';
import {
  isDownloadableArtifactPath,
  renderCodeCard,
  renderMarkdown,
  wireCopyCodeButtons,
} from '@rs/markdown';
import { teardownMediaElements } from '@rs/workspace_media';
import type { SemanticHighlight } from '@rs/types';

export type { CommitFileStat, GitCommitDetailResponse };

export interface ViewerDialogOptions {
  title: string;
  subtitle?: string;
  actionsHtml?: string;
  bodyHtml?: string;
}

export interface GitDiffResponse {
  path?: string;
  diff?: string;
  truncated?: boolean;
  highlight?: SemanticHighlight | null;
}

export interface WorkspaceFileContentResponse {
  path?: string;
  content?: string;
  line_count: number;
  truncated?: boolean;
  is_binary: boolean;
  mime_type: string;
  size_bytes: number;
  highlight?: SemanticHighlight | null;
}

export interface ResolvedWorkspaceFileHref {
  path: string;
  isArtifact: boolean;
  isRelative: boolean;
}

const boundViewerDialogs = new WeakSet<HTMLElement>();
const boundFileLinkBodies = new WeakSet<HTMLElement>();
let viewerLoadSeq = 0;

export function viewerIconBtn(
  id: string,
  icon: string,
  title: string,
  extraClass = 'outline secondary',
): string {
  return `<button type="button" class="${extraClass} rs-icon-btn" id="${id}" aria-label="${title}" title="${title}">${
    lucideSvg(icon, 16)
  }</button>`;
}

export function revokeViewerBlobUrls(container: HTMLElement | null | undefined): void {
  if (!container) return;
  teardownMediaElements(container);
  container.querySelectorAll<HTMLImageElement>('img').forEach((img) => {
    revokeAuthImageBlob(img);
  });
}

export function cleanupViewerBody(): void {
  viewerLoadSeq += 1;
  const body = $('rs-viewer-body');
  if (body) {
    revokeViewerBlobUrls(body);
    body.innerHTML = '';
  }
  const extra = $('rs-viewer-extra-actions');
  if (extra) extra.innerHTML = '';
}

export function openViewerDialog(options: ViewerDialogOptions): HTMLElement | null {
  const { title, subtitle = '', actionsHtml = '', bodyHtml = '' } = options;
  const dlg = $<HTMLDialogElement>('rs-viewer-dialog');
  const titleEl = $('rs-viewer-title');
  if (titleEl) {
    titleEl.textContent = title || 'Preview';
    titleEl.title = title || '';
  }
  const subEl = $('rs-viewer-subtitle');
  if (subEl) {
    subEl.textContent = subtitle || '';
    subEl.hidden = !subtitle;
  }
  const extraEl = $('rs-viewer-extra-actions');
  if (extraEl) extraEl.innerHTML = actionsHtml;
  const body = $('rs-viewer-body');
  if (body) {
    revokeViewerBlobUrls(body);
    body.innerHTML = bodyHtml;
    body.scrollTop = 0;
  }
  if (dlg && !dlg.open) dlg.showModal();
  if (body) wireCopyCodeButtons(body);
  return body;
}

export function closeViewerDialog(): void {
  cleanupViewerBody();
  const dlg = $<HTMLDialogElement>('rs-viewer-dialog');
  if (dlg && dlg.open) dlg.close();
}

function openFileHistoryFromViewer(path: string): void {
  closeViewerDialog();
  appHooks.openFileHistory(path);
}

function showViewerError(title: string, label: string, err: unknown): void {
  openViewerDialog({
    title,
    subtitle: 'Error',
    bodyHtml: `<div class="rs-muted">Failed to load ${label} (${
      escapeHtml(getErrorMessage(err, 'error'))
    }).</div>`,
  });
}

export function renderViewerLoadingShimmer(label = 'Loading file'): string {
  const widths = [34, 68, 84, 52, 76, 26, 90, 62, 74, 44, 82, 58];
  const rows = widths.map((w, idx) =>
    `<div class="rs-viewer-shimmer-row"><span class="rs-shimmer-line rs-viewer-shimmer-num"></span><span class="rs-shimmer-line" style="width:${w}%;${
      idx % 4 === 2 ? 'margin-left:1.25rem;' : ''
    }"></span></div>`
  ).join('');
  return `<div class="rs-viewer-shimmer" role="status" aria-label="${
    escapeHtml(label)
  }">${rows}</div>`;
}

export async function previewCommit(hash: string): Promise<void> {
  const seq = ++viewerLoadSeq;
  const reqCwd = state.cwd;
  const reqHistoryPath = state.historyPath;
  const shortFallback = hash.slice(0, 7);
  openViewerDialog({
    title: `Commit ${shortFallback}`,
    subtitle: 'Loading commit details…',
    bodyHtml: renderViewerLoadingShimmer('Loading commit'),
  });
  const pathParam = reqHistoryPath ? `&path=${encodeURIComponent(reqHistoryPath)}` : '';
  let data: GitCommitDetailResponse;
  try {
    data = await apiGet<GitCommitDetailResponse>(
      `/workspace/commit?cwd=${encodeURIComponent(reqCwd)}&hash=${
        encodeURIComponent(hash)
      }${pathParam}`,
    );
  } catch (err) {
    if (seq !== viewerLoadSeq) return;
    showViewerError(`Commit ${shortFallback}`, 'commit', err);
    return;
  }
  if (seq !== viewerLoadSeq) return;

  const shortHash = data.short_hash || (data.hash || hash).slice(0, 7);
  const fullHash = data.hash || hash;
  const body = openViewerDialog({
    title: data.subject || `Commit ${shortHash}`,
    subtitle: `${shortHash}${reqHistoryPath ? ` · filtered to ${reqHistoryPath}` : ''}`,
    bodyHtml: renderCommitDetailHtml(data, hash),
  });
  if (!body) return;

  const copyBtn = body.querySelector<HTMLButtonElement>('#rs-copy-commit-hash');
  if (copyBtn) {
    copyBtn.onclick = () => {
      globalThis.navigator?.clipboard?.writeText(fullHash).catch(() => {});
      const orig = copyBtn.innerHTML;
      copyBtn.innerHTML = `${escapeHtml(shortHash)} ${lucideSvg('check', 12)}`;
      setTimeout(() => (copyBtn.innerHTML = orig), 1200);
    };
  }
  body.querySelectorAll<HTMLButtonElement>('.rs-parent-commit').forEach((btn) => {
    btn.onclick = () => {
      if (btn.dataset.hash) void previewCommit(btn.dataset.hash);
    };
  });
  body.querySelectorAll<HTMLButtonElement>('.rs-file-pill').forEach((btn) => {
    btn.onclick = () => {
      const idx = btn.dataset.fileIdx;
      const target = idx ? body.querySelector<HTMLDetailsElement>(`#rs-diff-file-${idx}`) : null;
      if (target) {
        target.open = true;
        target.scrollIntoView({ behavior: 'smooth', block: 'start' });
      }
    };
  });
  body.querySelectorAll<HTMLButtonElement>('.rs-diff-file-hist').forEach((btn) => {
    btn.onclick = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      if (btn.dataset.path) openFileHistoryFromViewer(btn.dataset.path);
    };
  });
}

export async function previewDiff(path: string): Promise<void> {
  const seq = ++viewerLoadSeq;
  const reqCwd = state.cwd;
  openViewerDialog({
    title: path,
    subtitle: 'Working tree diff',
    bodyHtml: renderViewerLoadingShimmer('Loading diff'),
  });
  let data: GitDiffResponse;
  try {
    data = await apiGet<GitDiffResponse>(
      `/workspace/diff?cwd=${encodeURIComponent(reqCwd)}&path=${encodeURIComponent(path)}`,
    );
  } catch (err) {
    if (seq !== viewerLoadSeq) return;
    showViewerError(path, 'diff', err);
    return;
  }
  if (seq !== viewerLoadSeq) return;

  openViewerDialog({
    title: path,
    subtitle: 'Working tree diff',
    actionsHtml: [
      viewerIconBtn('rs-viewer-open-file', 'fileCode', 'View full file'),
      viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history'),
      viewerIconBtn(
        'rs-viewer-ask-btn',
        'messageSquarePlus',
        'Ask agent about this file',
        'rs-icon-btn-accent',
      ),
    ].join(''),
    bodyHtml: renderWorkingTreeDiffHtml(data.diff, data.highlight ?? null, Boolean(data.truncated)),
  });
  const openBtn = $('rs-viewer-open-file');
  if (openBtn) openBtn.onclick = () => void previewWorkspaceFile(path);
  const histBtn = $('rs-viewer-hist-btn');
  if (histBtn) histBtn.onclick = () => openFileHistoryFromViewer(path);
  const askBtn = $('rs-viewer-ask-btn');
  if (askBtn) askBtn.onclick = () => attachWorkspaceFileToPrompt(path);
}

export function attachWorkspaceFileToPrompt(path: string): void {
  closeViewerDialog();
  const inp = $<HTMLTextAreaElement>('rs-prompt-input');
  if (!inp) return;
  const prefix = inp.value && !inp.value.endsWith(' ') ? ' ' : '';
  inp.value = `${inp.value}${prefix}@${path} `;
  inp.focus();
  appHooks.syncComposerActionButton();
}

export function buildWorkspaceDownloadUrl(filePath: string, cwdOverride?: string | null): string {
  const cwd = cwdOverride || state.cwd || '.';
  const q = `cwd=${encodeURIComponent(cwd)}&path=${encodeURIComponent(filePath)}`;
  return `${getBasePrefix()}/workspace/download?${q}`;
}

function triggerAnchorDownload(href: string, filename: string): void {
  const a = document.createElement('a');
  a.href = href;
  a.download = filename || 'download';
  a.rel = 'noopener noreferrer';
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => a.remove(), 200);
}

export async function downloadWorkspaceFile(
  filePath: string,
  cwdOverride?: string | null,
): Promise<void> {
  if (!filePath) return;
  const url = buildWorkspaceDownloadUrl(filePath, cwdOverride);
  const baseName = String(filePath).split(/[\\/]/).pop() || 'download';
  if (!getToken()) {
    // Cookie / Tailscale auth: stream directly via native browser download without buffering in RAM.
    triggerAnchorDownload(url, baseName);
    return;
  }
  // Bearer-token mode: authenticate via Authorization header so the secret token never enters browser download history.
  try {
    const res = await fetch(url, { headers: authHeaders() });
    if (!res.ok) {
      const msg = (await res.text().catch(() => '')).trim() || `HTTP ${res.status}`;
      showTransientNotice(`Download failed: ${msg}`);
      return;
    }
    const cd = res.headers.get('Content-Disposition') || '';
    const match = /filename="?([^";\r\n]+)"?/i.exec(cd);
    const filename = (match?.[1] ? match[1].trim() : '') || baseName;
    const blob = await res.blob();
    const objUrl = URL.createObjectURL(blob);
    triggerAnchorDownload(objUrl, filename);
    setTimeout(() => {
      try {
        URL.revokeObjectURL(objUrl);
      } catch {
        /* ignore revoke error */
      }
    }, 60_000);
  } catch (err) {
    showTransientNotice(`Download failed: ${getErrorMessage(err, 'network error')}`);
  }
}

function normalizeHomeAliasPath(p: string): string {
  return p.replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
}

export function resolveWorkspaceFileHref(
  fileHref: string | null | undefined,
  cwdOverride?: string | null,
): ResolvedWorkspaceFileHref | null {
  const raw = String(fileHref || '').trim();
  if (!/^file:\/\//i.test(raw)) return null;
  let stripped = (raw.replace(/^file:\/\//i, '').split('#')[0] ?? '').split('?')[0] ?? '';
  try {
    stripped = decodeURIComponent(stripped);
  } catch {
    /* keep undecoded path */
  }
  if (!stripped) return null;
  const isArtifact = isDownloadableArtifactPath(stripped);
  const normCwd = normalizeHomeAliasPath(cwdOverride || state.cwd || '');
  const normPath = normalizeHomeAliasPath(stripped);
  if (normCwd && normPath.startsWith(`${normCwd}/`)) {
    return { path: normPath.slice(normCwd.length + 1), isArtifact, isRelative: true };
  }
  return { path: stripped, isArtifact, isRelative: false };
}

function formatFileSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function wireCommonFileViewerActions(path: string, reqCwd: string): void {
  const histEl = $('rs-viewer-hist-btn');
  if (histEl) histEl.onclick = () => openFileHistoryFromViewer(path);
  const dlEl = $('rs-viewer-dl-btn');
  if (dlEl) dlEl.onclick = () => void downloadWorkspaceFile(path, reqCwd);
  const bodyDlEl = $('rs-viewer-body-dl-btn');
  if (bodyDlEl) bodyDlEl.onclick = () => void downloadWorkspaceFile(path, reqCwd);
  const askEl = $('rs-viewer-ask-btn');
  if (askEl) askEl.onclick = () => attachWorkspaceFileToPrompt(path);
}

export async function previewWorkspaceFile(path: string): Promise<void> {
  const seq = ++viewerLoadSeq;
  const reqCwd = state.cwd;
  openViewerDialog({
    title: path,
    subtitle: 'Loading file…',
    bodyHtml: renderViewerLoadingShimmer('Loading file'),
  });
  let data: WorkspaceFileContentResponse;
  try {
    data = await apiGet<WorkspaceFileContentResponse>(
      `/workspace/file?cwd=${encodeURIComponent(reqCwd)}&path=${encodeURIComponent(path)}`,
    );
  } catch (err) {
    if (seq !== viewerLoadSeq) return;
    showViewerError(path, 'file', err);
    return;
  }
  if (seq !== viewerLoadSeq) return;

  const sizeLabel = formatFileSize(data.size_bytes);
  const metaSub = data.is_binary
    ? `${data.mime_type} · ${sizeLabel}`
    : `${data.line_count} lines · ${sizeLabel}${data.truncated ? ' · truncated' : ''}`;
  const dlBtn = viewerIconBtn('rs-viewer-dl-btn', 'download', 'Download file from host');
  const histBtn = viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history');
  const askBtn = viewerIconBtn(
    'rs-viewer-ask-btn',
    'messageSquarePlus',
    'Ask agent about this file',
    'rs-icon-btn-accent',
  );

  const commonActions = `${dlBtn}${histBtn}${askBtn}`;

  if (data.is_binary && data.mime_type.startsWith('image/')) {
    const rawPath = `/workspace/raw?cwd=${encodeURIComponent(reqCwd)}&path=${
      encodeURIComponent(path)
    }`;
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: commonActions,
      bodyHtml:
        '<div style="display:flex;justify-content:center;"><img id="rs-viewer-raw-img" alt="Preview" style="max-width:100%;max-height:72vh;border-radius:0.5rem;"></div>',
    });
    const rawImg = $<HTMLImageElement>('rs-viewer-raw-img');
    if (rawImg) void loadAuthImageInto(rawImg, rawPath);
    wireCommonFileViewerActions(path, reqCwd);
  } else if (data.is_binary) {
    const baseName = path.split('/').pop() || 'file';
    const dlIcon = lucideSvg('download', 14);
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: commonActions,
      bodyHtml:
        `<div style="display:flex;flex-direction:column;align-items:flex-start;gap:0.75rem;"><div class="rs-muted">Binary file (${
          escapeHtml(data.mime_type)
        }, ${
          escapeHtml(sizeLabel)
        })</div><button type="button" class="rs-sm-btn" id="rs-viewer-body-dl-btn" style="display:inline-flex;align-items:center;gap:0.4rem;background:var(--rs-accent);border-color:var(--rs-accent);color:#fff;">${dlIcon}<span>Download ${
          escapeHtml(baseName)
        }</span></button></div>`,
    });
    wireCommonFileViewerActions(path, reqCwd);
  } else if (/\.(md|markdown|mdx)$/i.test(path)) {
    let rendered = true;
    const drawMd = (): void => {
      if (seq !== viewerLoadSeq) return;
      const mdModeBtn = rendered
        ? viewerIconBtn('rs-md-mode-btn', 'code', 'View source')
        : viewerIconBtn(
          'rs-md-mode-btn',
          'eye',
          'View rendered Markdown',
          'outline secondary active',
        );
      openViewerDialog({
        title: path,
        subtitle: metaSub,
        actionsHtml: `${dlBtn}${histBtn}${mdModeBtn}${askBtn}`,
        bodyHtml: rendered
          ? `<div class="rs-agent-body">${renderMarkdown(data.content || '')}</div>`
          : renderCodeCard('markdown', data.content || '', true, data.highlight ?? null, false),
      });
      wireCommonFileViewerActions(path, reqCwd);
      const modeBtn = $('rs-md-mode-btn');
      if (modeBtn) modeBtn.onclick = () => ((rendered = !rendered), drawMd());
    };
    drawMd();
  } else {
    const fileName = path.split(/[\\/]/).pop() || '';
    const ext = fileName.includes('.') ? (fileName.split('.').pop() || '').toLowerCase() : '';
    const isPatchFile = ext === 'diff' || ext === 'patch';
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: commonActions,
      bodyHtml: renderCodeCard(ext, data.content || '', true, data.highlight ?? null, isPatchFile),
    });
    wireCommonFileViewerActions(path, reqCwd);
  }
}

export const previewFile = previewWorkspaceFile;

export function bindViewerEvents(): void {
  const closeBtn = $('rs-viewer-close');
  if (closeBtn) closeBtn.onclick = closeViewerDialog;

  const viewerDialog = $<HTMLDialogElement>('rs-viewer-dialog');
  if (viewerDialog && !boundViewerDialogs.has(viewerDialog)) {
    boundViewerDialogs.add(viewerDialog);
    viewerDialog.addEventListener('click', (ev: MouseEvent) => {
      if (ev.target === viewerDialog) closeViewerDialog();
    });
    viewerDialog.addEventListener('close', () => cleanupViewerBody());
  }

  if (typeof document !== 'undefined' && document.body && !boundFileLinkBodies.has(document.body)) {
    boundFileLinkBodies.add(document.body);
    document.body.addEventListener('click', (ev: MouseEvent) => {
      const target = ev.target;
      const link = target instanceof Element
        ? target.closest<HTMLAnchorElement>('a.rs-file-link[data-file-href]')
        : null;
      if (!link) return;
      ev.preventDefault();
      const resolved = resolveWorkspaceFileHref(link.dataset.fileHref || '', state.cwd);
      if (!resolved) return;
      if (resolved.isArtifact || !resolved.isRelative) void downloadWorkspaceFile(resolved.path);
      else void previewWorkspaceFile(resolved.path);
    });
  }
}
