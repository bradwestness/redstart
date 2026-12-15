/** Streaming-safe optimistic Markdown healing to prevent raw syntax flashes and reflow. */

interface FenceScanResult {
  readonly inOpenFence: boolean;
  readonly inOpenMath: boolean;
}

function scanOpenBlockContext(lines: readonly string[]): FenceScanResult {
  let openFence: string | null = null;
  let inOpenMath = false;
  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = (lines[i] ?? '').trim();
    if (openFence !== null) {
      if ((lines[i] ?? '').trimStart().startsWith(openFence)) {
        openFence = null;
      }
      continue;
    }
    if (inOpenMath) {
      if (trimmed === '$$' || (trimmed.endsWith('$$') && trimmed.length > 2)) {
        inOpenMath = false;
      }
      continue;
    }
    if (trimmed.startsWith('```')) {
      openFence = '```';
      continue;
    }
    if (trimmed.startsWith('~~~')) {
      openFence = '~~~';
      continue;
    }
    if (trimmed.startsWith('$$')) {
      if (!(trimmed.length > 4 && trimmed.endsWith('$$'))) {
        inOpenMath = true;
      }
    }
  }
  return { inOpenFence: openFence !== null, inOpenMath };
}

function isWordChar(ch: string | undefined): boolean {
  return Boolean(ch && /[A-Za-z0-9]/.test(ch));
}

function isWhitespace(ch: string | undefined): boolean {
  return ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n';
}

function stripIncompleteTrailingLinkOrImage(line: string): string {
  // Walk outside inline code spans to find an unclosed trailing `![...` or `[label](partial-url`.
  let inCode = 0;
  let lastOpenBracket = -1;
  let lastBracketIsImage = false;
  let lastLinkParen = -1;
  let lastLinkLabelStart = -1;
  let lastLinkLabelEnd = -1;
  let lastLinkIsImage = false;

  let i = 0;
  while (i < line.length) {
    const ch = line[i]!;
    if (ch === '\\' && inCode === 0) {
      i += 2;
      continue;
    }
    if (ch === '`') {
      let ticks = 1;
      while (i + ticks < line.length && line[i + ticks] === '`') ticks += 1;
      if (inCode === 0) inCode = ticks;
      else if (inCode === ticks) inCode = 0;
      i += ticks;
      continue;
    }
    if (inCode > 0) {
      i += 1;
      continue;
    }
    if (ch === '!' && line[i + 1] === '[') {
      lastOpenBracket = i;
      lastBracketIsImage = true;
      i += 2;
      continue;
    }
    if (ch === '[') {
      lastOpenBracket = i;
      lastBracketIsImage = false;
      i += 1;
      continue;
    }
    if (ch === ']' && lastOpenBracket >= 0) {
      if (line[i + 1] === '(') {
        const labelStart = lastBracketIsImage ? lastOpenBracket + 2 : lastOpenBracket + 1;
        // Scan for matching closing ')' (respecting nested parens).
        let depth = 1;
        let j = i + 2;
        while (j < line.length && depth > 0) {
          const c = line[j]!;
          if (c === '\\') {
            j += 2;
            continue;
          }
          if (c === '(') depth += 1;
          else if (c === ')') depth -= 1;
          j += 1;
        }
        if (depth > 0) {
          lastLinkParen = i + 1;
          lastLinkLabelStart = labelStart;
          lastLinkLabelEnd = i;
          lastLinkIsImage = lastBracketIsImage;
          lastOpenBracket = -1;
          break;
        }
        lastOpenBracket = -1;
        i = j;
        continue;
      }
      lastOpenBracket = -1;
    }
    i += 1;
  }

  if (inCode > 0) return line;
  if (lastLinkParen >= 0) {
    const prefixStart = lastLinkIsImage ? lastLinkLabelStart - 2 : lastLinkLabelStart - 1;
    if (lastLinkIsImage) {
      return line.slice(0, prefixStart);
    }
    const label = line.slice(lastLinkLabelStart, lastLinkLabelEnd);
    return `${line.slice(0, prefixStart)}${label}`;
  }
  if (lastOpenBracket >= 0 && lastBracketIsImage) {
    return line.slice(0, lastOpenBracket);
  }
  return line;
}

interface DelimEntry {
  readonly delim: string;
  readonly startIdx: number;
  readonly contentStart: number;
}

function healInlineDelimitersOnLine(rawLine: string): string {
  const line = stripIncompleteTrailingLinkOrImage(rawLine);
  if (!line) return line;

  // Skip leading list/quote/heading markers so `* item` isn't mistaken for emphasis.
  let startOffset = 0;
  const leadingMatch = line.match(/^\s*(?:>\s*|#{1,6}\s+|(?:[-*+]|\d+\.)\s+)/);
  if (leadingMatch) {
    startOffset = leadingMatch[0].length;
  }

  const stack: DelimEntry[] = [];
  let openCode: DelimEntry | null = null;
  let i = startOffset;

  while (i < line.length) {
    const ch = line[i]!;
    if (ch === '\\' && openCode === null) {
      i += 2;
      continue;
    }
    if (ch === '`') {
      let ticks = 1;
      while (i + ticks < line.length && line[i + ticks] === '`') ticks += 1;
      const delim = '`'.repeat(ticks);
      if (openCode === null) {
        if (ticks <= 2) {
          openCode = { delim, startIdx: i, contentStart: i + ticks };
        }
      } else if (openCode.delim.length === ticks) {
        openCode = null;
      }
      i += ticks;
      continue;
    }
    if (openCode !== null) {
      i += 1;
      continue;
    }

    let token: string | null = null;
    if (line.startsWith('***', i)) token = '***';
    else if (line.startsWith('**', i)) token = '**';
    else if (line.startsWith('~~', i)) token = '~~';
    else if (line.startsWith('__', i)) {
      const prev = i > 0 ? line[i - 1] : undefined;
      const next = line[i + 2];
      if (!(isWordChar(prev) && isWordChar(next))) {
        token = '__';
      }
    } else if (ch === '*') {
      token = '*';
    }

    if (token !== null) {
      const existingIdx = stack.findLastIndex((entry) => entry.delim === token);
      if (existingIdx >= 0) {
        const prev = i > 0 ? line[i - 1] : undefined;
        if (!isWhitespace(prev)) {
          stack.length = existingIdx;
          i += token.length;
          continue;
        }
      }
      const next = line[i + token.length];
      // A delimiter followed by whitespace (like `2 * 3`) cannot open emphasis.
      if (next === undefined || !isWhitespace(next)) {
        stack.push({ delim: token, startIdx: i, contentStart: i + token.length });
      }
      i += token.length;
      continue;
    }
    i += 1;
  }

  let healed = line;
  if (openCode !== null) {
    const inner = healed.slice(openCode.contentStart);
    if (inner.length === 0) {
      healed = healed.slice(0, openCode.startIdx);
    } else {
      healed += openCode.delim;
    }
  }

  // Close or trim unclosed inline formatting delimiters in LIFO order.
  for (let s = stack.length - 1; s >= 0; s -= 1) {
    const entry = stack[s]!;
    const inner = healed.slice(entry.contentStart);
    if (inner.trim().length === 0) {
      healed = healed.slice(0, entry.startIdx);
    } else {
      healed += entry.delim;
    }
  }
  return healed;
}

export interface FrozenMarkdownSplit {
  readonly prefix: string;
  readonly tail: string;
}

const LIST_LINE_RE = /^\s*(?:[-*+]|\d+\.)\s+/;

/**
 * Splits streaming Markdown at the last guaranteed-immutable top-level blank-line boundary
 * (outside open code fences / math blocks and never splitting a loose list).
 * Any subsequent characters appended to `tail` cannot retroactively alter how `prefix` parses.
 */
export function splitFrozenMarkdownPrefix(raw: string): FrozenMarkdownSplit {
  if (!raw || raw.indexOf('\n') < 0) return { prefix: '', tail: raw };
  const lines = raw.split('\n');
  let openFence: string | null = null;
  let inOpenMath = false;
  let lastSafeLineBoundary = -1;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i] ?? '';
    const trimmed = line.trim();
    if (openFence !== null) {
      if (line.trimStart().startsWith(openFence)) openFence = null;
      continue;
    }
    if (inOpenMath) {
      if (trimmed === '$$' || (trimmed.endsWith('$$') && trimmed.length > 2)) {
        inOpenMath = false;
      }
      continue;
    }
    if (trimmed.startsWith('```')) {
      openFence = '```';
      continue;
    }
    if (trimmed.startsWith('~~~')) {
      openFence = '~~~';
      continue;
    }
    if (trimmed.startsWith('$$')) {
      if (!(trimmed.length > 4 && trimmed.endsWith('$$'))) {
        inOpenMath = true;
      }
      continue;
    }
    if (!trimmed && i > 0 && i + 1 < lines.length) {
      // Find the next non-blank line after this blank line.
      let nextNonBlank = i + 1;
      while (nextNonBlank < lines.length && !(lines[nextNonBlank] ?? '').trim()) {
        nextNonBlank += 1;
      }
      if (nextNonBlank < lines.length && !LIST_LINE_RE.test(lines[nextNonBlank] ?? '')) {
        lastSafeLineBoundary = nextNonBlank;
      }
    }
  }

  if (lastSafeLineBoundary <= 0) return { prefix: '', tail: raw };
  return {
    prefix: lines.slice(0, lastSafeLineBoundary).join('\n'),
    tail: lines.slice(lastSafeLineBoundary).join('\n'),
  };
}

const MAX_HEALED_TABLE_HEADER_LEN = 240;

function isValidTableSepCell(cell: string): boolean {
  const trimmed = cell.trim();
  let inner = trimmed.startsWith(':') ? trimmed.slice(1) : trimmed;
  if (inner.endsWith(':')) inner = inner.slice(0, -1);
  return inner.length >= 3 && /^-+$/.test(inner);
}

function isPartialTableSepLine(trimmed: string): boolean {
  if (!trimmed) return false;
  let hasMarker = false;
  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (ch === '|' || ch === '-') hasMarker = true;
    else if (ch !== ':' && ch !== ' ' && ch !== '\t') return false;
  }
  return hasMarker;
}

function isPipeOnlyLine(trimmed: string): boolean {
  return trimmed.startsWith('|') && /^[|\s]+$/.test(trimmed);
}

function countPipeHeaderCols(trimmedHeader: string): number {
  if (!trimmedHeader.startsWith('|') || trimmedHeader.length > MAX_HEALED_TABLE_HEADER_LEN) {
    return 0;
  }
  let inner = trimmedHeader.slice(1);
  if (inner.endsWith('|') && !inner.endsWith('\\|')) {
    inner = inner.slice(0, -1);
  }
  const cells = inner.split('|').map((c) => c.trim());
  if (cells.length === 0 || cells.every((c) => c.length === 0)) return 0;
  return cells.length;
}

function splitTableSepCells(partialSep: string): string[] {
  let s = partialSep.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|')) s = s.slice(0, -1);
  return s.length === 0 ? [] : s.split('|').map((c) => c.trim());
}

function buildCompletedTableSep(existingCells: readonly string[], colCount: number): string {
  const cols: string[] = [];
  for (let c = 0; c < colCount; c += 1) {
    const existing = existingCells[c] ?? '';
    cols.push(isValidTableSepCell(existing) ? existing : '---');
  }
  return `| ${cols.join(' | ')} |`;
}

function stripTrailingLines(lines: readonly string[], dropCount: number): string {
  let end = Math.max(0, lines.length - dropCount);
  while (end > 0 && !(lines[end - 1] ?? '').trim()) {
    end -= 1;
  }
  return lines.slice(0, end).join('\n');
}

function tryHealTrailingTable(lines: readonly string[]): string | null {
  const lastIdx = lines.length - 1;
  if (lastIdx < 0) return null;
  const lastTrimmed = (lines[lastIdx] ?? '').trim();

  const prevIsBlankOrStart = lastIdx === 0 || !(lines[lastIdx - 1] ?? '').trim();
  if (
    prevIsBlankOrStart &&
    lastTrimmed.startsWith('|') &&
    lastTrimmed.length <= MAX_HEALED_TABLE_HEADER_LEN
  ) {
    return stripTrailingLines(lines, 1);
  }

  if (lastIdx >= 1) {
    const prevTrimmed = (lines[lastIdx - 1] ?? '').trim();
    const beforePrevIsBlankOrStart = lastIdx === 1 || !(lines[lastIdx - 2] ?? '').trim();
    if (
      beforePrevIsBlankOrStart &&
      prevTrimmed.startsWith('|') &&
      prevTrimmed.length <= MAX_HEALED_TABLE_HEADER_LEN
    ) {
      if (!lastTrimmed) return stripTrailingLines(lines, 2);
      const colCount = countPipeHeaderCols(prevTrimmed);
      if (colCount > 0 && isPartialTableSepLine(lastTrimmed)) {
        const existing = splitTableSepCells(lastTrimmed);
        const alreadyComplete = existing.length >= colCount && existing.every(isValidTableSepCell);
        if (alreadyComplete) return null;
        const completed = buildCompletedTableSep(existing, colCount);
        return `${lines.slice(0, lastIdx).join('\n')}\n${completed}`;
      }
    }
  }

  if (lastIdx >= 2 && isPipeOnlyLine(lastTrimmed) && (lines[lastIdx - 1] ?? '').includes('|')) {
    return lines.slice(0, lastIdx).join('\n');
  }

  return null;
}

/**
 * Optimistically heals incomplete trailing Markdown syntax during active streaming so unclosed
 * bold/italic/code/strikethrough delimiters, partial link URLs, incomplete pipe tables, and bare
 * heading/fence prefixes never flash as raw punctuation before snapping into formatted output.
 */
export function healStreamingMarkdown(raw: string): string {
  if (!raw) return raw;
  const lines = raw.split('\n');
  const { inOpenFence, inOpenMath } = scanOpenBlockContext(lines);
  if (inOpenFence || inOpenMath) return raw;

  const lastIdx = lines.length - 1;
  const lastLine = lines[lastIdx] ?? '';
  const trimmedLast = lastLine.trim();

  // Hold back bare partial fence or heading prefix at the very end of the stream.
  if (/^(?:`{1,2}|~{1,2}|#{1,6})$/.test(trimmedLast)) {
    lines[lastIdx] = '';
    return lines.join('\n').replace(/\n+$/, '');
  }

  const healedTable = tryHealTrailingTable(lines);
  if (healedTable !== null) return healedTable;

  const healedLast = healInlineDelimitersOnLine(lastLine);
  if (healedLast === lastLine) return raw;
  lines[lastIdx] = healedLast;
  return lines.join('\n');
}
