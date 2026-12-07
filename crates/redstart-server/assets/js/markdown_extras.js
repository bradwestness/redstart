const MAX_LIST_DEPTH = 8;

const LATEX_SYMBOLS = Object.assign(Object.create(null), {
  alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ε', varepsilon: 'ε',
  zeta: 'ζ', eta: 'η', theta: 'θ', vartheta: 'ϑ', iota: 'ι', kappa: 'κ',
  lambda: 'λ', mu: 'μ', nu: 'ν', xi: 'ξ', pi: 'π', rho: 'ρ', sigma: 'σ',
  tau: 'τ', upsilon: 'υ', phi: 'φ', varphi: 'φ', chi: 'χ', psi: 'ψ', omega: 'ω',
  Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π',
  Sigma: 'Σ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω',
  infty: '∞', pm: '±', mp: '∓', times: '×', cdot: '·', div: '÷',
  le: '≤', leq: '≤', ge: '≥', geq: '≥', ne: '≠', neq: '≠',
  approx: '≈', equiv: '≡', sim: '∼', propto: '∝',
  in: '∈', notin: '∉', subset: '⊂', subseteq: '⊆', supset: '⊃', supseteq: '⊇',
  cup: '∪', cap: '∩', emptyset: '∅',
  to: '→', rightarrow: '→', leftarrow: '←', leftrightarrow: '↔',
  Rightarrow: '⇒', Leftarrow: '⇐', Leftrightarrow: '⇔', mapsto: '↦',
  forall: '∀', exists: '∃', partial: '∂', nabla: '∇',
  sum: '∑', prod: '∏', int: '∫', otimes: '⊗', oplus: '⊕',
  dots: '…', ldots: '…', cdots: '⋯', neg: '¬', land: '∧', lor: '∨',
  langle: '⟨', rangle: '⟩', lceil: '⌈', rceil: '⌉', lfloor: '⌊', rfloor: '⌋',
});

const LATEX_BB = Object.assign(Object.create(null), {
  R: 'ℝ', N: 'ℕ', Z: 'ℤ', Q: 'ℚ', C: 'ℂ', E: '𝔼', P: 'ℙ',
});

function readLatexGroup(str, idx) {
  while (idx < str.length && str[idx] === ' ') idx++;
  if (idx >= str.length) return { text: '', next: idx };
  if (str[idx] !== '{') {
    if (str[idx] === '\\') {
      let j = idx + 1;
      while (j < str.length && /[A-Za-z]/.test(str[j])) j++;
      if (j === idx + 1 && j < str.length) j++;
      return { text: str.slice(idx, j), next: j };
    }
    return { text: str[idx], next: idx + 1 };
  }
  let depth = 0;
  let j = idx;
  while (j < str.length) {
    if (str[j] === '\\' && j + 1 < str.length) { j += 2; continue; }
    if (str[j] === '{') depth++;
    else if (str[j] === '}') {
      depth--;
      if (depth === 0) return { text: str.slice(idx + 1, j), next: j + 1 };
    }
    j++;
  }
  return { text: str.slice(idx + 1), next: str.length };
}

function formatLatexInner(src, depth = 0) {
  if (depth > 8) return escapeHtml(src);
  let out = '';
  let i = 0;
  let noCloseBracket = false;
  const n = src.length;
  while (i < n) {
    const ch = src[i];
    if (ch === '\\') {
      let j = i + 1;
      while (j < n && /[A-Za-z]/.test(src[j])) j++;
      if (j === i + 1) {
        const esc = src[j] || '';
        out += esc === ',' || esc === ';' || esc === ':' ? '&thinsp;' : escapeHtml(esc);
        i = j + 1;
        continue;
      }
      const cmd = src.slice(i + 1, j);
      i = j;
      if (cmd === 'left' || cmd === 'right') continue;
      if (cmd === 'quad') { out += '&emsp;'; continue; }
      if (cmd === 'qquad') { out += '&emsp;&emsp;'; continue; }
      if (cmd === 'frac' || cmd === 'dfrac' || cmd === 'tfrac') {
        const num = readLatexGroup(src, i);
        const den = readLatexGroup(src, num.next);
        i = den.next;
        out += `<span class="rs-math-frac"><span class="rs-math-num">${formatLatexInner(num.text, depth + 1)}</span><span class="rs-math-den">${formatLatexInner(den.text, depth + 1)}</span></span>`;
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
        out += `<span class="rs-math-sqrt-wrap">√<span class="rs-math-sqrt">${formatLatexInner(arg.text, depth + 1)}</span></span>`;
        continue;
      }
      if (cmd === 'mathbb') {
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += Array.from(arg.text).map((c) => (Object.hasOwn(LATEX_BB, c) ? LATEX_BB[c] : escapeHtml(c))).join('');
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
      if (Object.hasOwn(LATEX_SYMBOLS, cmd)) {
        out += escapeHtml(LATEX_SYMBOLS[cmd]);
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
    if (ch === '-') { out += '−'; i++; continue; }
    out += escapeHtml(ch);
    i++;
  }
  return out;
}

function renderInlineLatexHtml(src) {
  return `<span class="rs-math-inline">${formatLatexInner(String(src || '').trim(), 0)}</span>`;
}

const CALLOUT_META = Object.assign(Object.create(null), {
  note: { label: 'Note', icon: 'info' },
  tip: { label: 'Tip', icon: 'lightbulb' },
  important: { label: 'Important', icon: 'alertCircle' },
  warning: { label: 'Warning', icon: 'alertTriangle' },
  caution: { label: 'Caution', icon: 'flame' },
});

function renderCalloutHtml(rawKind, bodyLines) {
  const rawKey = String(rawKind || 'note').toLowerCase();
  const safeKey = Object.hasOwn(CALLOUT_META, rawKey) ? rawKey : 'note';
  const meta = CALLOUT_META[safeKey];
  const icon = typeof lucideSvg === 'function' ? lucideSvg(meta.icon, 15) : '';
  const bodyHtml = bodyLines.map((l) => renderInlineMd(l)).join('<br>');
  return `<div class="rs-callout rs-callout-${safeKey}">`
    + `<div class="rs-callout-title">${icon}<span>${meta.label}</span></div>`
    + (bodyHtml ? `<div class="rs-callout-body">${bodyHtml}</div>` : '')
    + `</div>`;
}

function measureIndent(line) {
  let n = 0;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === ' ') n += 1;
    else if (line[i] === '\t') n += 2;
    else break;
  }
  return n;
}

function parseListLine(line) {
  const indent = measureIndent(line);
  const rest = line.slice(line.search(/\S|$/)).trimEnd();
  const taskM = rest.match(/^[-*+]\s+\[([ xX])\]\s+(.*)$/);
  if (taskM) {
    return { indent, kind: 'task', checked: taskM[1].toLowerCase() === 'x', text: taskM[2], start: 1 };
  }
  const ulM = rest.match(/^[-*+]\s+(.*)$/);
  if (ulM) {
    return { indent, kind: 'ul', checked: false, text: ulM[1], start: 1 };
  }
  const olM = rest.match(/^(\d+)\.\s+(.*)$/);
  if (olM) {
    return { indent, kind: 'ol', checked: false, text: olM[2], start: parseInt(olM[1], 10) || 1 };
  }
  return null;
}

function renderListItemsTree(items) {
  if (!items.length) return '';
  let idx = 0;
  function buildLevel(baseIndent, kind, depth) {
    const firstStart = items[idx].start;
    const tag = kind === 'ol' ? 'ol' : 'ul';
    const attrs = kind === 'task'
      ? ' class="rs-tasks"'
      : (kind === 'ol' && firstStart !== 1 ? ` start="${firstStart}"` : '');
    let out = `<${tag}${attrs}>`;
    while (idx < items.length) {
      const it = items[idx];
      if (it.indent < baseIndent) break;
      if (it.indent === baseIndent && it.kind !== kind) break;
      if (it.indent > baseIndent && depth < MAX_LIST_DEPTH) {
        out += buildLevel(it.indent, it.kind, depth + 1);
        continue;
      }
      idx++;
      let liInner = it.kind === 'task'
        ? `<input type="checkbox" disabled ${it.checked ? 'checked' : ''}><span class="rs-task-text">${it.checked ? `<del>${renderInlineMd(it.text)}</del>` : renderInlineMd(it.text)}</span>`
        : renderInlineMd(it.text);
      while (idx < items.length && items[idx].indent > baseIndent && depth < MAX_LIST_DEPTH) {
        liInner += buildLevel(items[idx].indent, items[idx].kind, depth + 1);
      }
      out += `<li>${liInner}</li>`;
    }
    out += `</${tag}>`;
    return out;
  }
  let html = '';
  while (idx < items.length) {
    html += buildLevel(items[idx].indent, items[idx].kind, 0);
  }
  return html;
}

function collectAndRenderList(lines, startIdx) {
  const first = parseListLine(lines[startIdx]);
  if (!first) return null;
  const items = [first];
  let i = startIdx + 1;
  while (i < lines.length) {
    const parsed = parseListLine(lines[i]);
    if (parsed) {
      items.push(parsed);
      i++;
      continue;
    }
    if (!lines[i].trim() && i + 1 < lines.length) {
      const nextParsed = parseListLine(lines[i + 1]);
      if (nextParsed && (nextParsed.indent > first.indent || nextParsed.kind === first.kind)) {
        i++;
        continue;
      }
    }
    break;
  }
  return { html: renderListItemsTree(items), nextIdx: i };
}

function initMarkdownBlockPlainHtml(el) {
  if (!el || typeof el.querySelectorAll !== 'function') return;
  if (el.tagName === 'UL' || el.tagName === 'OL') {
    Array.from(el.children || []).forEach((li) => {
      li._rsPlainHtml = li.innerHTML;
      li._rsHtml = li.outerHTML;
    });
    return;
  }
  if (el.classList && el.classList.contains('rs-table-wrap')) {
    const thead = el.querySelector('thead');
    if (thead) thead._rsPlainHtml = thead.innerHTML;
    const tbody = el.querySelector('tbody');
    if (tbody) {
      Array.from(tbody.children || []).forEach((tr) => {
        tr._rsPlainHtml = tr.innerHTML;
        tr._rsHtml = tr.outerHTML;
        Array.from(tr.children || []).forEach((cell) => {
          cell._rsPlainHtml = cell.innerHTML;
        });
      });
    }
    return;
  }
  if (el.classList && el.classList.contains('rs-callout')) {
    const bodyEl = el.querySelector('.rs-callout-body');
    if (bodyEl) {
      bodyEl._rsPlainHtml = bodyEl.innerHTML;
      bodyEl._rsHtml = bodyEl.outerHTML;
    }
  }
}

function patchTableRowInPlace(curTr, nextTr) {
  const nextCells = Array.from(nextTr.children || []);
  const curCells = Array.from(curTr.children || []);
  if (curCells.length !== nextCells.length) {
    setInlineHtmlSafe(curTr, nextTr.innerHTML);
    Array.from(curTr.children || []).forEach((cell, idx) => {
      if (nextCells[idx]) cell._rsPlainHtml = nextCells[idx].innerHTML;
    });
    return;
  }
  nextCells.forEach((nextCell, idx) => {
    const curCell = curCells[idx];
    if (curCell.tagName !== nextCell.tagName) {
      nextCell._rsPlainHtml = nextCell.innerHTML;
      replaceChildSafe(curTr, curCell, nextCell);
      return;
    }
    const nextStyle = nextCell.getAttribute ? (nextCell.getAttribute('style') || '') : '';
    const curStyle = curCell.getAttribute ? (curCell.getAttribute('style') || '') : '';
    if (nextStyle !== curStyle && typeof curCell.setAttribute === 'function') {
      if (nextStyle) curCell.setAttribute('style', nextStyle);
      else if (typeof curCell.removeAttribute === 'function') curCell.removeAttribute('style');
    }
    const prevInner = curCell._rsPlainHtml != null ? curCell._rsPlainHtml : curCell.innerHTML;
    if (prevInner !== nextCell.innerHTML) {
      setInlineHtmlSafe(curCell, nextCell.innerHTML);
      curCell._rsPlainHtml = nextCell.innerHTML;
    }
  });
}

function patchTableInPlace(curWrap, nextWrap, animateNew) {
  const curThead = curWrap.querySelector('thead');
  const nextThead = nextWrap.querySelector('thead');
  const curTbody = curWrap.querySelector('tbody');
  const nextTbody = nextWrap.querySelector('tbody');
  if (!curThead || !nextThead || !curTbody || !nextTbody) return false;
  const prevThead = curThead._rsPlainHtml != null ? curThead._rsPlainHtml : curThead.innerHTML;
  if (prevThead !== nextThead.innerHTML) {
    setInlineHtmlSafe(curThead, nextThead.innerHTML);
    curThead._rsPlainHtml = nextThead.innerHTML;
  }
  const nextRows = Array.from(nextTbody.children);
  const prevCount = curTbody.children.length;
  nextRows.forEach((nextTr, idx) => {
    const curTr = curTbody.children[idx];
    const nextHtml = nextTr.outerHTML;
    if (curTr && curTr.tagName === nextTr.tagName) {
      const prevInner = curTr._rsPlainHtml != null ? curTr._rsPlainHtml : curTr.innerHTML;
      if (prevInner !== nextTr.innerHTML) {
        patchTableRowInPlace(curTr, nextTr);
        curTr._rsPlainHtml = nextTr.innerHTML;
      }
      curTr._rsHtml = nextHtml;
      return;
    }
    nextTr._rsPlainHtml = nextTr.innerHTML;
    nextTr._rsHtml = nextHtml;
    Array.from(nextTr.children || []).forEach((cell) => {
      cell._rsPlainHtml = cell.innerHTML;
    });
    if (animateNew && idx >= prevCount) markStreamBlockIn(nextTr);
    replaceChildSafe(curTbody, curTr, nextTr);
  });
  while (curTbody.children.length > nextRows.length) removeChildSafe(curTbody.lastElementChild);
  curWrap._rsHtml = nextWrap.outerHTML;
  return true;
}

function patchCalloutInPlace(cur, nextEl, isStreaming) {
  if (!cur || !nextEl || cur.className !== nextEl.className) return false;
  const curBody = cur.querySelector('.rs-callout-body');
  const nextBody = nextEl.querySelector('.rs-callout-body');
  if (curBody && nextBody) {
    patchStreamingInlineElement(curBody, nextBody, isStreaming);
  } else if (!curBody && nextBody) {
    nextBody._rsPlainHtml = nextBody.innerHTML;
    nextBody._rsHtml = nextBody.outerHTML;
    replaceChildSafe(cur, null, nextBody);
  } else if (curBody && !nextBody) {
    removeChildSafe(curBody);
  }
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = Boolean(curBody && curBody._rsHasTokenFades);
  return true;
}
