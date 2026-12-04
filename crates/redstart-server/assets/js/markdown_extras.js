const SVG_CACHE_MAX_ENTRIES = 64;
const SVG_CACHE_MAX_BYTES = 4 * 1024 * 1024;
const SVG_ERR_CACHE_MAX = 64;
const MAX_SVG_RESPONSE_BYTES = 256 * 1024;
const MAX_SVG_SOURCE_CHARS = 32 * 1024;
const MAX_LIST_DEPTH = 8;

const svgDataCache = new Map();
let svgDataCacheBytes = 0;
const svgErrCache = new Set();
const svgInFlight = new Map();

function safeEncodeURIComponent(raw) {
  const s = String(raw || '');
  try {
    return encodeURIComponent(typeof s.toWellFormed === 'function' ? s.toWellFormed() : s);
  } catch {
    return encodeURIComponent(s.replace(/[\uD800-\uDFFF]/g, '\uFFFD'));
  }
}

function currentSvgTheme() {
  if (typeof document === 'undefined' || !document.documentElement) return 'dark';
  return document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
}

function getSvgCacheEntry(key) {
  if (!svgDataCache.has(key)) return null;
  const val = svgDataCache.get(key);
  svgDataCache.delete(key);
  svgDataCache.set(key, val);
  return val;
}

function putSvgCacheEntry(key, dataUrl) {
  if (svgDataCache.has(key)) {
    svgDataCacheBytes -= svgDataCache.get(key).length;
    svgDataCache.delete(key);
  }
  if (dataUrl.length > SVG_CACHE_MAX_BYTES) return;
  while (svgDataCache.size >= SVG_CACHE_MAX_ENTRIES || svgDataCacheBytes + dataUrl.length > SVG_CACHE_MAX_BYTES) {
    const oldestKey = svgDataCache.keys().next().value;
    if (oldestKey === undefined) break;
    svgDataCacheBytes -= svgDataCache.get(oldestKey).length;
    svgDataCache.delete(oldestKey);
  }
  svgDataCache.set(key, dataUrl);
  svgDataCacheBytes += dataUrl.length;
}

function putSvgErrEntry(key) {
  if (svgErrCache.has(key)) return;
  if (svgErrCache.size >= SVG_ERR_CACHE_MAX) {
    const oldest = svgErrCache.values().next().value;
    if (oldest !== undefined) svgErrCache.delete(oldest);
  }
  svgErrCache.add(key);
}

function currentSvgMaxWidth() {
  if (typeof window === 'undefined') return 900;
  const tl = typeof document !== 'undefined' ? document.getElementById('rs-timeline') : null;
  const w = (tl && tl.clientWidth > 120 ? tl.clientWidth - 48 : window.innerWidth - 48);
  return Math.max(280, Math.min(1200, Math.round(w / 80) * 80));
}

function normalizeSvgKind(kind) {
  if (kind === 'math') return 'math';
  if (kind === 'svg') return 'svg';
  return 'mermaid';
}

function svgAltText(kind) {
  if (kind === 'math') return 'Rendered math equation';
  if (kind === 'svg') return 'Rendered SVG graphic';
  return 'Rendered Mermaid diagram';
}

async function requestRenderedSvg(kind, source, theme, maxWidth) {
  if (!source || source.length > MAX_SVG_SOURCE_CHARS) return null;
  const cleanKind = normalizeSvgKind(kind);
  const wHint = cleanKind === 'mermaid' ? (maxWidth || currentSvgMaxWidth()) : 0;
  const key = `${cleanKind}:${theme}:${wHint}:${source}`;
  const cached = getSvgCacheEntry(key);
  if (cached) return cached;
  if (svgErrCache.has(key)) return null;
  if (svgInFlight.has(key)) return svgInFlight.get(key);
  const promise = (async () => {
    try {
      const payload = { kind: cleanKind, source, theme };
      if (wHint > 0) payload.max_width = wHint;
      const res = await fetch(`${basePrefix}/api/render/svg`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...authHeaders() },
        body: JSON.stringify(payload),
      });
      if (!res.ok) {
        if (res.status === 422 || res.status === 413 || res.status === 400) {
          putSvgErrEntry(key);
        }
        return null;
      }
      const ct = (res.headers.get('Content-Type') || '').toLowerCase();
      if (!ct.startsWith('image/svg+xml')) {
        putSvgErrEntry(key);
        return null;
      }
      const rawText = await res.text();
      if (!rawText || rawText.length > MAX_SVG_RESPONSE_BYTES || !rawText.trimStart().startsWith('<svg')) {
        putSvgErrEntry(key);
        return null;
      }
      // Opaque data: URI guarantees null origin even if opened in a new tab and avoids Blob revocation leaks.
      const dataUrl = `data:image/svg+xml;charset=utf-8,${safeEncodeURIComponent(rawText)}`;
      putSvgCacheEntry(key, dataUrl);
      return dataUrl;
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
  const cleanKind = normalizeSvgKind(kind);
  const encoded = safeEncodeURIComponent(source || '');
  const alt = svgAltText(cleanKind);
  const copyIcon = typeof lucideSvg === 'function' ? lucideSvg('copy', 13) : '';
  const codeBody = typeof highlightLine === 'function'
    ? String(source || '').split('\n').map(highlightLine).join('\n')
    : escapeHtml(source || '');
  return `<div class="rs-code-card rs-svg-card" data-svg-kind="${cleanKind}" data-svg-source="${encoded}" data-svg-complete="${isComplete ? '1' : '0'}">`
    + `<div class="rs-code-hdr"><span class="rs-svg-kind-lbl">${cleanKind}</span>`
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
  const img = card.querySelector('.rs-rendered-svg');
  if (img && !img._rsErrWired) {
    img._rsErrWired = true;
    img.onerror = () => {
      card.dataset.svgReady = '0';
      applySvgCardView(card);
    };
  }
  if (card.dataset.svgComplete !== '1') {
    delete card._rsSvgKey;
    card.dataset.svgReady = '0';
    applySvgCardView(card);
    return;
  }
  const kind = normalizeSvgKind(card.dataset.svgKind);
  let source = '';
  try { source = decodeURIComponent(card.dataset.svgSource || ''); } catch { source = ''; }
  if (!source.trim() || source.length > MAX_SVG_SOURCE_CHARS) return;
  const theme = currentSvgTheme();
  const maxWidth = kind === 'mermaid' ? currentSvgMaxWidth() : 0;
  const reqKey = `${kind}:${theme}:${maxWidth}:${source}`;
  if (!forceRefresh && card._rsSvgKey === reqKey) {
    applySvgCardView(card);
    return;
  }
  card._rsSvgKey = reqKey;
  requestRenderedSvg(kind, source, theme, maxWidth).then((dataUrl) => {
    if (!card.isConnected || card._rsSvgKey !== reqKey) return;
    const targetImg = card.querySelector('.rs-rendered-svg');
    if (dataUrl && targetImg) {
      targetImg.src = dataUrl;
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
  const nextKind = normalizeSvgKind(nextCard.dataset.svgKind);
  curCard.dataset.svgKind = nextKind;
  curCard.dataset.svgSource = nextCard.dataset.svgSource || '';
  curCard.dataset.svgComplete = nextCard.dataset.svgComplete || '0';
  const hdrSpan = curCard.querySelector('.rs-svg-kind-lbl');
  if (hdrSpan && hdrSpan.textContent !== nextKind) hdrSpan.textContent = nextKind;
  const img = curCard.querySelector('.rs-rendered-svg');
  if (img) img.alt = svgAltText(nextKind);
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
