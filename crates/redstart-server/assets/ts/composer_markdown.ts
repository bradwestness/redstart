/** Composer Markdown live highlighting, formatting shortcuts, smart wrap, and preview (Web UI). */
import { escapeHtml, lucideSvg } from '@rs/dom';
import { renderMarkdown, wireCopyCodeButtons } from '@rs/markdown';

export type MarkdownFormatAction = 'bold' | 'italic' | 'code' | 'codeblock' | 'strike' | 'quote';

export interface FormatEditResult {
  value: string;
  selectionStart: number;
  selectionEnd: number;
}

const SMART_WRAP_KEYS = new Set(['`', '*', '_', '~']);
const MD_SYNTAX_RE =
  /```|~~~|`[^`\n]+`|\*\*[^*\n]+\*\*|__[^_\n]+__|~~[^~\n]+~~|(?:^|[\s(])\*[^*\s\n][^*\n]*\*|(?:^|[\s(])_[^_\s\n][^_\n]*_|^\s{0,3}>\s+\S|^\s{0,3}#{1,6}\s+\S|^\s{0,3}[-*+]\s+\S|^\s{0,3}\d+\.\s+\S/m;

export function hasComposerMarkdownSyntax(text: string): boolean {
  if (!text) return false;
  return MD_SYNTAX_RE.test(text);
}

const INLINE_DELIMS: ReadonlyArray<{ delim: string; cls: string }> = [
  { delim: '***', cls: 'rs-cm-bold rs-cm-italic' },
  { delim: '**', cls: 'rs-cm-bold' },
  { delim: '__', cls: 'rs-cm-bold' },
  { delim: '~~', cls: 'rs-cm-strike' },
  { delim: '*', cls: 'rs-cm-italic' },
  { delim: '_', cls: 'rs-cm-italic' },
];

function isWordChar(ch: string | undefined): boolean {
  return Boolean(ch && /[A-Za-z0-9]/.test(ch));
}

function highlightInlineLine(line: string): string {
  let out = '';
  let i = 0;
  if (/^\s{0,3}>\s?/.test(line)) {
    const m = line.match(/^(\s{0,3}>)(\s?)(.*)$/);
    if (m) {
      return `<span class="rs-cm-delim">${escapeHtml(m[1] ?? '>')}</span>${
        escapeHtml(m[2] ?? '')
      }` +
        `<span class="rs-cm-quote">${highlightInlineLine(m[3] ?? '')}</span>`;
    }
  }
  while (i < line.length) {
    if (line[i] === '\\' && i + 1 < line.length) {
      out += escapeHtml(line.slice(i, i + 2));
      i += 2;
      continue;
    }
    if (line[i] === '`') {
      const dbl = line.startsWith('``', i);
      const tick = dbl ? '``' : '`';
      const close = line.indexOf(tick, i + tick.length);
      if (close > i + tick.length) {
        const inner = line.slice(i + tick.length, close);
        out += `<span class="rs-cm-code"><span class="rs-cm-delim">${tick}</span>` +
          `${escapeHtml(inner)}<span class="rs-cm-delim">${tick}</span></span>`;
        i = close + tick.length;
        continue;
      }
    }
    let matched = false;
    for (const rule of INLINE_DELIMS) {
      const { delim, cls } = rule;
      if (!line.startsWith(delim, i)) continue;
      if ((delim === '_' || delim === '__') && isWordChar(line[i - 1])) continue;
      const afterOpen = i + delim.length;
      if (afterOpen >= line.length || /\s/.test(line[afterOpen] ?? '')) continue;
      const close = line.indexOf(delim, afterOpen);
      if (close <= afterOpen) continue;
      if (/\s/.test(line[close - 1] ?? '')) continue;
      if ((delim === '_' || delim === '__') && isWordChar(line[close + delim.length])) continue;
      const inner = line.slice(afterOpen, close);
      out += `<span class="${cls}"><span class="rs-cm-delim">${escapeHtml(delim)}</span>` +
        `${escapeHtml(inner)}<span class="rs-cm-delim">${escapeHtml(delim)}</span></span>`;
      i = close + delim.length;
      matched = true;
      break;
    }
    if (!matched) {
      out += escapeHtml(line[i] ?? '');
      i += 1;
    }
  }
  return out;
}

/**
 * Produces zero-width-drift highlighted HTML for the textarea backdrop.
 * Every visible character preserves its exact glyph advance width so caret alignment never drifts.
 */
export function highlightComposerMarkdownHtml(text: string): string {
  if (!text) return '';
  const lines = text.split('\n');
  const out: string[] = [];
  let inFence = false;
  let fenceToken = '';

  for (const line of lines) {
    const trimmed = line.trimStart();
    if (!inFence && (trimmed.startsWith('```') || trimmed.startsWith('~~~'))) {
      inFence = true;
      fenceToken = trimmed.startsWith('```') ? '```' : '~~~';
      out.push(`<span class="rs-cm-fence-marker">${escapeHtml(line)}</span>`);
      continue;
    }
    if (inFence) {
      if (trimmed.startsWith(fenceToken)) {
        inFence = false;
        fenceToken = '';
        out.push(`<span class="rs-cm-fence-marker">${escapeHtml(line)}</span>`);
      } else {
        out.push(`<span class="rs-cm-fence">${escapeHtml(line)}</span>`);
      }
      continue;
    }
    out.push(highlightInlineLine(line));
  }
  return `${out.join('\n')}${text.endsWith('\n') ? ' ' : ''}`;
}

function wrapInline(
  value: string,
  start: number,
  end: number,
  delim: string,
): FormatEditResult {
  const dLen = delim.length;
  const selected = value.slice(start, end);
  // Toggle unwrap if delimiters surround the selection (either outside or inside).
  if (
    start >= dLen &&
    value.slice(start - dLen, start) === delim &&
    value.slice(end, end + dLen) === delim
  ) {
    return {
      value: value.slice(0, start - dLen) + selected + value.slice(end + dLen),
      selectionStart: start - dLen,
      selectionEnd: end - dLen,
    };
  }
  if (selected.length >= dLen * 2 && selected.startsWith(delim) && selected.endsWith(delim)) {
    const inner = selected.slice(dLen, selected.length - dLen);
    return {
      value: value.slice(0, start) + inner + value.slice(end),
      selectionStart: start,
      selectionEnd: start + inner.length,
    };
  }
  return {
    value: value.slice(0, start) + delim + selected + delim + value.slice(end),
    selectionStart: start + dLen,
    selectionEnd: end + dLen,
  };
}

export function applyMarkdownFormat(
  value: string,
  selStart: number,
  selEnd: number,
  action: MarkdownFormatAction,
): FormatEditResult {
  const start = Math.max(0, Math.min(selStart, value.length));
  const end = Math.max(start, Math.min(selEnd, value.length));
  switch (action) {
    case 'bold':
      return wrapInline(value, start, end, '**');
    case 'italic':
      return wrapInline(value, start, end, '*');
    case 'code':
      return wrapInline(value, start, end, '`');
    case 'strike':
      return wrapInline(value, start, end, '~~');
    case 'codeblock': {
      const selected = value.slice(start, end);
      const needsLeadNl = start > 0 && value[start - 1] !== '\n';
      const needsTrailNl = end < value.length && value[end] !== '\n';
      const prefix = `${needsLeadNl ? '\n' : ''}\`\`\`\n`;
      const suffix = `\n\`\`\`${needsTrailNl ? '\n' : ''}`;
      return {
        value: value.slice(0, start) + prefix + selected + suffix + value.slice(end),
        selectionStart: start + prefix.length,
        selectionEnd: start + prefix.length + selected.length,
      };
    }
    case 'quote': {
      const lineStart = value.lastIndexOf('\n', Math.max(0, start - 1)) + 1;
      const lineEndRaw = value.indexOf('\n', end);
      const lineEnd = lineEndRaw < 0 ? value.length : lineEndRaw;
      const block = value.slice(lineStart, lineEnd);
      const lines = block.split('\n');
      const allQuoted = lines.every((l) => /^\s*>\s?/.test(l));
      const nextBlock = lines
        .map((l) => (allQuoted ? l.replace(/^(\s*)>\s?/, '$1') : `> ${l}`))
        .join('\n');
      return {
        value: value.slice(0, lineStart) + nextBlock + value.slice(lineEnd),
        selectionStart: lineStart,
        selectionEnd: lineStart + nextBlock.length,
      };
    }
  }
}

export function trySmartWrapKey(
  value: string,
  selStart: number,
  selEnd: number,
  key: string,
): FormatEditResult | null {
  if (selEnd <= selStart || !SMART_WRAP_KEYS.has(key)) return null;
  const selected = value.slice(selStart, selEnd);
  return {
    value: value.slice(0, selStart) + key + selected + key + value.slice(selEnd),
    selectionStart: selStart + 1,
    selectionEnd: selEnd + 1,
  };
}

function applyEditToTextarea(input: HTMLTextAreaElement, edit: FormatEditResult): void {
  input.value = edit.value;
  try {
    input.setSelectionRange(edit.selectionStart, edit.selectionEnd);
  } catch {
    /* ignore selection errors in non-browser test DOM */
  }
  input.dispatchEvent(new Event('input', { bubbles: true }));
}

export function handleComposerMarkdownKeydown(
  e: KeyboardEvent,
  input: HTMLTextAreaElement,
): boolean {
  if (e.isComposing || e.altKey) return false;
  const mod = e.metaKey || e.ctrlKey;
  const low = e.key.toLowerCase();
  let action: MarkdownFormatAction | null = null;
  if (mod && !e.shiftKey && low === 'b') action = 'bold';
  else if (mod && !e.shiftKey && low === 'i') action = 'italic';
  else if (mod && !e.shiftKey && low === 'e') action = 'code';
  else if (mod && e.shiftKey && low === 'x') action = 'strike';
  else if (mod && e.shiftKey && low === 'c') action = 'codeblock';

  if (action) {
    e.preventDefault();
    const edit = applyMarkdownFormat(
      input.value,
      input.selectionStart ?? 0,
      input.selectionEnd ?? 0,
      action,
    );
    applyEditToTextarea(input, edit);
    return true;
  }

  if (!mod) {
    const wrapped = trySmartWrapKey(
      input.value,
      input.selectionStart ?? 0,
      input.selectionEnd ?? 0,
      e.key,
    );
    if (wrapped) {
      e.preventDefault();
      applyEditToTextarea(input, wrapped);
      return true;
    }
  }
  return false;
}

interface ComposerMdUi {
  editor: HTMLElement;
  backdrop: HTMLElement;
  toolbar: HTMLElement;
  preview: HTMLElement;
  toggleBtn: HTMLButtonElement;
  previewBtn: HTMLButtonElement;
  previewOpen: boolean;
}

let boundUi: ComposerMdUi | null = null;

export function syncComposerMarkdownOverlay(input: HTMLTextAreaElement | null): void {
  if (!boundUi || !input) return;
  const val = input.value;
  const hasMd = hasComposerMarkdownSyntax(val);
  boundUi.editor.classList.toggle('has-md-backdrop', hasMd);
  boundUi.backdrop.innerHTML = hasMd ? highlightComposerMarkdownHtml(val) : '';
  boundUi.backdrop.scrollTop = input.scrollTop;
  boundUi.backdrop.scrollLeft = input.scrollLeft;
  if (boundUi.previewOpen) {
    if (val.trim()) {
      boundUi.preview.innerHTML = renderMarkdown(val, false);
      wireCopyCodeButtons(boundUi.preview);
      boundUi.preview.hidden = false;
    } else {
      boundUi.preview.innerHTML = '';
      boundUi.preview.hidden = true;
    }
  }
}

export function bindComposerMarkdown(input: HTMLTextAreaElement): void {
  if (typeof document === 'undefined' || boundUi) return;
  const form = input.closest('form');
  const rail = form?.querySelector<HTMLElement>('.rs-composer-rail');
  if (!form || !rail) return;

  const editor = document.createElement('div');
  editor.className = 'rs-composer-editor';
  const backdrop = document.createElement('div');
  backdrop.className = 'rs-composer-backdrop';
  backdrop.setAttribute('aria-hidden', 'true');

  input.parentNode?.insertBefore(editor, input);
  editor.appendChild(backdrop);
  editor.appendChild(input);

  const preview = document.createElement('div');
  preview.className = 'rs-md-preview rs-md';
  preview.hidden = true;
  form.insertBefore(preview, editor);

  const toolbar = document.createElement('div');
  toolbar.className = 'rs-md-toolbar';
  toolbar.setAttribute('role', 'toolbar');
  toolbar.setAttribute('aria-label', 'Markdown formatting');
  toolbar.hidden = true;
  const buttons: ReadonlyArray<{ action: MarkdownFormatAction; icon: string; title: string }> = [
    { action: 'bold', icon: 'bold', title: 'Bold (Ctrl/Cmd+B)' },
    { action: 'italic', icon: 'italic', title: 'Italic (Ctrl/Cmd+I)' },
    { action: 'code', icon: 'code', title: 'Inline code (Ctrl/Cmd+E)' },
    { action: 'codeblock', icon: 'braces', title: 'Code block (Ctrl/Cmd+Shift+C)' },
    { action: 'strike', icon: 'strikethrough', title: 'Strikethrough (Ctrl/Cmd+Shift+X)' },
    { action: 'quote', icon: 'textQuote', title: 'Blockquote' },
  ];
  for (const cfg of buttons) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'rs-md-btn';
    btn.title = cfg.title;
    btn.setAttribute('aria-label', cfg.title);
    btn.innerHTML = lucideSvg(cfg.icon, 14);
    btn.onclick = () => {
      const edit = applyMarkdownFormat(
        input.value,
        input.selectionStart ?? input.value.length,
        input.selectionEnd ?? input.value.length,
        cfg.action,
      );
      applyEditToTextarea(input, edit);
      input.focus();
    };
    toolbar.appendChild(btn);
  }

  const previewBtn = document.createElement('button');
  previewBtn.type = 'button';
  previewBtn.className = 'rs-md-btn rs-md-preview-btn';
  previewBtn.title = 'Toggle formatted preview';
  previewBtn.setAttribute('aria-label', 'Toggle formatted preview');
  previewBtn.setAttribute('aria-pressed', 'false');
  previewBtn.innerHTML = `${lucideSvg('eye', 14)}<span>Preview</span>`;
  toolbar.appendChild(previewBtn);
  form.insertBefore(toolbar, preview);

  const toggleBtn = document.createElement('button');
  toggleBtn.type = 'button';
  toggleBtn.id = 'rs-md-toggle-btn';
  toggleBtn.className = 'rs-attach-btn rs-md-toggle-btn';
  toggleBtn.title = 'Markdown formatting toolbar';
  toggleBtn.setAttribute('aria-label', 'Markdown formatting toolbar');
  toggleBtn.setAttribute('aria-pressed', 'false');
  toggleBtn.innerHTML = lucideSvg('type', 16);

  const attachLabel = rail.querySelector('.rs-attach-btn');
  if (attachLabel?.nextSibling) rail.insertBefore(toggleBtn, attachLabel.nextSibling);
  else rail.prepend(toggleBtn);

  boundUi = { editor, backdrop, toolbar, preview, toggleBtn, previewBtn, previewOpen: false };

  toggleBtn.onclick = () => {
    if (!boundUi) return;
    const nextOpen = Boolean(boundUi.toolbar.hidden);
    boundUi.toolbar.hidden = !nextOpen;
    toggleBtn.classList.toggle('is-active', nextOpen);
    toggleBtn.setAttribute('aria-pressed', String(nextOpen));
    if (!nextOpen && boundUi.previewOpen) {
      boundUi.previewOpen = false;
      boundUi.preview.hidden = true;
      previewBtn.classList.remove('is-active');
      previewBtn.setAttribute('aria-pressed', 'false');
    }
    input.focus();
  };

  previewBtn.onclick = () => {
    if (!boundUi) return;
    boundUi.previewOpen = !boundUi.previewOpen;
    previewBtn.classList.toggle('is-active', boundUi.previewOpen);
    previewBtn.setAttribute('aria-pressed', String(boundUi.previewOpen));
    if (!boundUi.previewOpen) boundUi.preview.hidden = true;
    syncComposerMarkdownOverlay(input);
  };

  input.addEventListener('scroll', () => {
    if (!boundUi) return;
    boundUi.backdrop.scrollTop = input.scrollTop;
    boundUi.backdrop.scrollLeft = input.scrollLeft;
  });

  syncComposerMarkdownOverlay(input);
}

export function resetComposerMarkdownForTest(): void {
  boundUi = null;
}
