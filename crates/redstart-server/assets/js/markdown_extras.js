const SVG_CACHE_MAX = 64;
const svgBlobCache = new Map();
const svgInFlight = new Map();

function currentSvgTheme() {
  if (typeof document === 'undefined' || !document.documentElement) return 'dark';
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

function putSvgCacheEntry(key, entry) {
  if (svgBlobCache.has(key)) {
    const prev = svgBlobCache.get(key);
    if (prev && prev.blobUrl && prev.blobUrl !== entry.blobUrl) {
      try { URL.revokeObjectURL(prev.blobUrl); } catch {}
    }
    svgBlobCache.delete(key);
  }
  svgBlobCache.set(key, entry);
  while (svgBlobCache.size > SVG_CACHE_MAX) {
    const oldestKey = svgBlobCache.keys().next().value;
    const oldest = svgBlobCache.get(oldestKey);
    svgBlobCache.delete(oldestKey);
    if (oldest && oldest.blobUrl) {
      try { URL.revokeObjectURL(oldest.blobUrl); } catch {}
    }
  }
}

async function requestRenderedSvg(kind, source, theme) {
  const key = `${kind}:${theme}:${source}`;
  if (svgBlobCache.has(key)) {
    const cached = svgBlobCache.get(key);
    return cached.status === 'ok' ? cached.blobUrl : null;
  }
  if (svgInFlight.has(key)) return svgInFlight.get(key);
  const promise = (async () => {
    try {
      const res = await fetch(`${basePrefix}/api/render/svg`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...authHeaders() },
        body: JSON.stringify({ kind, source, theme }),
      });
      if (!res.ok) {
        if (res.status === 422 || res.status === 413 || res.status === 400) {
          putSvgCacheEntry(key, { blobUrl: null, status: 'err' });
        }
        return null;
      }
      const rawText = await res.text();
      if (!rawText || !rawText.trimStart().startsWith('<svg')) {
        putSvgCacheEntry(key, { blobUrl: null, status: 'err' });
        return null;
      }
      const blob = new Blob([rawText], { type: 'image/svg+xml;charset=utf-8' });
      const blobUrl = URL.createObjectURL(blob);
      putSvgCacheEntry(key, { blobUrl, status: 'ok' });
      return blobUrl;
    } catch {
      return null;
    } finally {
      svgInFlight.delete(key);
    }
  })();
  svgInFlight.set(key, promise);
  return promise;
}

function renderSvgCardHtml(kind, source, isComplete = true) {
  const cleanKind = kind === 'math' ? 'math' : 'mermaid';
  const encoded = encodeURIComponent(source || '');
  const alt = cleanKind === 'math' ? 'Rendered math equation' : 'Rendered Mermaid diagram';
  const copyIcon = typeof lucideSvg === 'function' ? lucideSvg('copy', 13) : '';
  const codeBody = typeof highlightLine === 'function'
    ? String(source || '').split('\n').map(highlightLine).join('\n')
    : escapeHtml(source || '');
  return `<div class="rs-code-card rs-svg-card" data-svg-kind="${cleanKind}" data-svg-source="${encoded}" data-svg-complete="${isComplete ? '1' : '0'}">`
    + `<div class="rs-code-hdr"><span>${cleanKind}</span>`
    + `<span class="rs-svg-actions">`
    + `<button type="button" class="rs-mini-btn rs-svg-toggle" title="Toggle source" hidden>Source</button>`
    + `<button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" title="Copy source">${copyIcon}</button>`
    + `</span></div>`
    + `<div class="rs-svg-stage" hidden><img class="rs-rendered-svg" alt="${alt}" loading="lazy"></div>`
    + `<div class="rs-svg-source"><pre><code>${codeBody}</code></pre></div>`
    + `</div>`;
}

function applySvgCardView(card) {
  const stage = card.querySelector('.rs-svg-stage');
  const srcWrap = card.querySelector('.rs-svg-source');
  const toggleBtn = card.querySelector('.rs-svg-toggle');
  const hasSvg = card.dataset.svgReady === '1';
  const showSource = !hasSvg || card.dataset.svgMode === 'source';
  if (stage) stage.hidden = showSource;
  if (srcWrap) srcWrap.hidden = !showSource;
  if (toggleBtn) {
    toggleBtn.hidden = !hasSvg;
    toggleBtn.textContent = showSource ? 'Diagram' : 'Source';
  }
}

function hydrateSvgCard(card, forceRefresh = false) {
  if (!card || !card.classList || !card.classList.contains('rs-svg-card')) return;
  const toggleBtn = card.querySelector('.rs-svg-toggle');
  if (toggleBtn && !toggleBtn._rsWired) {
    toggleBtn._rsWired = true;
    toggleBtn.onclick = () => {
      card.dataset.svgMode = card.dataset.svgMode === 'source' ? 'diagram' : 'source';
      applySvgCardView(card);
    };
  }
  if (card.dataset.svgComplete !== '1') {
    card.dataset.svgReady = '0';
    applySvgCardView(card);
    return;
  }
  const kind = card.dataset.svgKind === 'math' ? 'math' : 'mermaid';
  let source = '';
  try { source = decodeURIComponent(card.dataset.svgSource || ''); } catch { source = ''; }
  if (!source.trim()) return;
  const theme = currentSvgTheme();
  const reqKey = `${kind}:${theme}:${source}`;
  if (!forceRefresh && card._rsSvgKey === reqKey) {
    applySvgCardView(card);
    return;
  }
  card._rsSvgKey = reqKey;
  requestRenderedSvg(kind, source, theme).then((blobUrl) => {
    if (card._rsSvgKey !== reqKey) return;
    const img = card.querySelector('.rs-rendered-svg');
    if (blobUrl && img) {
      img.src = blobUrl;
      card.dataset.svgReady = '1';
    } else {
      card.dataset.svgReady = '0';
    }
    applySvgCardView(card);
  });
}

function hydrateSvgCards(root) {
  if (!root || typeof root.querySelectorAll !== 'function') return;
  if (root.classList && root.classList.contains('rs-svg-card')) {
    hydrateSvgCard(root);
    return;
  }
  root.querySelectorAll('.rs-svg-card').forEach((card) => hydrateSvgCard(card));
}

function patchSvgCardInPlace(curCard, nextCard) {
  const curSrcPre = curCard.querySelector('.rs-svg-source pre');
  const nextSrcPre = nextCard.querySelector('.rs-svg-source pre');
  const curCopy = curCard.querySelector('.rs-copy-code');
  const nextCopy = nextCard.querySelector('.rs-copy-code');
  if (!curSrcPre || !nextSrcPre) return false;
  curCard.dataset.svgKind = nextCard.dataset.svgKind || 'mermaid';
  curCard.dataset.svgSource = nextCard.dataset.svgSource || '';
  curCard.dataset.svgComplete = nextCard.dataset.svgComplete || '0';
  if (curCopy && nextCopy) curCopy.dataset.code = nextCopy.dataset.code || '';
  if (curSrcPre.innerHTML !== nextSrcPre.innerHTML) curSrcPre.innerHTML = nextSrcPre.innerHTML;
  curCard._rsHtml = nextCard.outerHTML;
  hydrateSvgCard(curCard);
  return true;
}

function refreshAllSvgCardsForTheme() {
  if (typeof document === 'undefined') return;
  document.querySelectorAll('.rs-svg-card').forEach((card) => hydrateSvgCard(card, true));
}

const LATEX_SYMBOLS = {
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
};

const LATEX_BB = { R: 'ℝ', N: 'ℕ', Z: 'ℤ', Q: 'ℚ', C: 'ℂ', E: '𝔼', P: 'ℙ' };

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
        if (src[i] === '[') {
          const endB = src.indexOf(']', i + 1);
          if (endB !== -1) i = endB + 1;
        }
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += `<span class="rs-math-sqrt-wrap">√<span class="rs-math-sqrt">${formatLatexInner(arg.text, depth + 1)}</span></span>`;
        continue;
      }
      if (cmd === 'mathbb') {
        const arg = readLatexGroup(src, i);
        i = arg.next;
        out += Array.from(arg.text).map((c) => LATEX_BB[c] || escapeHtml(c)).join('');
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
      if (LATEX_SYMBOLS[cmd]) {
        out += LATEX_SYMBOLS[cmd];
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

const CALLOUT_META = {
  note: { label: 'Note', icon: 'info' },
  tip: { label: 'Tip', icon: 'lightbulb' },
  important: { label: 'Important', icon: 'alertCircle' },
  warning: { label: 'Warning', icon: 'alertTriangle' },
  caution: { label: 'Caution', icon: 'flame' },
};

function renderCalloutHtml(rawKind, bodyLines) {
  const key = String(rawKind || 'note').toLowerCase();
  const meta = CALLOUT_META[key] || CALLOUT_META.note;
  const icon = typeof lucideSvg === 'function' ? lucideSvg(meta.icon, 15) : '';
  const bodyHtml = bodyLines.map((l) => renderInlineMd(l)).join('<br>');
  return `<div class="rs-callout rs-callout-${key}">`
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
  function buildLevel(baseIndent, kind) {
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
      if (it.indent > baseIndent) {
        out += buildLevel(it.indent, it.kind);
        continue;
      }
      idx++;
      let liInner = it.kind === 'task'
        ? `<input type="checkbox" disabled ${it.checked ? 'checked' : ''}><span class="rs-task-text">${it.checked ? `<del>${renderInlineMd(it.text)}</del>` : renderInlineMd(it.text)}</span>`
        : renderInlineMd(it.text);
      while (idx < items.length && items[idx].indent > baseIndent) {
        liInner += buildLevel(items[idx].indent, items[idx].kind);
      }
      out += `<li>${liInner}</li>`;
    }
    out += `</${tag}>`;
    return out;
  }
  let html = '';
  while (idx < items.length) {
    html += buildLevel(items[idx].indent, items[idx].kind);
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
