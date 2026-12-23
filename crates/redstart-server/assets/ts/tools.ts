/** Tool output formatting, well-known tool card rendering, and details patching. */
import { $, escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import { inferDiffSummary, renderDiffCountsHtml, renderGitFileIconHtml } from '@rs/git_visuals';
import { highlightDiffHtml } from '@rs/markdown';
import { appHooks, scheduleRenderTimeline, state } from '@rs/state';
import { formatCompactWebToolTitle, webItemDetailKey } from '@rs/tool_groups';
import { loadToolMediaPreview, resolveToolMediaTarget } from '@rs/tool_media';
import type { AskQuestionItem, AskQuestionOption, ToolTimelineItem } from '@rs/types';

export interface ChecklistStepInput {
  content?: string;
  title?: string;
  step?: string;
  description?: string;
  status?: string;
}

export interface ToolUiCardLike {
  cardType?: string;
  hideFromTimeline?: boolean;
  badge?: string;
  pills?: readonly string[];
  summary?: string;
  steps?: readonly ChecklistStepInput[];
  questions?: readonly AskQuestionItem[];
  mediaPaths?: readonly string[];
}

export interface RenderedToolDetail {
  badgeHtml: string;
  bodyHtml: string;
}

export interface RedstartDetailsElement extends HTMLDetailsElement {
  _rsIsTopLevel?: boolean;
  _rsExpectedOpen?: boolean;
  _rsToggleBound?: boolean;
  _rsMediaLoader?: () => void;
  _rsLoadedMediaKey?: string;
}

export interface RedstartHtmlContainer extends HTMLElement {
  _rsHtml?: string;
}

type MaybeStr = string | null | undefined;

const PILL_CARD_TYPES = new Set(['subagent', 'web_search', 'web_fetch', 'memory']);
const ASK_QUESTION_RE = /ask_question|ask_user_question|askuserquestion|request_user_input/;
const BOX_STYLE = 'padding:0.45rem 0.65rem;font-size:0.82rem;';
const MARK_BASE = 'display:inline-flex;align-items:center;flex-shrink:0;';

const monoBadge = (text: string, color = 'var(--rs-accent)'): string =>
  `<span class="rs-mono" style="font-size:0.72rem;color:${color};">${escapeHtml(text)}</span>`;

const renderPills = (items: readonly unknown[]): string =>
  items.filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`)
    .join(' ');

function pillCardBody(pillsHtml: string, contentHtml: string, gap = '0.3rem', wrap = true): string {
  const wrapCss = wrap ? 'flex-wrap:wrap;' : '';
  const row = pillsHtml
    ? `<div style="display:flex;gap:0.35rem;${wrapCss}">${pillsHtml}</div>`
    : '';
  return `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:${gap};font-size:0.82rem;">${row}${contentHtml}</div>`;
}

const cardRes = (bodyHtml: string, badgeHtml = ''): RenderedToolDetail => ({ badgeHtml, bodyHtml });

const planReadyCard = (text: unknown): RenderedToolDetail =>
  cardRes(
    `<div style="${BOX_STYLE}white-space:pre-wrap;">${escapeHtml(text)}</div>`,
    monoBadge('Plan ready'),
  );

function stepMarkHtml(st: string): string {
  const [attr, icon, sz]: [string, string, number] = st === 'done' || st === 'completed'
    ? [`style="color:var(--rs-ok-text);${MARK_BASE}margin-top:0.12rem;"`, 'check', 13]
    : st === 'in_progress'
    ? [`style="color:var(--rs-accent);${MARK_BASE}margin-top:0.12rem;"`, 'chevronRight', 13]
    : st === 'failed'
    ? [`style="color:var(--rs-err-text);${MARK_BASE}margin-top:0.12rem;"`, 'x', 13]
    : [`class="rs-muted" style="${MARK_BASE}margin-top:0.18rem;"`, 'circle', 11];
  return `<span ${attr}>${lucideSvg(icon, sz)}</span>`;
}

const summaryRowHtml = (icon: string, title: string, suffix: string): string =>
  `${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${
    escapeHtml(title)
  }</span>${suffix}`;

export function formatJsonAsKv(val: unknown, indent = 0): string {
  if (indent > 6) return String(val);
  const pad = '  '.repeat(indent);
  if (Array.isArray(val)) {
    if (!val.length) return `${pad}[]`;
    return val.slice(0, 24).map((item) => {
      if (!isRecord(item)) return `${pad}- ${item == null ? 'null' : String(item)}`;
      const entries = Object.entries(item);
      if (!entries.length) return `${pad}- {}`;
      return entries.map(([k, v], idx) => {
        const pfx = idx === 0 ? `${pad}- ` : `${pad}  `;
        return v !== null && typeof v === 'object'
          ? `${pfx}${k}:\n${formatJsonAsKv(v, indent + 2)}`
          : `${pfx}${k}: ${v == null ? 'null' : String(v)}`;
      }).join('\n');
    }).join('\n');
  }
  if (isRecord(val)) {
    const entries = Object.entries(val);
    if (!entries.length) return `${pad}{}`;
    return entries.map(([k, v]) => {
      if (v !== null && typeof v === 'object') {
        if (Array.isArray(v) && !v.length) return `${pad}${k}: []`;
        if (!Array.isArray(v) && !Object.keys(v).length) return `${pad}${k}: {}`;
        return `${pad}${k}:\n${formatJsonAsKv(v, indent + 1)}`;
      }
      const s = v == null ? 'null' : String(v);
      return s.includes('\n')
        ? `${pad}${k}:\n${s.split('\n').slice(0, 20).map((l) => `${pad}  ${l}`).join('\n')}`
        : `${pad}${k}: ${s}`;
    }).join('\n');
  }
  return String(val);
}

export function isAskQuestionTitle(title: MaybeStr): boolean {
  const low = String(title || '').trim().toLowerCase();
  return ASK_QUESTION_RE.test(low) || low === 'question' || low === 'run question';
}

export function parseAskQuestionTool(
  title: MaybeStr,
  rawObj: unknown,
  uiCard: ToolUiCardLike | null | undefined = null,
): AskQuestionItem[] | null {
  if (uiCard?.cardType === 'ask_question' && uiCard.questions?.length) {
    return uiCard.questions.slice();
  }
  const obj = isRecord(rawObj) ? rawObj : null;
  if (!obj || !Array.isArray(obj.questions) || !obj.questions.length) return null;
  const firstQ = obj.questions[0];
  if (!isAskQuestionTitle(title) && !(isRecord(firstQ) && firstQ.question)) return null;
  const out: AskQuestionItem[] = [];
  for (const q of obj.questions) {
    if (!isRecord(q) || typeof q.question !== 'string' || !q.question.trim()) continue;
    const options: AskQuestionOption[] = [];
    for (const o of Array.isArray(q.options) ? q.options : []) {
      if (typeof o === 'string' && o) options.push({ label: o, description: '' });
      else if (isRecord(o) && (o.label || o.name)) {
        options.push({
          label: String(o.label || o.name || ''),
          description: String(o.description || ''),
        });
      }
    }
    out.push({
      question: q.question.trim(),
      header: q.header ? String(q.header) : '',
      multiSelect: Boolean(q.is_multi_select || q.multiSelect || q.multi_select || q.multiple),
      options,
    });
  }
  return out.length ? out : null;
}

export function renderChecklistStepsHtml(steps: readonly ChecklistStepInput[]): RenderedToolDetail {
  const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
  const rows = steps.map((s) => {
    const st = String(s.status || 'pending').toLowerCase();
    const label = escapeHtml(s.content || s.title || s.step || s.description);
    return `<div style="display:flex;gap:0.45rem;align-items:flex-start;padding:0.12rem 0;">${
      stepMarkHtml(st)
    }<span>${label}</span></div>`;
  }).join('');
  const color = done === steps.length ? 'var(--rs-ok-text)' : 'var(--rs-accent)';
  return {
    badgeHtml: monoBadge(`${done}/${steps.length}`, color),
    bodyHtml: `<div style="${BOX_STYLE}">${rows}</div>`,
  };
}

function toChecklistStep(raw: unknown): ChecklistStepInput | null {
  if (!isRecord(raw)) return null;
  const text = raw.content || raw.title || raw.step || raw.description;
  if (!text) return null;
  return { content: String(text), status: typeof raw.status === 'string' ? raw.status : undefined };
}

export function renderToolDetailHtml(detail: MaybeStr): string {
  const src = String(detail || '');
  if (/^\s*(?:--- |diff --git )/.test(src)) return `<pre>${highlightDiffHtml(detail)}</pre>`;
  const htmlLines = src.split('\n').map((line) => {
    const ln = /^(\s*\d+:\s?)(.*)$/.exec(line);
    if (ln) return `<span class="hl-cmt">${escapeHtml(ln[1])}</span>${escapeHtml(ln[2])}`;
    const kv = /^(\s*(?:-\s+)?[A-Za-z0-9_.-]+)(:)(\s.*)?$/.exec(line);
    if (kv) {
      const rest = escapeHtml(kv[3] || '');
      return `<span class="hl-kw">${escapeHtml(kv[1])}</span><span>${
        escapeHtml(kv[2])
      }</span>${rest}`;
    }
    return escapeHtml(line);
  });
  return `<pre>${htmlLines.join('\n')}</pre>`;
}

export function renderWellKnownOrDetail(
  title: MaybeStr,
  detail: MaybeStr,
  rawObj: unknown,
  uiCard: ToolUiCardLike | null | undefined = null,
): RenderedToolDetail {
  if (uiCard && typeof uiCard === 'object') {
    if (uiCard.cardType === 'checklist' && uiCard.steps?.length) {
      return renderChecklistStepsHtml(uiCard.steps);
    }
    if (uiCard.cardType === 'plan_approval' && uiCard.summary) return planReadyCard(uiCard.summary);
    if (uiCard.cardType && PILL_CARD_TYPES.has(uiCard.cardType)) {
      const body = uiCard.summary
        ? `<div style="white-space:pre-wrap;">${escapeHtml(uiCard.summary)}</div>`
        : '';
      return {
        badgeHtml: uiCard.badge ? monoBadge(uiCard.badge) : '',
        bodyHtml: pillCardBody(renderPills(uiCard.pills || []), body),
      };
    }
  }
  const low = String(title || '').toLowerCase();
  const obj = isRecord(rawObj) ? rawObj : null;
  if (obj) {
    const rawSteps = [obj.steps, obj.todos, obj.plan].find(Array.isArray);
    if (rawSteps) {
      const steps = rawSteps.map(toChecklistStep).filter((s): s is ChecklistStepInput =>
        s !== null
      );
      if (steps.length) return renderChecklistStepsHtml(steps);
    }
    if (/invoke_subagent|subagent|^run (?:agent|task)$/.test(low)) {
      const role = obj.Role || obj.role || obj.description || '';
      const kind = obj.TypeName || obj.typeName || obj.subagent_type || '';
      const prompt = obj.Prompt || obj.prompt || '';
      if (role || kind || prompt) {
        const body = prompt
          ? `<div class="rs-muted" style="white-space:pre-wrap;">${escapeHtml(prompt)}</div>`
          : '';
        return {
          badgeHtml: role ? monoBadge(String(role).slice(0, 22)) : '',
          bodyHtml: pillCardBody(renderPills([role, kind]), body, '0.35rem'),
        };
      }
    }
    if (/search_web|web_search|websearch/.test(low) && obj.query) {
      const pills = renderPills(['Web search', obj.domain ? `site:${String(obj.domain)}` : '']);
      return cardRes(pillCardBody(pills, `<div>${escapeHtml(obj.query)}</div>`, '0.3rem', false));
    }
    if (/web_fetch|webfetch|fetch_url/.test(low) && (obj.url || obj.prompt)) {
      const pills = renderPills(['Web fetch', obj.url ? String(obj.url).slice(0, 48) : '']);
      return cardRes(pillCardBody(pills, `<div>${escapeHtml(obj.prompt || obj.url)}</div>`));
    }
    if (low.includes('save_memory') && (obj.fact || obj.memory || obj.content)) {
      const val = escapeHtml(obj.fact || obj.memory || obj.content);
      return cardRes(pillCardBody('', `<div>${renderPills(['Memory'])}</div><div>${val}</div>`));
    }
    if (/exitplanmode|exit_plan_mode/.test(low) && (obj.plan || obj.summary)) {
      return planReadyCard(obj.plan || obj.summary);
    }
  }
  return cardRes(detail ? renderToolDetailHtml(detail) : '');
}

const prefixLines = (val: unknown, sign: string): string[] =>
  val ? String(val).split('\n').slice(0, 20).map((l) => `${sign}${l}`) : [];

export function formatToolOutput(raw: unknown): string {
  if (raw == null) return '';
  if (typeof raw === 'string') {
    const t = raw.trim();
    if (t.startsWith('{') || t.startsWith('[')) {
      try {
        const parsed: unknown = JSON.parse(t);
        if (parsed !== null && typeof parsed === 'object') return formatJsonAsKv(parsed);
      } catch { /* keep raw string */ }
    }
    return raw;
  }
  if (Array.isArray(raw)) {
    if (!raw.length) return '';
    const diffs = raw
      .filter((c): c is Record<string, unknown> => isRecord(c) && c.type === 'diff')
      .map((c) => {
        const p = c.path ? String(c.path) : 'file';
        return [
          `--- ${p}`,
          `+++ ${p}`,
          ...prefixLines(c.oldText, '-'),
          ...prefixLines(c.newText, '+'),
        ].join('\n');
      });
    if (diffs.length) return diffs.join('\n');
    const texts = raw.map((c) =>
      typeof c === 'string'
        ? c
        : (isRecord(c) ? (c.text || (isRecord(c.content) ? c.content.text : '')) : '')
    ).filter(Boolean).map(String);
    return texts.length ? formatToolOutput(texts.join('\n')) : formatJsonAsKv(raw);
  }
  if (isRecord(raw)) {
    if (!Object.keys(raw).length) return '';
    if (typeof raw.output === 'string') return formatToolOutput(raw.output);
    if (typeof raw.stdout === 'string' || typeof raw.stderr === 'string') {
      return [raw.stdout, raw.stderr].filter((s): s is string =>
        typeof s === 'string' && s.length > 0
      ).join('\n');
    }
    return typeof raw.text === 'string' ? formatToolOutput(raw.text) : formatJsonAsKv(raw);
  }
  return String(raw);
}

export function extractToolDetail(u: unknown): string {
  if (!isRecord(u)) return '';
  for (const cand of [u.content, u.rawOutput, u.rawInput]) {
    const out = formatToolOutput(cand);
    if (out && out.trim()) return out;
  }
  return '';
}

export function bindDetailsToggle(
  detailsEl: RedstartDetailsElement,
  key: string,
  isTopLevel: boolean,
  onOpenOnce?: () => void,
): void {
  const shouldOpen = state.expandedDetails.has(key);
  detailsEl._rsIsTopLevel = Boolean(isTopLevel);
  detailsEl._rsExpectedOpen = shouldOpen;
  detailsEl.open = shouldOpen;
  if (shouldOpen) onOpenOnce?.();
  detailsEl.addEventListener('toggle', () => {
    if (detailsEl._rsExpectedOpen !== undefined && detailsEl.open === detailsEl._rsExpectedOpen) {
      detailsEl._rsExpectedOpen = undefined;
      if (detailsEl.open) onOpenOnce?.();
      return;
    }
    detailsEl._rsExpectedOpen = undefined;
    if (detailsEl.open) {
      state.expandedDetails.add(key);
      if (detailsEl._rsIsTopLevel) state.expandedTopLevelDetails.add(key);
      onOpenOnce?.();
      const tl = $('rs-timeline');
      if (state.isGenerating || (tl && tl.scrollHeight - tl.scrollTop - tl.clientHeight > 48)) {
        state.isPinnedToBottom = false;
        appHooks.updateJumpLatestBtn();
      }
    } else {
      state.expandedDetails.delete(key);
      if (detailsEl._rsIsTopLevel && state.expandedTopLevelDetails.delete(key)) {
        scheduleRenderTimeline();
      }
    }
  });
}

function toolStatusChrome(status: string | undefined, qAnswered: boolean): [string, string] {
  const norm = String(status || 'in_progress').toLowerCase();
  const done = norm === 'completed' || Boolean(qAnswered);
  const failed = norm === 'failed' || norm === 'error';
  const cancelled = norm === 'cancelled' || norm === 'canceled';
  const icon = done
    ? `<span style="color:var(--rs-ok-text)">${lucideSvg('checkCircle', 14)}</span>`
    : failed
    ? `<span style="color:var(--rs-err-text)">${lucideSvg('x', 14)}</span>`
    : cancelled
    ? `<span class="rs-muted">${lucideSvg('x', 14)}</span>`
    : `<span style="color:var(--rs-accent)">${lucideSvg('chevronRight', 14)}</span>`;
  const pill = cancelled
    ? '<span class="rs-mono rs-muted" style="font-size:0.7rem;">Cancelled</span>'
    : (failed
      ? '<span class="rs-mono" style="font-size:0.7rem;color:var(--rs-err-text);">Failed</span>'
      : '');
  return [icon, pill];
}

function ensureDirectChild(
  parent: HTMLElement,
  selector: string,
  tag: string,
  init: (el: HTMLElement) => void,
): RedstartHtmlContainer {
  const existing = parent.querySelector<RedstartHtmlContainer>(selector);
  if (existing) return existing;
  const created = document.createElement(tag);
  init(created);
  parent.appendChild(created);
  return created;
}

export function patchToolDetailsNode(
  d: RedstartDetailsElement,
  item: ToolTimelineItem,
  idx: number,
  qList: readonly AskQuestionItem[] | null | undefined,
  qAnswered: boolean,
  isTopLevel: boolean,
  qSuppressed = false,
): void {
  const detailKey = webItemDetailKey(item, idx) ?? `tool:${item.toolCallId || idx}`;
  const [icon, statusPill] = toolStatusChrome(item.status, qAnswered);
  const mediaTarget = resolveToolMediaTarget(item.title, item.kind, item.detail, state.cwd);
  const sum = ensureDirectChild(d, ':scope > summary', 'summary', (el) => {
    el.style.cssText = 'display:flex;align-items:center;gap:0.4rem;';
  });
  d._rsIsTopLevel = Boolean(isTopLevel);
  const ensureToggleBound = (): void => {
    if (d._rsToggleBound) return;
    d._rsToggleBound = true;
    bindDetailsToggle(d, detailKey, isTopLevel, () => d._rsMediaLoader?.());
  };
  if (mediaTarget) {
    d.querySelector(':scope > .rs-tool-body')?.remove();
    sum.title = item.title || '';
    const mediaSuffix = `${statusPill}${monoBadge(mediaTarget.badgeLabel)}`;
    sum.innerHTML = summaryRowHtml(icon, `File ${mediaTarget.fileName}`, mediaSuffix);
    const slot = ensureDirectChild(d, ':scope > .rs-tool-media-slot', 'div', (el) => {
      el.className = 'rs-tool-media-slot';
      el.style.cssText = BOX_STYLE;
      el.innerHTML = '<span class="rs-muted">Expand to load preview…</span>';
    });
    const targetKey = `${mediaTarget.fetchCwd}/${mediaTarget.fetchPath}`;
    d._rsMediaLoader = () => {
      if (d._rsLoadedMediaKey === targetKey) return;
      d._rsLoadedMediaKey = targetKey;
      void loadToolMediaPreview(slot, mediaTarget, item.detail || '');
    };
    const wasBound = Boolean(d._rsToggleBound);
    ensureToggleBound();
    if (wasBound && d.open && d._rsLoadedMediaKey !== targetKey) d._rsMediaLoader();
    return;
  }
  d.querySelector(':scope > .rs-tool-media-slot')?.remove();
  delete d._rsMediaLoader;
  delete d._rsLoadedMediaKey;
  const bodyWrap = ensureDirectChild(d, ':scope > .rs-tool-body', 'div', (el) => {
    el.className = 'rs-tool-body';
  });
  if (qList) {
    const badge = qAnswered
      ? monoBadge('Answered', 'var(--rs-ok-text)')
      : (qSuppressed ? monoBadge('Waiting') : '');
    const summaryTitle = qList[0]?.question || item.title;
    sum.title = summaryTitle || '';
    sum.innerHTML = summaryRowHtml(icon, summaryTitle, badge);
    const qHtml = qList.map((q) => {
      const opts = (q.options || []).map((o) =>
        `<div class="rs-muted">• ${escapeHtml(o.label)}</div>`
      ).join('');
      return `<div><strong>${escapeHtml(q.question)}</strong></div>${opts}`;
    }).join('');
    bodyWrap.innerHTML = `<div style="${BOX_STYLE}">${qHtml}</div>`;
  } else {
    const { badgeHtml, bodyHtml } = renderWellKnownOrDetail(
      item.title,
      item.detail,
      item.rawObj,
      item.uiCard,
    );
    const diffSummary = badgeHtml ? null : inferDiffSummary(item.detail);
    const diffBadge = diffSummary
      ? `<span class="rs-tool-diff-badge">${renderGitFileIconHtml(diffSummary.status, 13)}${
        renderDiffCountsHtml(diffSummary.added, diffSummary.removed)
      }</span>`
      : badgeHtml;
    sum.title = item.title || '';
    const titleText = formatCompactWebToolTitle(item.title);
    sum.innerHTML = summaryRowHtml(icon, titleText, `${statusPill}${diffBadge}`);
    if (bodyWrap._rsHtml !== bodyHtml) {
      bodyWrap._rsHtml = bodyHtml;
      bodyWrap.innerHTML = bodyHtml;
    }
  }
  ensureToggleBound();
}
