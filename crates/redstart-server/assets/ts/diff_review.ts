/** Stacked multi-file diff review, local Branch Compare, Viewed toggles, Copy path, and Prev/Next cycling. */
import { $, escapeHtml, getErrorMessage, lucideSvg } from '@rs/dom';
import { apiGet } from '@rs/api';
import { appHooks, state } from '@rs/state';
import {
  type CommitFileStat,
  parseUnifiedDiffFiles,
  renderStructuredDiffTable,
} from '@rs/diff_table';
import {
  type DiffExpandMeta,
  type DiffLayoutMode,
  getPreferredDiffLayout,
  renderDiffLayoutToggleHtml,
  setPreferredDiffLayout,
} from '@rs/diff_split';
import { wireFoldableTables } from '@rs/code_fold';
import { wireDiffExpandControls } from '@rs/diff_expand';
import { wireInlineDiffComments } from '@rs/inline_review_dom';
import {
  renderDiffCountsHtml,
  renderDiffstatBlocksHtml,
  renderGitFileIconHtml,
  renderLeadingPathHtml,
} from '@rs/git_visuals';
import type { SemanticHighlight } from '@rs/types';

export interface GitAllChangesResponse {
  mode: 'working' | 'branch' | string;
  base_ref?: string | null;
  head_ref?: string | null;
  diff: string;
  truncated?: boolean;
  files?: CommitFileStat[];
  highlight?: SemanticHighlight | null;
}

export interface DiffNavContext {
  paths: readonly string[];
  index: number;
  prevPath: string | null;
  nextPath: string | null;
}

const viewedFileKeys = new Set<string>();
let activeDiffNav: {
  cwd: string;
  paths: string[];
  index: number;
  onNavigate: (path: string) => void;
} | null = null;
const boundKeyNavDocs = new WeakSet<Document>();

export function clearActiveDiffNav(): void {
  activeDiffNav = null;
}

export function resolveDiffNavContext(
  currentPath: string,
  orderedPaths: readonly string[],
): DiffNavContext | null {
  if (orderedPaths.length < 2) return null;
  const norm = currentPath.replace(/\\/g, '/');
  const idx = orderedPaths.findIndex((p) => p.replace(/\\/g, '/') === norm);
  if (idx < 0) return null;
  return {
    paths: orderedPaths,
    index: idx,
    prevPath: idx > 0 ? (orderedPaths[idx - 1] ?? null) : null,
    nextPath: idx + 1 < orderedPaths.length ? (orderedPaths[idx + 1] ?? null) : null,
  };
}

export function registerSingleDiffNav(
  cwd: string,
  currentPath: string,
  orderedPaths: readonly string[],
  onNavigate: (path: string) => void,
): DiffNavContext | null {
  const ctx = resolveDiffNavContext(currentPath, orderedPaths);
  if (!ctx) {
    activeDiffNav = null;
    return null;
  }
  activeDiffNav = { cwd, paths: orderedPaths.slice(), index: ctx.index, onNavigate };
  ensureDiffKeyboardShortcuts();
  return ctx;
}

function ensureDiffKeyboardShortcuts(): void {
  if (typeof document === 'undefined' || boundKeyNavDocs.has(document)) return;
  boundKeyNavDocs.add(document);
  document.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (!activeDiffNav) return;
    if (activeDiffNav.cwd !== state.cwd) {
      activeDiffNav = null;
      return;
    }
    const dlg = $<HTMLDialogElement>('rs-viewer-dialog');
    if (!dlg || !dlg.open) {
      activeDiffNav = null;
      return;
    }
    if (ev.isComposing) return;
    const activeEl = document.activeElement as HTMLElement | null;
    const tag = (activeEl?.tagName || '').toUpperCase();
    if (
      tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || activeEl?.isContentEditable
    ) return;
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    if (ev.key === 'j' || ev.key === ']') {
      const next = activeDiffNav.paths[activeDiffNav.index + 1];
      if (next) {
        ev.preventDefault();
        activeDiffNav.onNavigate(next);
      }
    } else if (ev.key === 'k' || ev.key === '[') {
      const prev = activeDiffNav.paths[activeDiffNav.index - 1];
      if (prev) {
        ev.preventDefault();
        activeDiffNav.onNavigate(prev);
      }
    }
  });
}

export const TOOLBAR_SEP = '<span class="rs-toolbar-sep" aria-hidden="true"></span>';

export function formatViewerFileTitle(
  path: string,
  suffix: string,
): { title: string; subtitle: string } {
  const norm = path.replace(/\\/g, '/');
  const slash = norm.lastIndexOf('/');
  if (slash <= 0) return { title: path, subtitle: suffix };
  const dir = norm.slice(0, slash);
  const name = norm.slice(slash + 1) || path;
  return { title: name, subtitle: suffix ? `${dir} · ${suffix}` : dir };
}

export function viewerIconBtn(
  id: string,
  icon: string,
  title: string,
  extraClass = 'outline secondary',
): string {
  return `<button type="button" class="${extraClass} rs-icon-btn" id="${id}" aria-label="${title}" title="${title}">${
    lucideSvg(icon, 15)
  }</button>`;
}

export function viewerAskBtn(): string {
  return `<button type="button" class="rs-toolbar-ask-btn" id="rs-viewer-ask-btn" aria-label="Ask agent about this file" title="Ask agent about this file">${
    lucideSvg('messageSquarePlus', 14)
  }<span>Ask</span></button>`;
}

export function renderSingleDiffNavHtml(ctx: DiffNavContext | null): string {
  if (!ctx) return '';
  const prevDis = ctx.prevPath ? '' : ' disabled';
  const nextDis = ctx.nextPath ? '' : ' disabled';
  return `<span class="rs-diff-nav-group" role="group" aria-label="Changed files">` +
    `<button type="button" class="rs-icon-btn" id="rs-viewer-prev-diff" title="Previous changed file (k / [)" aria-label="Previous changed file"${prevDis}>${
      lucideSvg('chevronLeft', 14)
    }</button>` +
    `<span class="rs-diff-nav-count rs-mono">${ctx.index + 1}/${ctx.paths.length}</span>` +
    `<button type="button" class="rs-icon-btn" id="rs-viewer-next-diff" title="Next changed file (j / ])" aria-label="Next changed file"${nextDis}>${
      lucideSvg('chevronRight', 14)
    }</button></span>`;
}

export function wireSingleDiffNavButtons(
  ctx: DiffNavContext | null,
  onNavigate: (path: string) => void,
): void {
  if (!ctx) return;
  const prevBtn = $<HTMLButtonElement>('rs-viewer-prev-diff');
  if (prevBtn && ctx.prevPath) prevBtn.onclick = () => onNavigate(ctx.prevPath!);
  const nextBtn = $<HTMLButtonElement>('rs-viewer-next-diff');
  if (nextBtn && ctx.nextPath) nextBtn.onclick = () => onNavigate(ctx.nextPath!);
}

export function wireCopyPathButton(btn: HTMLButtonElement | null, path: string): void {
  if (!btn) return;
  btn.onclick = (ev: MouseEvent) => {
    ev.preventDefault();
    ev.stopPropagation();
    globalThis.navigator?.clipboard?.writeText(path).catch(() => {});
    const orig = btn.innerHTML;
    btn.innerHTML = lucideSvg('check', 14);
    setTimeout(() => (btn.innerHTML = orig), 1100);
  };
}

export function renderCopyPathBtnHtml(path: string, idAttr = ''): string {
  const idPart = idAttr ? ` id="${escapeHtml(idAttr)}"` : '';
  return `<button type="button" class="rs-mini-icon-btn rs-copy-path-btn"${idPart} data-copy-path="${
    escapeHtml(path)
  }" title="Copy path" aria-label="Copy path">${lucideSvg('copy', 13)}</button>`;
}

export function renderViewedCheckboxHtml(scopeKey: string, path: string): string {
  const key = `${scopeKey}:${path}`;
  const checked = viewedFileKeys.has(key);
  return `<label class="rs-viewed-toggle" title="Mark file as viewed"><input type="checkbox" class="rs-viewed-cb" data-viewed-key="${
    escapeHtml(key)
  }"${checked ? ' checked' : ''}><span>Viewed</span></label>`;
}

export function wireStackedDiffInteractions(
  body: HTMLElement,
  onOpenFileHistory: (path: string) => void,
): void {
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
      if (btn.dataset.path) onOpenFileHistory(btn.dataset.path);
    };
  });
  body.querySelectorAll<HTMLButtonElement>('.rs-copy-path-btn[data-copy-path]').forEach((btn) => {
    wireCopyPathButton(btn, btn.dataset.copyPath || '');
  });

  const progressEl = body.querySelector<HTMLElement>('#rs-viewed-progress');
  const syncProgress = (): void => {
    const boxes = Array.from(body.querySelectorAll<HTMLInputElement>('.rs-viewed-cb'));
    if (!progressEl || !boxes.length) return;
    const count = boxes.filter((b) => b.checked).length;
    progressEl.textContent = `${count}/${boxes.length} viewed`;
  };

  body.querySelectorAll<HTMLLabelElement>('.rs-viewed-toggle').forEach((lbl) => {
    lbl.onclick = (ev) => ev.stopPropagation();
  });
  body.querySelectorAll<HTMLInputElement>('.rs-viewed-cb').forEach((cb) => {
    const key = cb.dataset.viewedKey || '';
    if (key && viewedFileKeys.has(key)) cb.checked = true;
    const card = cb.closest<HTMLDetailsElement>('.rs-diff-file');
    if (card && cb.checked) {
      card.open = false;
      card.classList.add('is-viewed');
    }
    cb.onchange = () => {
      if (cb.checked) {
        if (key) viewedFileKeys.add(key);
        if (card) {
          card.open = false;
          card.classList.add('is-viewed');
        }
      } else {
        if (key) viewedFileKeys.delete(key);
        if (card) {
          card.open = true;
          card.classList.remove('is-viewed');
        }
      }
      syncProgress();
    };
  });
  syncProgress();
}

export function wireDiffLayoutToggle(
  root: HTMLElement,
  onLayoutChange: (mode: DiffLayoutMode) => void,
): void {
  root.querySelectorAll<HTMLButtonElement>('button[data-diff-layout]').forEach((btn) => {
    btn.onclick = (ev: MouseEvent) => {
      ev.preventDefault();
      const next: DiffLayoutMode = btn.dataset.diffLayout === 'split' ? 'split' : 'unified';
      if (getPreferredDiffLayout() === next && btn.classList.contains('active')) return;
      setPreferredDiffLayout(next);
      onLayoutChange(next);
    };
  });
}

export function renderAllChangesReviewHtml(
  data: GitAllChangesResponse,
  scopeKey: string,
  layout?: DiffLayoutMode,
  filterPaths?: readonly string[] | null,
): string {
  const activeLayout = layout ?? getPreferredDiffLayout();
  const filterSet = filterPaths?.length ? new Set(filterPaths) : null;
  const rawStats = Array.isArray(data.files) ? data.files : [];
  const statsList = filterSet ? rawStats.filter((f) => filterSet.has(f.path)) : rawStats;
  const totalAdded = statsList.reduce((acc, f) => acc + (f.added || 0), 0);
  const totalRemoved = statsList.reduce((acc, f) => acc + (f.removed || 0), 0);
  const statByPath = new Map(statsList.map((f) => [f.path, f]));
  const isBranch = data.mode === 'branch';

  const modeBar = `<div class="rs-review-mode-bar">` +
    `<button type="button" class="rs-chip${
      !isBranch ? ' active' : ''
    }" data-review-mode="working">Working tree</button>` +
    `<button type="button" class="rs-chip${
      isBranch ? ' active' : ''
    }" data-review-mode="branch">Branch compare</button>` +
    renderDiffLayoutToggleHtml(activeLayout) +
    `<span class="rs-muted rs-mono" id="rs-viewed-progress" style="margin-left:auto;font-size:0.74rem;"></span>` +
    `</div>`;

  const rangeLabel = data.base_ref && data.head_ref
    ? `<span class="rs-mono" style="font-size:0.76rem;">${escapeHtml(data.base_ref)} → <strong>${
      escapeHtml(data.head_ref)
    }</strong></span>`
    : '';
  const summaryStatsHtml = statsList.length
    ? `<span class="rs-git-summary-stats">${statsList.length} file${
      statsList.length === 1 ? '' : 's'
    } · ${renderDiffCountsHtml(totalAdded, totalRemoved)} ${
      renderDiffstatBlocksHtml(totalAdded, totalRemoved)
    }</span>`
    : '';
  const allParsed = parseUnifiedDiffFiles(data.diff || '');
  const parsedFiles = filterSet ? allParsed.filter((pf) => filterSet.has(pf.path)) : allParsed;
  const parsedIdxByPath = new Map<string, number>();
  parsedFiles.forEach((pf, idx) => {
    if (!parsedIdxByPath.has(pf.path)) parsedIdxByPath.set(pf.path, idx);
  });
  const filesSummaryHtml = statsList.length
    ? `<div class="rs-commit-files">${
      statsList
        .map((f) => {
          const st = f.status || (f.added > 0 && f.removed === 0 ? 'A' : 'M');
          const tip = f.old_path ? `${f.old_path} → ${f.path}` : f.path;
          const targetIdx = parsedIdxByPath.get(f.path);
          const idxAttr = targetIdx !== undefined ? ` data-file-idx="${targetIdx}"` : ' disabled';
          return `<button type="button" class="rs-file-pill"${idxAttr} title="${escapeHtml(tip)}">${
            renderGitFileIconHtml(st, 13)
          }${renderLeadingPathHtml(f.path)}<span class="rs-file-stats">${
            renderDiffCountsHtml(f.added, f.removed, Boolean(f.binary))
          }</span></button>`;
        })
        .join('')
    }</div>`
    : '';

  const headerCard = `<div class="rs-commit-card">${modeBar}` +
    `<div class="rs-commit-meta">${rangeLabel}${summaryStatsHtml}</div>${filesSummaryHtml}</div>`;

  const diffsHtml = parsedFiles.length
    ? parsedFiles
      .map((f, idx) => {
        const st = statByPath.get(f.path);
        const added = st ? st.added : f.added;
        const removed = st ? st.removed : f.removed;
        const badge = f.badge || (st && st.binary ? 'binary' : '');
        const statusCode = st?.status || (badge === 'added'
          ? 'A'
          : badge === 'deleted'
          ? 'D'
          : badge === 'renamed'
          ? 'R'
          : badge === 'copied'
          ? 'C'
          : 'M');
        const oldPath = st?.old_path || (f.oldPath && f.oldPath !== f.path ? f.oldPath : null);
        const renameNote = oldPath
          ? `<span class="rs-diff-rename-note rs-muted" title="From ${
            escapeHtml(oldPath)
          }"><span aria-hidden="true">←</span><span class="rs-diff-rename-path"><bdi>${
            escapeHtml(oldPath)
          }</bdi></span></span>`
          : '';
        const countsHtml = renderDiffCountsHtml(added, removed, badge === 'binary');
        const ePath = escapeHtml(f.path);
        const tip = oldPath ? `${oldPath} → ${f.path}` : f.path;
        const isDeleted = statusCode === 'D' || badge === 'deleted';
        const expandMeta: DiffExpandMeta = {
          path: f.path,
          gitRef: isBranch ? 'HEAD' : null,
          side: 'new',
          disabled: badge === 'binary' || statusCode === 'A' || badge === 'added' || isDeleted,
          disableBottomExpand: Boolean(data.truncated) && idx === parsedFiles.length - 1,
        };
        return `<details open class="rs-diff-file" id="rs-diff-file-${idx}" data-diff-file="${ePath}">
          <summary class="rs-diff-file-hdr">
            <span class="rs-diff-file-hdr-left" title="${escapeHtml(tip)}">${
          renderGitFileIconHtml(statusCode, 14)
        }${renderLeadingPathHtml(f.path)}${renameNote}</span>
            <span class="rs-file-stats">
              ${countsHtml}
              ${renderCopyPathBtnHtml(f.path)}
              <button type="button" class="rs-mini-icon-btn rs-diff-file-hist" data-path="${ePath}" aria-label="File git history" title="File git history">${
          lucideSvg('history', 13)
        }</button>
              ${renderViewedCheckboxHtml(scopeKey, f.path)}
            </span>
          </summary>
          ${
          renderStructuredDiffTable(f.lines, data.highlight ?? null, f.lineIndices, {
            layout: activeLayout,
            expandMeta,
          })
        }
        </details>`;
      })
      .join('')
    : `<div class="rs-muted">${
      isBranch ? 'No branch differences against base.' : 'Working tree clean.'
    }</div>`;

  const truncNote = data.truncated
    ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated at 256 KB.</div>'
    : '';
  return headerCard + diffsHtml + truncNote;
}

export async function loadAndRenderAllChangesReview(
  mode: 'working' | 'branch',
  openDialog: (opts: { title: string; subtitle?: string; bodyHtml?: string }) => HTMLElement | null,
  renderShimmer: (label: string) => string,
  nextSeq: () => number,
  isCurrentSeq: (seq: number) => boolean,
  onOpenHistory: (path: string) => void,
  onCloseViewer?: () => void,
  filterPaths?: readonly string[] | null,
): Promise<void> {
  clearActiveDiffNav();
  const seq = nextSeq();
  const reqCwd = state.cwd;
  const isTurnFiltered = mode === 'working' && Boolean(filterPaths?.length);
  const title = mode === 'branch'
    ? 'Branch compare'
    : (isTurnFiltered ? 'Current turn changes' : 'All working-tree changes');
  openDialog({ title, subtitle: 'Loading diff…', bodyHtml: renderShimmer('Loading diff') });
  let data: GitAllChangesResponse;
  try {
    data = await apiGet<GitAllChangesResponse>(
      `/workspace/diff-all?cwd=${encodeURIComponent(reqCwd)}&mode=${encodeURIComponent(mode)}`,
    );
  } catch (err) {
    if (!isCurrentSeq(seq) || state.cwd !== reqCwd) return;
    openDialog({
      title,
      subtitle: 'Error',
      bodyHtml: `<div class="rs-muted">Failed to load diff (${
        escapeHtml(getErrorMessage(err, 'error'))
      }).</div>`,
    });
    return;
  }
  if (!isCurrentSeq(seq) || state.cwd !== reqCwd) return;

  const subtitle = data.base_ref && data.head_ref
    ? `${data.base_ref} → ${data.head_ref}`
    : (mode === 'branch' ? 'Branch compare' : 'Working tree');
  const scopeKey = `review:${reqCwd}:${mode}:${data.base_ref || ''}:${data.head_ref || ''}`;

  const renderReviewBody = (layout?: DiffLayoutMode): void => {
    if (!isCurrentSeq(seq) || state.cwd !== reqCwd) return;
    const filt = isTurnFiltered ? filterPaths : null;
    const body = openDialog({
      title,
      subtitle,
      bodyHtml: renderAllChangesReviewHtml(data, scopeKey, layout, filt),
    });
    if (!body) return;
    wireStackedDiffInteractions(body, onOpenHistory);
    wireDiffExpandControls(body, reqCwd);
    wireFoldableTables(body);
    wireInlineDiffComments(body, reqCwd, null, onCloseViewer);
    wireDiffLayoutToggle(body, (nextLayout) => renderReviewBody(nextLayout));
    body.querySelectorAll<HTMLButtonElement>('button[data-review-mode]').forEach((btn) => {
      btn.onclick = () => {
        const nextMode = btn.dataset.reviewMode === 'branch' ? 'branch' : 'working';
        if (nextMode === mode && !isTurnFiltered) return;
        void loadAndRenderAllChangesReview(
          nextMode,
          openDialog,
          renderShimmer,
          nextSeq,
          isCurrentSeq,
          onOpenHistory,
          onCloseViewer,
        );
      };
    });
  };
  renderReviewBody();
  appHooks.syncTabStatus();
}
