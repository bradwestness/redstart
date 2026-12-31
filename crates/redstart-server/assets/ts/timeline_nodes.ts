/** Node builders and in-place patchers for Redstart's Web UI timeline items. */
import { hasComposerMarkdownSyntax } from '@rs/composer_markdown';
import { $, escapeHtml, lucideSvg } from '@rs/dom';
import { patchMarkdownBlocksInPlace, renderMarkdown, wireCopyCodeButtons } from '@rs/markdown';
import { appHooks } from '@rs/state';
import { getAskQuestionToolState, webItemDetailKey } from '@rs/tool_groups';
import { bindDetailsToggle, patchToolDetailsNode, type RedstartDetailsElement } from '@rs/tools';
import {
  formatTurnPillLabel,
  openTurnTelemetryPopover,
  type TurnTelemetryRecord,
} from '@rs/turn_telemetry';
import type {
  AgentTimelineItem,
  AskQuestionItem,
  DividerTimelineItem,
  PermissionOption,
  PermissionTimelineItem,
  TimelineItem,
  ToolTimelineItem,
} from '@rs/types';
import { renderUserAttachmentsHtml, resolveUserDisplay } from '@rs/user_attachments';
import { resolveWorkspaceMediaFile } from '@rs/shared_media';
import {
  hydrateWorkspaceMedia,
  renderWorkspaceMediaCardHtml,
  teardownMediaElements,
} from '@rs/workspace_media';

export type { RedstartDetailsElement };

export interface AgentMessageElement extends HTMLElement {
  _rsBody?: string;
}

export function buildDividerNode(item: DividerTimelineItem): HTMLDivElement {
  const div = document.createElement('div');
  div.className = 'rs-timeline-divider rs-mono rs-muted';
  div.innerHTML = '<span class="rs-timeline-divider-line"></span>' +
    `<span class="rs-timeline-divider-label">${lucideSvg('minimize2', 12)}${
      escapeHtml(item.label || 'Context compacted')
    }</span>` +
    '<span class="rs-timeline-divider-line"></span>';
  return div;
}

export function patchAgentNode(
  div: AgentMessageElement,
  item: AgentTimelineItem,
  idx: number,
  isTopLevel = true,
  groupHasTools = false,
  isStreaming = false,
  animateNewBlocks = false,
  renderedBody?: string,
  telemetry: TurnTelemetryRecord | null = null,
): void {
  if (!isTopLevel && item.thought && !item.body) {
    div.classList.add('rs-group-thought');
    const staleThought = div.querySelector(':scope > details.rs-thought');
    if (staleThought) staleThought.remove();
    const staleBody = div.querySelector(':scope > .rs-agent-body');
    if (staleBody) {
      teardownMediaElements(staleBody);
      staleBody.remove();
    }
    const staleFooter = div.querySelector(':scope > .rs-agent-footer');
    if (staleFooter) staleFooter.remove();
    let labelEl = div.querySelector<HTMLElement>(':scope > .rs-group-thought-label');
    if (groupHasTools) {
      if (!labelEl) {
        labelEl = document.createElement('div');
        labelEl.className = 'rs-group-thought-label';
        labelEl.textContent = 'Thought';
        div.prepend(labelEl);
      }
    } else if (labelEl) {
      labelEl.remove();
    }
    let textEl = div.querySelector<HTMLElement>(':scope > .rs-group-thought-body');
    if (!textEl) {
      textEl = document.createElement('div');
      textEl.className = 'rs-group-thought-body';
      div.appendChild(textEl);
    }
    if (textEl.textContent !== item.thought) textEl.textContent = item.thought;
    return;
  }

  div.classList.remove('rs-group-thought');
  const staleGrpLbl = div.querySelector(':scope > .rs-group-thought-label');
  if (staleGrpLbl) staleGrpLbl.remove();
  const staleGrpBody = div.querySelector(':scope > .rs-group-thought-body');
  if (staleGrpBody) staleGrpBody.remove();

  if (item.thought) {
    const thoughtKey = webItemDetailKey(item, idx) ?? `thought:${idx}`;
    let td = div.querySelector<RedstartDetailsElement>(':scope > details.rs-thought');
    if (!td) {
      td = document.createElement('details');
      td.className = 'rs-thought';
      const sum = document.createElement('summary');
      sum.textContent = 'Thought';
      const contentDiv = document.createElement('div');
      td.append(sum, contentDiv);
      bindDetailsToggle(td, thoughtKey, isTopLevel);
      div.prepend(td);
    } else {
      td._rsIsTopLevel = Boolean(isTopLevel);
    }
    const contentDiv = td.querySelector<HTMLElement>(':scope > div');
    if (contentDiv && contentDiv.textContent !== item.thought) {
      contentDiv.textContent = item.thought;
    }
  } else {
    const staleThought = div.querySelector(':scope > details.rs-thought');
    if (staleThought) staleThought.remove();
  }

  if (item.body) {
    const bodyText = renderedBody !== undefined ? renderedBody : item.body;
    let body = div.querySelector<HTMLElement>(':scope > .rs-agent-body');
    if (!body) {
      body = document.createElement('div');
      body.className = 'rs-agent-body';
      div.appendChild(body);
    }
    const wasStreaming = body.classList.contains('rs-streaming');
    body.classList.toggle('rs-streaming', Boolean(isStreaming));
    if (div._rsBody !== bodyText || (wasStreaming && !isStreaming)) {
      div._rsBody = bodyText;
      patchMarkdownBlocksInPlace(body, bodyText, Boolean(isStreaming), animateNewBlocks);
    }
    let footer = div.querySelector<HTMLElement>(':scope > .rs-agent-footer');
    if (!footer) {
      footer = document.createElement('div');
      footer.className = 'rs-agent-footer';
      const tokBtn = document.createElement('button');
      tokBtn.type = 'button';
      tokBtn.className = 'rs-mono rs-tok-span rs-tok-btn';
      tokBtn.title = 'Inspect turn telemetry (tok/s, TTFT, phases, tokens)';
      const copyBtn = document.createElement('button');
      copyBtn.type = 'button';
      copyBtn.className = 'rs-mini-icon-btn rs-copy-reply-btn';
      copyBtn.title = 'Copy reply';
      copyBtn.innerHTML = lucideSvg('copy', 14);
      footer.append(tokBtn, copyBtn);
      div.appendChild(footer);
    }
    const tokBtn = footer.querySelector<HTMLElement>('.rs-tok-span');
    if (tokBtn) {
      const label = formatTurnPillLabel(item.body.length, telemetry);
      const nextHtml = `${lucideSvg('activity', 12)}<span>${escapeHtml(label)}</span>`;
      if (tokBtn.innerHTML !== nextHtml) tokBtn.innerHTML = nextHtml;
      tokBtn.dataset.telemAnchor = `turn-${idx}`;
      tokBtn.onclick = (e: MouseEvent) => {
        e.stopPropagation();
        openTurnTelemetryPopover(tokBtn, item.body.length, item.thought.length, telemetry);
      };
    }
    const copyBtn = footer.querySelector<HTMLButtonElement>('.rs-copy-reply-btn') ??
      footer.querySelector<HTMLButtonElement>('button:last-of-type');
    if (copyBtn) {
      copyBtn.onclick = () => {
        globalThis.navigator?.clipboard?.writeText(item.body).catch(() => {});
        copyBtn.innerHTML = lucideSvg('check', 14);
        setTimeout(() => {
          copyBtn.innerHTML = lucideSvg('copy', 14);
        }, 1200);
      };
    }
  } else {
    div._rsBody = '';
    const staleBody = div.querySelector(':scope > .rs-agent-body');
    if (staleBody) {
      teardownMediaElements(staleBody);
      staleBody.remove();
    }
    const staleFooter = div.querySelector(':scope > .rs-agent-footer');
    if (staleFooter) staleFooter.remove();
  }
}

export function buildQuestionSection(
  q: AskQuestionItem,
  groupName: string,
  qIdx: number,
  defaultFirst: boolean,
): HTMLDivElement {
  const fs = document.createElement('div');
  fs.className = 'rs-q-section';
  const promptRow = document.createElement('div');
  promptRow.className = 'rs-q-prompt-row';
  if (q.header) {
    const pill = document.createElement('span');
    pill.className = 'rs-branch-pill rs-mono';
    pill.textContent = q.header;
    promptRow.appendChild(pill);
  }
  const promptEl = document.createElement('div');
  promptEl.className = 'rs-q-prompt';
  promptEl.textContent = q.question || '';
  promptRow.appendChild(promptEl);
  fs.appendChild(promptRow);

  const optsWrap = document.createElement('div');
  optsWrap.className = 'rs-q-options';
  const inputType = q.multiSelect ? 'checkbox' : 'radio';
  (q.options || []).forEach((opt, oIdx) => {
    const lbl = document.createElement('label');
    lbl.className = 'rs-q-option';
    const inp = document.createElement('input');
    inp.type = inputType;
    inp.name = groupName;
    inp.value = opt.label;
    if (defaultFirst && !q.multiSelect && oIdx === 0) inp.checked = true;
    const body = document.createElement('span');
    body.className = 'rs-q-option-body';
    body.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${
      opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''
    }`;
    const keyBadge = document.createElement('span');
    keyBadge.className = 'rs-q-key';
    keyBadge.textContent = String(oIdx + 1);
    lbl.append(inp, body, keyBadge);
    optsWrap.appendChild(lbl);
  });

  const otherLbl = document.createElement('label');
  otherLbl.className = 'rs-q-option rs-q-other';
  const otherToggle = document.createElement('input');
  otherToggle.type = inputType;
  otherToggle.name = groupName;
  otherToggle.value = '__other__';
  const otherInput = document.createElement('input');
  otherInput.type = 'text';
  otherInput.className = 'rs-q-other-input';
  otherInput.dataset.other = String(qIdx);
  otherInput.placeholder = 'Other (type custom answer)…';
  otherInput.onfocus = () => {
    otherToggle.checked = true;
  };
  otherInput.oninput = () => {
    if (otherInput.value.trim()) otherToggle.checked = true;
  };
  otherLbl.append(otherToggle, otherInput);
  optsWrap.appendChild(otherLbl);
  fs.appendChild(optsWrap);
  return fs;
}

function collectQuestionValues(
  form: HTMLFormElement,
  groupName: string,
  qIdx: number,
): string[] {
  const checked = Array.from(
    form.querySelectorAll<HTMLInputElement>(`input[name="${groupName}"]:checked`),
  );
  return checked
    .map((inp) => {
      if (inp.value === '__other__') {
        const other = form.querySelector<HTMLInputElement>(`input[data-other="${qIdx}"]`);
        return (other?.value || '').trim();
      }
      return inp.value;
    })
    .filter(Boolean);
}

function buildInteractiveAskQuestionCard(
  idx: number,
  qList: AskQuestionItem[],
): HTMLDivElement {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${
    lucideSvg('helpCircle', 14)
  }${qList.length === 1 ? 'Question' : `Questions (${qList.length})`}</span></div>`;
  const form = document.createElement('form');
  form.className = 'rs-q-form';
  qList.forEach((q, qIdx) =>
    form.appendChild(buildQuestionSection(q, `rs-tq-${idx}-${qIdx}`, qIdx, true))
  );
  const actions = document.createElement('div');
  actions.className = 'rs-q-actions';
  const submitBtn = document.createElement('button');
  submitBtn.type = 'submit';
  submitBtn.className = 'rs-q-submit';
  submitBtn.innerHTML = `${lucideSvg('send', 13)}<span>Send Answer</span>`;
  actions.appendChild(submitBtn);
  form.appendChild(actions);
  form.onsubmit = (e: SubmitEvent) => {
    e.preventDefault();
    const parts: string[] = [];
    qList.forEach((q, qIdx) => {
      const vals = collectQuestionValues(form, `rs-tq-${idx}-${qIdx}`, qIdx);
      if (vals.length) {
        const lastVal = vals[vals.length - 1] ?? '';
        const ans = q.multiSelect ? vals.join(', ') : lastVal;
        parts.push(qList.length === 1 ? ans : `${qIdx + 1}. ${ans}`);
      }
    });
    const reply = parts.join('\n').trim();
    if (!reply) return;
    const promptInput = $<HTMLTextAreaElement>('rs-prompt-input');
    const composerForm = $<HTMLFormElement>('rs-composer-form');
    if (promptInput) promptInput.value = reply;
    composerForm?.requestSubmit();
  };
  div.appendChild(form);
  return div;
}

export function buildPermissionCardNode(item: PermissionTimelineItem): HTMLDivElement {
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  const qs = Array.isArray(item.questions) ? item.questions : [];
  const opts = item.options || [];
  if (qs.length > 0) {
    div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${
      lucideSvg('helpCircle', 14)
    }${qs.length === 1 ? 'Question' : `Questions (${qs.length})`}</span></div>`;
    if (item.resolved) {
      div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>Answered: ${
        escapeHtml(item.resolved)
      }</span></div>`;
    } else {
      const form = document.createElement('form');
      form.className = 'rs-q-form';
      qs.forEach((q, qIdx) => form.appendChild(buildQuestionSection(q, `q_${qIdx}`, qIdx, true)));
      const row = document.createElement('div');
      row.className = 'rs-q-actions';
      const submitOpt: PermissionOption | null = opts.find((o) =>
        String(o.kind || '').includes('allow')
      ) ?? opts[0] ?? null;
      const cancelOpt: PermissionOption | null = opts.find((o) =>
        String(o.kind || '').includes('reject') || o.optionId === 'cancel'
      ) ??
        null;
      const cancelBtn = document.createElement('button');
      cancelBtn.type = 'button';
      cancelBtn.className = 'outline secondary rs-q-cancel';
      cancelBtn.textContent = (cancelOpt && cancelOpt.name) || 'Cancel';
      cancelBtn.onclick = () => appHooks.respondPermission(item, cancelOpt);
      const submitBtn = document.createElement('button');
      submitBtn.type = 'submit';
      submitBtn.className = 'rs-q-submit';
      submitBtn.innerHTML = `${lucideSvg('check', 14)}<span>${
        escapeHtml((submitOpt && submitOpt.name) || 'Submit')
      }</span>`;
      row.append(cancelBtn, submitBtn);
      form.appendChild(row);
      form.onsubmit = (ev: SubmitEvent) => {
        ev.preventDefault();
        const answers: Record<string, string> = {};
        qs.forEach((q, qIdx) => {
          const checked = collectQuestionValues(form, `q_${qIdx}`, qIdx);
          if (checked.length) {
            const lastVal = checked[checked.length - 1] ?? '';
            answers[String(qIdx)] = q.multiSelect ? checked.join(', ') : lastVal;
          }
        });
        appHooks.respondPermission(item, submitOpt, answers);
      };
      div.appendChild(form);
    }
  } else {
    div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${
      lucideSvg('shieldCheck', 14)
    }Permission Requested</span></div><div class="rs-mono" style="font-size:0.86rem;">${
      escapeHtml(item.title)
    }</div>`;
    if (item.resolved) {
      div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>Decision: ${
        escapeHtml(item.resolved)
      }</span></div>`;
    } else {
      const row = document.createElement('div');
      row.className = 'rs-q-actions';
      const hasReject = opts.some(
        (o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel',
      );
      if (!hasReject) {
        const deny = document.createElement('button');
        deny.type = 'button';
        deny.className = 'outline secondary rs-q-cancel';
        deny.textContent = 'Deny';
        deny.onclick = () => appHooks.respondPermission(item, null);
        row.appendChild(deny);
      }
      for (const opt of opts) {
        const b = document.createElement('button');
        const isReject = String(opt.kind || '').includes('reject') || opt.optionId === 'cancel';
        b.type = 'button';
        b.className = isReject ? 'outline secondary rs-q-cancel' : 'rs-q-submit';
        b.textContent = opt.name;
        b.onclick = () => appHooks.respondPermission(item, opt);
        row.appendChild(b);
      }
      div.appendChild(row);
    }
  }
  return div;
}

export function buildSingleTimelineNode(
  item: TimelineItem,
  idx: number,
  lastUserIdx: number,
  isTopLevel = true,
  groupHasTools = false,
  isStreaming = false,
  renderedBody?: string,
  telemetry: TurnTelemetryRecord | null = null,
): HTMLElement {
  if (item.type === 'user') {
    const div = document.createElement('div');
    div.className = 'rs-user-msg';
    const resolved = resolveUserDisplay(item.body || '', item.attachments);
    const hasMd = Boolean(resolved.text && hasComposerMarkdownSyntax(resolved.text));
    const textHtml = resolved.text
      ? (hasMd
        ? `<div class="rs-user-text rs-md">${renderMarkdown(resolved.text, false)}</div>`
        : `<div class="rs-user-text">${escapeHtml(resolved.text)}</div>`)
      : '';
    const attHtml = renderUserAttachmentsHtml(resolved.attachments);
    div.innerHTML = `<div class="rs-user-content">${textHtml}${attHtml}</div>`;
    if (hasMd) wireCopyCodeButtons(div);
    return div;
  }
  if (item.type === 'tool') {
    return buildToolNode(item, idx, lastUserIdx, isTopLevel);
  }
  if (item.type === 'divider') return buildDividerNode(item);
  if (item.type === 'shared_media') return buildSharedMediaNode(item);
  if (item.type === 'subagent') return appHooks.buildSubagentCardNode(item, idx);
  if (item.type === 'auth_required') return appHooks.buildAuthRequiredCardNode(item);
  if (item.type === 'elicitation') return appHooks.buildElicitationCardNode(item);
  if (item.type === 'permission') return buildPermissionCardNode(item);
  const div: AgentMessageElement = document.createElement('div');
  div.className = 'rs-agent-msg';
  patchAgentNode(
    div,
    item,
    idx,
    isTopLevel,
    groupHasTools,
    isStreaming,
    false,
    renderedBody,
    telemetry,
  );
  return div;
}

function buildSharedMediaNode(
  item: Extract<TimelineItem, { type: 'shared_media' }>,
): HTMLElement {
  const div = document.createElement('div');
  div.className = 'rs-shared-media';
  const target = resolveWorkspaceMediaFile(item.path, item.cwd);
  if (target) {
    div.innerHTML = renderWorkspaceMediaCardHtml(item.label || item.filename, target, false);
    hydrateWorkspaceMedia(div);
  }
  return div;
}

function buildToolNode(
  item: ToolTimelineItem,
  idx: number,
  lastUserIdx: number,
  isTopLevel: boolean,
): HTMLElement {
  const qState = getAskQuestionToolState(item, idx, lastUserIdx);
  const { qList } = qState;
  if (qList && qState.interactive) {
    return buildInteractiveAskQuestionCard(idx, qList);
  }
  const d: RedstartDetailsElement = document.createElement('details');
  d.className = 'rs-tool-card';
  patchToolDetailsNode(
    d,
    item,
    idx,
    qList,
    qState.answered,
    isTopLevel,
    qState.suppressedByElicitation,
  );
  return d;
}
