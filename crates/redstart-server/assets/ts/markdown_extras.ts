/** Pure Markdown extensions: inline LaTeX math, GitHub callouts, and nested/task lists. */
import { escapeHtml, lucideSvg } from '@rs/dom';

export const MAX_LIST_DEPTH = 8;

export type InlineMdRenderer = (src: string) => string;

export type CalloutKind = 'note' | 'tip' | 'important' | 'warning' | 'caution';

export interface CalloutMeta {
  readonly label: string;
  readonly icon: string;
}

export type ListKind = 'ul' | 'ol' | 'task';

export interface ParsedListItem {
  indent: number;
  kind: ListKind;
  checked: boolean;
  text: string;
  start: number;
}

export interface CollectedListResult {
  html: string;
  nextIdx: number;
}

interface LatexGroup {
  text: string;
  next: number;
}

let defaultInlineRenderer: InlineMdRenderer = escapeHtml;

export function setDefaultInlineMdRenderer(renderer: InlineMdRenderer): void {
  defaultInlineRenderer = renderer;
}

const LATEX_SYMBOLS: ReadonlyMap<string, string> = new Map(
  Object.entries({
    alpha: 'α',
    beta: 'β',
    gamma: 'γ',
    delta: 'δ',
    epsilon: 'ε',
    varepsilon: 'ε',
    zeta: 'ζ',
    eta: 'η',
    theta: 'θ',
    vartheta: 'ϑ',
    iota: 'ι',
    kappa: 'κ',
    lambda: 'λ',
    mu: 'μ',
    nu: 'ν',
    xi: 'ξ',
    pi: 'π',
    rho: 'ρ',
    sigma: 'σ',
    tau: 'τ',
    upsilon: 'υ',
    phi: 'φ',
    varphi: 'φ',
    chi: 'χ',
    psi: 'ψ',
    omega: 'ω',
    Gamma: 'Γ',
    Delta: 'Δ',
    Theta: 'Θ',
    Lambda: 'Λ',
    Xi: 'Ξ',
    Pi: 'Π',
    Sigma: 'Σ',
    Phi: 'Φ',
    Psi: 'Ψ',
    Omega: 'Ω',
    infty: '∞',
    pm: '±',
    mp: '∓',
    times: '×',
    cdot: '·',
    div: '÷',
    le: '≤',
    leq: '≤',
    ge: '≥',
    geq: '≥',
    ne: '≠',
    neq: '≠',
    approx: '≈',
    equiv: '≡',
    sim: '∼',
    propto: '∝',
    in: '∈',
    notin: '∉',
    subset: '⊂',
    subseteq: '⊆',
    supset: '⊃',
    supseteq: '⊇',
    cup: '∪',
    cap: '∩',
    emptyset: '∅',
    to: '→',
    rightarrow: '→',
    leftarrow: '←',
    leftrightarrow: '↔',
    Rightarrow: '⇒',
    Leftarrow: '⇐',
    Leftrightarrow: '⇔',
    mapsto: '↦',
    forall: '∀',
    exists: '∃',
    partial: '∂',
    nabla: '∇',
    sum: '∑',
    prod: '∏',
    int: '∫',
    otimes: '⊗',
    oplus: '⊕',
    dots: '…',
    ldots: '…',
    cdots: '⋯',
    neg: '¬',
    land: '∧',
    lor: '∨',
    langle: '⟨',
    rangle: '⟩',
    lceil: '⌈',
    rceil: '⌉',
    lfloor: '⌊',
    rfloor: '⌋',
  }),
);

const LATEX_BB: ReadonlyMap<string, string> = new Map(
  Object.entries({
    R: 'ℝ',
    N: 'ℕ',
    Z: 'ℤ',
    Q: 'ℚ',
    C: 'ℂ',
    E: '𝔼',
    P: 'ℙ',
  }),
);

function isAsciiLetter(ch: string | undefined): boolean {
  return ch !== undefined && /[A-Za-z]/.test(ch);
}

function readLatexGroup(str: string, startIdx: number): LatexGroup {
  let idx = startIdx;
  while (idx < str.length && str[idx] === ' ') idx++;
  if (idx >= str.length) return { text: '', next: idx };
  if (str[idx] !== '{') {
    if (str[idx] === '\\') {
      let j = idx + 1;
      while (j < str.length && isAsciiLetter(str[j])) j++;
      if (j === idx + 1 && j < str.length) j++;
      return { text: str.slice(idx, j), next: j };
    }
    return { text: str[idx] ?? '', next: idx + 1 };
  }
  let depth = 0;
  let j = idx;
  while (j < str.length) {
    if (str[j] === '\\' && j + 1 < str.length) {
      j += 2;
      continue;
    }
    if (str[j] === '{') depth++;
    else if (str[j] === '}') {
      depth--;
      if (depth === 0) return { text: str.slice(idx + 1, j), next: j + 1 };
    }
    j++;
  }
  return { text: str.slice(idx + 1), next: str.length };
}

function formatLatexInner(src: string, depth = 0): string {
  if (depth > 8) return escapeHtml(src);
  let out = '';
  let i = 0;
  let noCloseBracket = false;
  const n = src.length;
  while (i < n) {
    const ch = src[i] ?? '';
    if (ch === '\\') {
      let j = i + 1;
      while (j < n && isAsciiLetter(src[j])) j++;
      if (j === i + 1) {
        const esc = src[j] ?? '';
        out += esc === ',' || esc === ';' || esc === ':' ? '&thinsp;' : escapeHtml(esc);
        i = j + 1;
        continue;
      }
      const cmd = src.slice(i + 1, j);
      i = j;
      if (cmd === 'left' || cmd === 'right') continue;
      if (cmd === 'quad') {
        out += '&emsp;';
        continue;
      }
      if (cmd === 'qquad') {
        out += '&emsp;&emsp;';
        continue;
      }
      if (cmd === 'frac' || cmd === 'dfrac' || cmd === 'tfrac') {
        const num = readLatexGroup(src, i);
        const den = readLatexGroup(src, num.next);
        i = den.next;
        out += `<span class="rs-math-frac"><span class="rs-math-num">${
          formatLatexInner(num.text, depth + 1)
        }</span><span class="rs-math-den">${formatLatexInner(den.text, depth + 1)}</span></span>`;
        continue;
      }
      if (cmd === 'sqrt') {
        if (src[i] === '[' && !noCloseBracket) {
          const endB = src.indexOf(']', i + 1);
          if (endB !== -1) i = endB + 1;
          else noCloseBracket = true;
        }
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += `<span class="rs-math-sqrt-wrap">√<span class="rs-math-sqrt">${
          formatLatexInner(arg.text, depth + 1)
        }</span></span>`;
        continue;
      }
      if (cmd === 'mathbb') {
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += Array.from(arg.text)
          .map((c) => LATEX_BB.get(c) ?? escapeHtml(c))
          .join('');
        continue;
      }
      if (cmd === 'text' || cmd === 'mathrm' || cmd === 'operatorname') {
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += `<span class="rs-math-rm">${escapeHtml(arg.text)}</span>`;
        continue;
      }
      if (cmd === 'mathbf' || cmd === 'boldsymbol') {
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += `<strong>${formatLatexInner(arg.text, depth + 1)}</strong>`;
        continue;
      }
      const sym = LATEX_SYMBOLS.get(cmd);
      if (sym !== undefined) {
        out += escapeHtml(sym);
      } else {
        out += `<span class="rs-math-rm">${escapeHtml(cmd)}</span>`;
      }
      continue;
    }
    if (ch === '^' || ch === '_') {
      const arg = readLatexGroup(src, i + 1);
      i = arg.next;
      const tag = ch === '^' ? 'sup' : 'sub';
      out += `<${tag}>${formatLatexInner(arg.text, depth + 1)}</${tag}>`;
      continue;
    }
    if (ch === '{' || ch === '}') {
      i++;
      continue;
    }
    if (ch === '-') {
      out += '−';
      i++;
      continue;
    }
    out += escapeHtml(ch);
    i++;
  }
  return out;
}

export function renderInlineLatexHtml(src: unknown): string {
  return `<span class="rs-math-inline">${formatLatexInner(String(src ?? '').trim(), 0)}</span>`;
}

export const CALLOUT_META: Readonly<Record<CalloutKind, CalloutMeta>> = {
  note: { label: 'Note', icon: 'info' },
  tip: { label: 'Tip', icon: 'lightbulb' },
  important: { label: 'Important', icon: 'alertCircle' },
  warning: { label: 'Warning', icon: 'alertTriangle' },
  caution: { label: 'Caution', icon: 'flame' },
};

function isCalloutKind(key: string): key is CalloutKind {
  return Object.prototype.hasOwnProperty.call(CALLOUT_META, key);
}

export function renderCalloutHtml(
  rawKind: unknown,
  bodyLines: readonly string[],
  renderInline: InlineMdRenderer = defaultInlineRenderer,
): string {
  const rawKey = String(rawKind || 'note').toLowerCase();
  const safeKey: CalloutKind = isCalloutKind(rawKey) ? rawKey : 'note';
  const meta = CALLOUT_META[safeKey];
  const icon = lucideSvg(meta.icon, 15);
  const bodyHtml = bodyLines.map((l) => renderInline(l)).join('<br>');
  return `<div class="rs-callout rs-callout-${safeKey}">` +
    `<div class="rs-callout-title">${icon}<span>${meta.label}</span></div>` +
    (bodyHtml ? `<div class="rs-callout-body">${bodyHtml}</div>` : '') +
    `</div>`;
}

export function measureIndent(line: string): number {
  let n = 0;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === ' ') n += 1;
    else if (line[i] === '\t') n += 2;
    else break;
  }
  return n;
}

export function parseListLine(line: string): ParsedListItem | null {
  const indent = measureIndent(line);
  const rest = line.slice(line.search(/\S|$/)).trimEnd();
  const taskM = rest.match(/^[-*+]\s+\[([ xX])\]\s+(.*)$/);
  if (taskM) {
    return {
      indent,
      kind: 'task',
      checked: (taskM[1] ?? '').toLowerCase() === 'x',
      text: taskM[2] ?? '',
      start: 1,
    };
  }
  const ulM = rest.match(/^[-*+]\s+(.*)$/);
  if (ulM) {
    return { indent, kind: 'ul', checked: false, text: ulM[1] ?? '', start: 1 };
  }
  const olM = rest.match(/^(\d+)\.\s+(.*)$/);
  if (olM) {
    return {
      indent,
      kind: 'ol',
      checked: false,
      text: olM[2] ?? '',
      start: parseInt(olM[1] ?? '1', 10) || 1,
    };
  }
  return null;
}

export function renderListItemsTree(
  items: readonly ParsedListItem[],
  renderInline: InlineMdRenderer = defaultInlineRenderer,
): string {
  if (!items.length) return '';
  let idx = 0;
  function buildLevel(baseIndent: number, kind: ListKind, depth: number): string {
    const firstItem = items[idx];
    if (!firstItem) return '';
    const firstStart = firstItem.start;
    const tag = kind === 'ol' ? 'ol' : 'ul';
    const attrs = kind === 'task'
      ? ' class="rs-tasks"'
      : (kind === 'ol' && firstStart !== 1 ? ` start="${firstStart}"` : '');
    let out = `<${tag}${attrs}>`;
    while (idx < items.length) {
      const it = items[idx];
      if (!it) break;
      if (it.indent < baseIndent) break;
      if (it.indent === baseIndent && it.kind !== kind) break;
      if (it.indent > baseIndent && depth < MAX_LIST_DEPTH) {
        out += buildLevel(it.indent, it.kind, depth + 1);
        continue;
      }
      idx++;
      const inlineHtml = renderInline(it.text);
      let liInner = it.kind === 'task'
        ? `<input type="checkbox" disabled ${
          it.checked ? 'checked' : ''
        }><span class="rs-task-text">${it.checked ? `<del>${inlineHtml}</del>` : inlineHtml}</span>`
        : inlineHtml;
      while (idx < items.length && depth < MAX_LIST_DEPTH) {
        const nextIt = items[idx];
        if (!nextIt || nextIt.indent <= baseIndent) break;
        liInner += buildLevel(nextIt.indent, nextIt.kind, depth + 1);
      }
      out += `<li>${liInner}</li>`;
    }
    out += `</${tag}>`;
    return out;
  }
  let html = '';
  while (idx < items.length) {
    const it = items[idx];
    if (!it) break;
    html += buildLevel(it.indent, it.kind, 0);
  }
  return html;
}

export function collectAndRenderList(
  lines: readonly string[],
  startIdx: number,
  renderInline: InlineMdRenderer = defaultInlineRenderer,
): CollectedListResult | null {
  const startLine = lines[startIdx];
  if (startLine === undefined) return null;
  const first = parseListLine(startLine);
  if (!first) return null;
  const items: ParsedListItem[] = [first];
  let i = startIdx + 1;
  while (i < lines.length) {
    const curLine = lines[i] ?? '';
    const parsed = parseListLine(curLine);
    if (parsed) {
      items.push(parsed);
      i++;
      continue;
    }
    if (!curLine.trim() && i + 1 < lines.length) {
      const nextParsed = parseListLine(lines[i + 1] ?? '');
      if (nextParsed && (nextParsed.indent > first.indent || nextParsed.kind === first.kind)) {
        i++;
        continue;
      }
    }
    break;
  }
  return { html: renderListItemsTree(items, renderInline), nextIdx: i };
}

export { safeAutoLinkHttpUrl, splitBareUrlCandidate } from '@rs/markdown_links';
