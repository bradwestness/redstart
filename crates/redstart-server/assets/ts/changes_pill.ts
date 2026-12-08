/** Changes Pill (+N -M · K files, Turn vs Uncommitted) & Queued Review Pill above composer. */
import { $, escapeHtml, lucideSvg } from '@rs/dom';
import {
  type ChangesPillScope,
  type ChangesPillSummary,
  clearReviewComments,
  computeTurnEditStats,
  computeUncommittedStats,
  formatCommentAnchorLabel,
  getReviewComments,
  onInlineReviewChange,
  removeReviewComment,
  sendQueuedInlineReview,
} from '@rs/inline_review';
import { state } from '@rs/state';
import { previewAllChanges, previewDiff } from '@rs/viewer';

let preferredScope: ChangesPillScope = 'uncommitted';
let userPickedScope = false;
let reviewPopoverOpen = false;
let initialized = false;

export function getChangesPillScope(): ChangesPillScope {
  return preferredScope;
}

export function setChangesPillScope(scope: ChangesPillScope): void {
  preferredScope = scope;
  userPickedScope = true;
  renderChangesPill();
}

function safeRemoveById(id: string): void {
  const el = $(id);
  if (el && typeof el.remove === 'function') el.remove();
}

export function resetChangesPillForTest(): void {
  preferredScope = 'uncommitted';
  userPickedScope = false;
  reviewPopoverOpen = false;
  initialized = false;
  safeRemoveById('rs-changes-pill');
  safeRemoveById('rs-review-pill');
  safeRemoveById('rs-review-popover');
}

export function resolveActiveChangesSummary(): {
  active: ChangesPillSummary;
  turn: ChangesPillSummary;
  uncommitted: ChangesPillSummary;
} {
  const turn = computeTurnEditStats(state.items, state.cwd, state.gitStatus);
  const uncommitted = computeUncommittedStats(state.gitStatus);
  let scope: ChangesPillScope = preferredScope;
  if (!userPickedScope) {
    scope = uncommitted.fileCount > 0
      ? 'uncommitted'
      : (turn.fileCount > 0 ? 'turn' : 'uncommitted');
  } else if (scope === 'turn' && turn.fileCount === 0 && uncommitted.fileCount > 0) {
    scope = 'uncommitted';
  } else if (scope === 'uncommitted' && uncommitted.fileCount === 0 && turn.fileCount > 0) {
    scope = 'turn';
  }
  return {
    active: scope === 'turn' ? turn : uncommitted,
    turn,
    uncommitted,
  };
}

function openChangesReview(summary: ChangesPillSummary): void {
  if (summary.paths.length === 1 && summary.paths[0]) {
    void previewDiff(summary.paths[0]);
    return;
  }
  if (summary.scope === 'turn' && summary.paths.length > 0) {
    void previewAllChanges('working', summary.paths);
    return;
  }
  void previewAllChanges('working');
}

function closeReviewPopover(): void {
  reviewPopoverOpen = false;
  safeRemoveById('rs-review-popover');
}

function renderReviewPopover(anchorEl: HTMLElement): void {
  safeRemoveById('rs-review-popover');
  const comments = getReviewComments(state.cwd);
  if (!reviewPopoverOpen || !comments.length) {
    reviewPopoverOpen = false;
    return;
  }
  const pop = document.createElement('div');
  pop.id = 'rs-review-popover';
  pop.className = 'rs-review-popover';
  pop.setAttribute('role', 'dialog');
  pop.setAttribute('aria-label', 'Queued diff review comments');

  const itemsHtml = comments.map((c) => {
    const loc = `${c.path} · ${formatCommentAnchorLabel(c)}`;
    return `<div class="rs-review-pop-item">` +
      `<div class="rs-review-pop-row">` +
      `<button type="button" class="rs-review-pop-jump rs-mono" data-jump-path="${
        escapeHtml(c.path)
      }" title="Open diff for ${escapeHtml(c.path)}">${escapeHtml(loc)}</button>` +
      `<button type="button" class="rs-mini-icon-btn rs-review-pop-del" data-comment-id="${
        escapeHtml(c.id)
      }" aria-label="Remove comment" title="Remove comment">${lucideSvg('trash2', 12)}</button>` +
      `</div>` +
      `<div class="rs-review-pop-body">${escapeHtml(c.comment)}</div>` +
      `</div>`;
  }).join('');

  pop.innerHTML = `<div class="rs-review-pop-hdr">` +
    `<strong>Review comments (${comments.length})</strong>` +
    `<span class="rs-review-pop-hdr-actions">` +
    `<button type="button" class="outline secondary rs-mini-btn" id="rs-review-pop-clear">Clear</button>` +
    `<button type="button" class="rs-mini-btn" id="rs-review-pop-send">${
      lucideSvg('send', 12)
    }<span>Send review</span></button>` +
    `</span></div>` +
    `<div class="rs-review-pop-list">${itemsHtml}</div>`;

  const host = anchorEl.closest('.rs-composer-wrap') || document.body;
  host.appendChild(pop);

  const clearBtn = pop.querySelector<HTMLButtonElement>('#rs-review-pop-clear');
  if (clearBtn) {
    clearBtn.onclick = () => {
      clearReviewComments(state.cwd);
      closeReviewPopover();
    };
  }
  const sendBtn = pop.querySelector<HTMLButtonElement>('#rs-review-pop-send');
  if (sendBtn) {
    sendBtn.onclick = () => {
      closeReviewPopover();
      sendQueuedInlineReview();
    };
  }
  pop.querySelectorAll<HTMLButtonElement>('.rs-review-pop-jump').forEach((btn) => {
    btn.onclick = () => {
      const p = btn.dataset.jumpPath;
      closeReviewPopover();
      if (p) void previewDiff(p);
    };
  });
  pop.querySelectorAll<HTMLButtonElement>('.rs-review-pop-del').forEach((btn) => {
    btn.onclick = () => {
      if (btn.dataset.commentId) removeReviewComment(btn.dataset.commentId);
      renderReviewPopover(anchorEl);
    };
  });
}

function ensureStripSlot(
  id: string,
  className: string,
  afterId = 'rs-branch-pill',
): HTMLElement | null {
  const strip = $('rs-status-strip');
  if (!strip) return null;
  let el = $(id) ??
    (Array.from(strip.children).find((c) => c.id === id) as HTMLElement | undefined) ??
    null;
  if (!el) {
    el = document.createElement('span');
    el.id = id;
    el.className = className;
    const anchor = $(afterId) ??
      (Array.from(strip.children).find((c) => c.id === afterId) as HTMLElement | undefined) ??
      $('rs-branch-pill');
    if (anchor && anchor.parentElement === strip) {
      strip.insertBefore(el, anchor.nextSibling);
    } else {
      strip.appendChild(el);
    }
  }
  return el;
}

export function renderChangesPill(): void {
  const strip = $('rs-status-strip');
  if (!strip) return;

  const { active, turn, uncommitted } = resolveActiveChangesSummary();
  const hasTurn = turn.fileCount > 0;
  const hasUncommitted = uncommitted.fileCount > 0;
  const hasAnyChanges = hasTurn || hasUncommitted;

  const changesSlot = ensureStripSlot('rs-changes-pill', 'rs-changes-pill');
  if (changesSlot) {
    changesSlot.hidden = !hasAnyChanges;
    if (hasAnyChanges) {
      const countsHtml = active.added > 0 || active.removed > 0
        ? `<span class="rs-diff-add">+${active.added}</span>` +
          `<span class="rs-diff-del">-${active.removed}</span>` +
          `<span class="rs-changes-sep" aria-hidden="true">·</span>`
        : '';
      const filesLabel = `${active.fileCount} file${active.fileCount === 1 ? '' : 's'}`;
      const scopeLabel = active.scope === 'turn' ? 'This turn' : 'All';
      const canToggle = hasTurn && hasUncommitted;
      const toggleHtml = canToggle
        ? `<button type="button" class="rs-changes-scope-btn" title="Switch between current-turn edits and all uncommitted changes" aria-label="Switch changes scope">${
          escapeHtml(scopeLabel)
        }</button>`
        : `<span class="rs-changes-scope-tag">${escapeHtml(scopeLabel)}</span>`;
      const mainTitle = active.scope === 'turn'
        ? 'Review files edited in this turn'
        : 'Review all uncommitted changes';
      changesSlot.innerHTML = `<button type="button" class="rs-changes-pill-main rs-mono" title="${
        escapeHtml(mainTitle)
      }">${lucideSvg('fileDiff', 12)}${countsHtml}<span>${
        escapeHtml(filesLabel)
      }</span></button>${toggleHtml}`;

      const mainBtn = changesSlot.querySelector<HTMLButtonElement>('.rs-changes-pill-main');
      if (mainBtn) mainBtn.onclick = () => openChangesReview(active);
      const scopeBtn = changesSlot.querySelector<HTMLButtonElement>('.rs-changes-scope-btn');
      if (scopeBtn) {
        scopeBtn.onclick = (ev: MouseEvent) => {
          ev.stopPropagation();
          setChangesPillScope(active.scope === 'turn' ? 'uncommitted' : 'turn');
        };
      }
    } else {
      changesSlot.innerHTML = '';
    }
  }

  const comments = getReviewComments(state.cwd);
  const reviewSlot = ensureStripSlot('rs-review-pill', 'rs-review-pill', 'rs-changes-pill');
  if (reviewSlot) {
    reviewSlot.hidden = comments.length === 0;
    if (comments.length > 0) {
      reviewSlot.innerHTML =
        `<button type="button" class="rs-review-pill-main rs-mono" title="Inspect queued inline diff review comments">${
          lucideSvg('messageSquare', 12)
        }<span>Review (${comments.length})</span></button>` +
        `<button type="button" class="rs-review-pill-send" title="Send review comments to agent" aria-label="Send review">${
          lucideSvg('send', 11)
        }<span>Send</span></button>`;
      const mainBtn = reviewSlot.querySelector<HTMLButtonElement>('.rs-review-pill-main');
      if (mainBtn) {
        mainBtn.onclick = (ev: MouseEvent) => {
          ev.stopPropagation();
          reviewPopoverOpen = !reviewPopoverOpen;
          renderReviewPopover(reviewSlot);
        };
      }
      const sendBtn = reviewSlot.querySelector<HTMLButtonElement>('.rs-review-pill-send');
      if (sendBtn) {
        sendBtn.onclick = (ev: MouseEvent) => {
          ev.stopPropagation();
          closeReviewPopover();
          sendQueuedInlineReview();
        };
      }
      if (reviewPopoverOpen) renderReviewPopover(reviewSlot);
    } else {
      reviewSlot.innerHTML = '';
      closeReviewPopover();
    }
  }
}

export function initChangesPill(): void {
  if (initialized) return;
  initialized = true;
  onInlineReviewChange(() => renderChangesPill());
  if (typeof document !== 'undefined') {
    document.addEventListener('click', (ev: Event) => {
      if (!reviewPopoverOpen) return;
      const t = ev.target instanceof Element ? ev.target : null;
      if (t && (t.closest('#rs-review-popover') || t.closest('#rs-review-pill'))) return;
      closeReviewPopover();
    });
  }
  renderChangesPill();
}
