/** Modal preview dialog for workspace files, working-tree diffs, commits, and downloads. */
import { $, escapeHtml, getErrorMessage, lucideSvg } from '@rs/dom';
import { apiGet, loadAuthImageInto, revokeAuthImageBlob } from '@rs/api';
import { appHooks, state } from '@rs/state';
import {
  clearActiveDiffNav,
  formatViewerFileTitle,
  loadAndRenderAllChangesReview,
  registerSingleDiffNav,
  renderSingleDiffNavHtml,
  resolveDiffNavContext,
  TOOLBAR_SEP,
  viewerAskBtn,
  viewerIconBtn,
  wireCopyPathButton,
  wireDiffLayoutToggle,
  wireSingleDiffNavButtons,
  wireStackedDiffInteractions,
} from '@rs/diff_review';
import { wireFoldableTables } from '@rs/code_fold';
import { renderFoldableFileHtml } from '@rs/code_viewer';
import { wireDiffExpandControls } from '@rs/diff_expand';
import { wireInlineDiffComments } from '@rs/inline_review_dom';
import {
  type DiffLayoutMode,
  getPreferredDiffLayout,
  renderDiffLayoutToggleHtml,
} from '@rs/diff_split';
import {
  type CommitFileStat,
  type GitCommitDetailResponse,
  renderCommitDetailHtml,
  renderWorkingTreeDiffHtml,
} from '@rs/diff_table';
import { classifyGitStatus } from '@rs/git_visuals';
import { renderCodeCard, renderMarkdown, wireCopyCodeButtons } from '@rs/markdown';
import {
  buildWorkspaceDownloadUrl,
  downloadWorkspaceFile,
  formatFileSize,
  type ResolvedWorkspaceFileHref,
  resolveWorkspaceFileHref,
} from '@rs/workspace_download';
import { teardownMediaElements } from '@rs/workspace_media';
import type { SemanticHighlight } from '@rs/types';

export type { CommitFileStat, GitCommitDetailResponse, ResolvedWorkspaceFileHref };
export {
  buildWorkspaceDownloadUrl,
  downloadWorkspaceFile,
  resolveWorkspaceFileHref,
  viewerIconBtn,
};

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

const boundViewerDialogs = new WeakSet<HTMLElement>();
const boundFileLinkBodies = new WeakSet<HTMLElement>();
let viewerLoadSeq = 0;

export function revokeViewerBlobUrls(container: HTMLElement | null | undefined): void {
  if (!container) return;
  teardownMediaElements(container);
  container.querySelectorAll<HTMLImageElement>('img').forEach((img) => {
    revokeAuthImageBlob(img);
  });
}

export function cleanupViewerBody(): void {
  viewerLoadSeq += 1;
  clearActiveDiffNav();
  const body = $('rs-viewer-body');
  if (body) {
    revokeViewerBlobUrls(body);
    body.innerHTML = '';
  }
  const extra = $('rs-viewer-extra-actions');
  if (extra) extra.innerHTML = '';
}

export function openViewerDialog(options: ViewerDialogOptions): HTMLElement | null {
  clearActiveDiffNav();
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
    subEl.title = subtitle || '';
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

export function previewAllChanges(
  mode: 'working' | 'branch' = 'working',
  filterPaths?: readonly string[] | null,
): Promise<void> {
  return loadAndRenderAllChangesReview(
    mode,
    openViewerDialog,
    renderViewerLoadingShimmer,
    () => ++viewerLoadSeq,
    (seq) => seq === viewerLoadSeq,
    openFileHistoryFromViewer,
    closeViewerDialog,
    filterPaths,
  );
}

export async function previewCommit(hash: string): Promise<void> {
  clearActiveDiffNav();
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
    if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
    showViewerError(`Commit ${shortFallback}`, 'commit', err);
    return;
  }
  if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;

  const shortHash = data.short_hash || (data.hash || hash).slice(0, 7);
  const fullHash = data.hash || hash;
  const renderCommitView = (layout?: DiffLayoutMode): void => {
    if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
    const body = openViewerDialog({
      title: data.subject || `Commit ${shortHash}`,
      subtitle: `${shortHash}${reqHistoryPath ? ` · filtered to ${reqHistoryPath}` : ''}`,
      bodyHtml: renderCommitDetailHtml(data, hash, layout),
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
    wireStackedDiffInteractions(body, openFileHistoryFromViewer);
    wireDiffExpandControls(body, reqCwd);
    wireFoldableTables(body);
    wireInlineDiffComments(body, reqCwd, null, closeViewerDialog);
    wireDiffLayoutToggle(body, (nextLayout) => renderCommitView(nextLayout));
  };
  renderCommitView();
}

export async function previewDiff(path: string): Promise<void> {
  clearActiveDiffNav();
  const seq = ++viewerLoadSeq;
  const reqCwd = state.cwd;
  const loadingHdr = formatViewerFileTitle(path, 'Working tree diff');
  openViewerDialog({
    title: loadingHdr.title,
    subtitle: loadingHdr.subtitle,
    bodyHtml: renderViewerLoadingShimmer('Loading diff'),
  });
  let data: GitDiffResponse;
  try {
    data = await apiGet<GitDiffResponse>(
      `/workspace/diff?cwd=${encodeURIComponent(reqCwd)}&path=${encodeURIComponent(path)}`,
    );
  } catch (err) {
    if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
    showViewerError(path, 'diff', err);
    return;
  }
  if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;

  const normPath = path.replace(/\\/g, '/');
  const orderedPaths = Array.from(
    new Set((state.gitStatus?.files || []).map((f) => f.path).filter(Boolean)),
  );
  const navCtx = resolveDiffNavContext(path, orderedPaths);
  const matchingEntries = state.gitStatus?.files?.filter(
    (f) => f.path.replace(/\\/g, '/') === normPath,
  ) ?? [];
  const isDeleted = matchingEntries.length > 0 &&
    matchingEntries.every((f) => classifyGitStatus(f.status) === 'del');
  const renderSingleDiffView = (layout?: DiffLayoutMode): void => {
    if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
    const activeLayout = layout ?? getPreferredDiffLayout();
    const utilBtns = [
      viewerIconBtn('rs-viewer-copy-path', 'copy', 'Copy path'),
      !isDeleted ? viewerIconBtn('rs-viewer-open-file', 'fileCode', 'View full file') : '',
      viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history'),
    ].filter(Boolean).join('');
    const actions = [
      navCtx ? renderSingleDiffNavHtml(navCtx) : '',
      renderDiffLayoutToggleHtml(activeLayout),
      TOOLBAR_SEP,
      `<span class="rs-viewer-tool-group">${utilBtns}</span>`,
      viewerAskBtn(),
      TOOLBAR_SEP,
    ].filter(Boolean);
    const hdr = formatViewerFileTitle(path, 'Working tree diff');
    const body = openViewerDialog({
      title: hdr.title,
      subtitle: hdr.subtitle,
      actionsHtml: actions.join(''),
      bodyHtml: renderWorkingTreeDiffHtml(
        data.diff,
        data.highlight ?? null,
        Boolean(data.truncated),
        activeLayout,
        path,
      ),
    });
    registerSingleDiffNav(reqCwd, path, orderedPaths, (nextPath) => {
      void previewDiff(nextPath);
    });
    wireSingleDiffNavButtons(navCtx, (nextPath) => void previewDiff(nextPath));
    const actionsEl = $('rs-viewer-extra-actions');
    if (actionsEl) {
      wireDiffLayoutToggle(actionsEl, (nextLayout) => renderSingleDiffView(nextLayout));
    }
    if (body) {
      wireDiffExpandControls(body, reqCwd);
      wireFoldableTables(body);
      wireInlineDiffComments(body, reqCwd, path, closeViewerDialog);
    }
    wireCopyPathButton($<HTMLButtonElement>('rs-viewer-copy-path'), path);
    const openBtn = $('rs-viewer-open-file');
    if (openBtn) openBtn.onclick = () => void previewWorkspaceFile(path);
    const histBtn = $('rs-viewer-hist-btn');
    if (histBtn) histBtn.onclick = () => openFileHistoryFromViewer(path);
    const askBtn = $('rs-viewer-ask-btn');
    if (askBtn) askBtn.onclick = () => attachWorkspaceFileToPrompt(path);
  };
  renderSingleDiffView();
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

function wireCommonFileViewerActions(path: string, reqCwd: string): void {
  wireCopyPathButton($<HTMLButtonElement>('rs-viewer-copy-path'), path);
  const diffEl = $('rs-viewer-diff-btn');
  if (diffEl) diffEl.onclick = () => void previewDiff(path);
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
  clearActiveDiffNav();
  const seq = ++viewerLoadSeq;
  const reqCwd = state.cwd;
  const loadingHdr = formatViewerFileTitle(path, 'Loading file…');
  openViewerDialog({
    title: loadingHdr.title,
    subtitle: loadingHdr.subtitle,
    bodyHtml: renderViewerLoadingShimmer('Loading file'),
  });
  let data: WorkspaceFileContentResponse;
  try {
    data = await apiGet<WorkspaceFileContentResponse>(
      `/workspace/file?cwd=${encodeURIComponent(reqCwd)}&path=${encodeURIComponent(path)}`,
    );
  } catch (err) {
    if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
    showViewerError(path, 'file', err);
    return;
  }
  if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;

  const sizeLabel = formatFileSize(data.size_bytes);
  const metaSub = data.is_binary
    ? `${data.mime_type} · ${sizeLabel}`
    : `${data.line_count} lines · ${sizeLabel}${data.truncated ? ' · truncated' : ''}`;
  const normPath = path.replace(/\\/g, '/');
  const hasGitDiff = Boolean(
    state.gitStatus?.files?.some((f) => f.path.replace(/\\/g, '/') === normPath),
  );
  const copyPathBtn = viewerIconBtn('rs-viewer-copy-path', 'copy', 'Copy path');
  const diffBtn = hasGitDiff
    ? viewerIconBtn('rs-viewer-diff-btn', 'fileDiff', 'View working-tree diff')
    : '';
  const dlBtn = viewerIconBtn('rs-viewer-dl-btn', 'download', 'Download file from host');
  const histBtn = viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history');
  const askBtn = viewerAskBtn();
  const buildFileActions = (extraUtil = ''): string =>
    `<span class="rs-viewer-tool-group">${copyPathBtn}${diffBtn}${dlBtn}${histBtn}${extraUtil}</span>${TOOLBAR_SEP}${askBtn}${TOOLBAR_SEP}`;
  const commonActions = buildFileActions();
  const fileHdr = formatViewerFileTitle(path, metaSub);

  if (data.is_binary && data.mime_type.startsWith('image/')) {
    const rawPath = `/workspace/raw?cwd=${encodeURIComponent(reqCwd)}&path=${
      encodeURIComponent(path)
    }`;
    openViewerDialog({
      title: fileHdr.title,
      subtitle: fileHdr.subtitle,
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
      title: fileHdr.title,
      subtitle: fileHdr.subtitle,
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
      if (seq !== viewerLoadSeq || state.cwd !== reqCwd) return;
      const mdModeBtn = rendered
        ? viewerIconBtn('rs-md-mode-btn', 'code', 'View source')
        : viewerIconBtn(
          'rs-md-mode-btn',
          'eye',
          'View rendered Markdown',
          'outline secondary active',
        );
      const body = openViewerDialog({
        title: fileHdr.title,
        subtitle: fileHdr.subtitle,
        actionsHtml: buildFileActions(mdModeBtn),
        bodyHtml: rendered
          ? `<div class="rs-agent-body">${renderMarkdown(data.content || '')}</div>`
          : renderFoldableFileHtml('markdown', data.content || '', data.highlight ?? null),
      });
      if (!rendered) wireFoldableTables(body);
      wireCommonFileViewerActions(path, reqCwd);
      const modeBtn = $('rs-md-mode-btn');
      if (modeBtn) modeBtn.onclick = () => ((rendered = !rendered), drawMd());
    };
    drawMd();
  } else {
    const fileName = path.split(/[\\/]/).pop() || '';
    const ext = fileName.includes('.') ? (fileName.split('.').pop() || '').toLowerCase() : '';
    const isPatchFile = ext === 'diff' || ext === 'patch';
    const body = openViewerDialog({
      title: fileHdr.title,
      subtitle: fileHdr.subtitle,
      actionsHtml: commonActions,
      bodyHtml: isPatchFile
        ? renderCodeCard(ext, data.content || '', true, data.highlight ?? null, true)
        : renderFoldableFileHtml(ext, data.content || '', data.highlight ?? null),
    });
    if (!isPatchFile) wireFoldableTables(body);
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
