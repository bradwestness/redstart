function safeUrl(raw) {
  let u = String(raw || '').trim();
  if (u.startsWith('<') && u.endsWith('>') && u.length >= 2) u = u.slice(1, -1).trim();
  if (!u || /[\x00-\x1f\s]/.test(u)) return '';
  return /^(https?:|mailto:|data:image\/(png|jpeg|jpg|gif|webp);base64,)/i.test(u) ? u : '';
}

function safeFileUrl(raw) {
  let u = String(raw || '').trim();
  const br = u.startsWith('<') && u.endsWith('>') && u.length >= 2;
  if (br) u = u.slice(1, -1).trim();
  if (!u || (br ? /[\x00-\x1f\r\n<>]/.test(u) : /[\x00-\x1f\s]/.test(u))) return '';
  return /^file:\/\/\//i.test(u) ? u : '';
}

const DOWNLOADABLE_ARTIFACT_RE = /\.(?:aab|apk|zip|tar|gz|tgz|xz|bz2|7z|rar|pdf|dmg|pkg|deb|rpm|exe|msi|appimage|wasm|bin|so|dylib|dll|jar|whl|csv|xlsx|docx|pptx|mp3|mp4|mov|wav|ogg|flac)$/i;

function isDownloadableArtifactPath(rawPath) {
  const clean = String(rawPath || '').split('#')[0].split('?')[0].trim();
  return DOWNLOADABLE_ARTIFACT_RE.test(clean);
}

function formatFileHrefDisplayPath(fileHref) {
  let stripped = String(fileHref || '').replace(/^file:\/\//i, '').split('#')[0].split('?')[0];
  try { stripped = decodeURIComponent(stripped); } catch {}
  return stripped || String(fileHref || '');
}

function renderInlineMd(s) {
  const tokens = [];
  const plainTokens = [];
  const stash = (html, plain = '') => {
    const idx = tokens.length;
    tokens.push(html);
    plainTokens.push(plain);
    return `\u0000T${idx}\u0000`;
  };
  const renderLabelHtml = (label) =>
    escapeHtml(label).replace(/\u0000T(\d+)\u0000/g, (_, i) => tokens[Number(i)] || '');
  const renderPlainText = (text) =>
    text.replace(/\u0000T(\d+)\u0000/g, (_, i) => plainTokens[Number(i)] || '');
  let raw = String(s || '').replace(/\u0000/g, '');
  // Extract code spans (multi-backtick first per CommonMark), inline LaTeX math,
  // images, and links into inert placeholders BEFORE emphasis formatting
  // so link/image/emphasis passes can never nest into or break HTML attributes.
  raw = raw.replace(/``([\s\S]+?)``/g, (_, code) => {
    const inner = (code.length >= 2 && code.startsWith(' ') && code.endsWith(' ') && code.trim().length > 0)
      ? code.slice(1, -1)
      : code;
    return stash(`<code>${escapeHtml(inner)}</code>`, inner);
  });
  raw = raw.replace(/`([^`]+)`/g, (_, code) => stash(`<code>${escapeHtml(code)}</code>`, code));
  if (typeof renderInlineLatexHtml === 'function') {
    raw = raw.replace(/(^|[^\\$])\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g, (full, pre, expr) => {
      if (/^\d[\d,.]*[kKmMbB]?$/.test(expr.trim())) return full;
      return `${pre}${stash(renderInlineLatexHtml(expr), expr)}`;
    });
  }
  raw = raw.replace(/!\[([^\[\]]*)\]\((<[^>\r\n]+>|[^)\s]+)(?:\s+"[^"]*")?\)/g, (_, alt, url) => {
    const plainAlt = renderPlainText(alt);
    const wsHtml = typeof tryRenderInlineWorkspaceMedia === 'function' ? tryRenderInlineWorkspaceMedia(plainAlt, url) : '';
    if (wsHtml) return stash(wsHtml, plainAlt);
    const safe = safeUrl(url);
    return safe ? stash(`<img src="${escapeHtml(safe)}" alt="${escapeHtml(plainAlt)}" loading="lazy">`, plainAlt) : alt;
  });
  raw = raw.replace(/\[([^\[\]]+)\]\((<[^>\r\n]+>|[^)\s]+)\)/g, (_, label, url) => {
    if (/\u0000T(\d+)\u0000/.test(label) && renderLabelHtml(label).includes('rs-ws-media-card')) return label;
    const fileHref = safeFileUrl(url);
    if (fileHref) {
      const isArtifact = isDownloadableArtifactPath(fileHref);
      const cls = isArtifact ? 'rs-file-link is-download' : 'rs-file-link';
      const icon = typeof lucideSvg === 'function' ? lucideSvg(isArtifact ? 'download' : 'file', 13) : '';
      const targetPath = formatFileHrefDisplayPath(fileHref);
      const tip = isArtifact ? `Download from host: ${targetPath}` : `Open from host: ${targetPath}`;
      return stash(`<a href="#" class="${cls}" data-file-href="${escapeHtml(fileHref)}" title="${escapeHtml(tip)}">${icon}<span>${renderLabelHtml(label)}</span></a>`, renderPlainText(label));
    }
    const safe = safeUrl(url);
    return safe
      ? stash(`<a href="${escapeHtml(safe)}" target="_blank" rel="noopener noreferrer">${renderLabelHtml(label)}</a>`, renderPlainText(label))
      : label;
  });
  let out = escapeHtml(raw);
  out = out.replace(/\*\*\*([^*]+)\*\*\*/g, '<strong><em>$1</em></strong>');
  out = out.replace(/\*\*([^*]+)\*\*\*/g, '<strong>$1</strong>*');
  out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  out = out.replace(/__([^_]+)__/g, '<strong>$1</strong>');
  out = out.replace(/~~([^~]+)~~/g, '<del>$1</del>');
  out = out.replace(/\*([^*]+)\*/g, '<em>$1</em>');
  return out.replace(/\u0000T(\d+)\u0000/g, (_, i) => tokens[Number(i)] || '');
}

function splitTableCells(line) {
  let s = line.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|')) s = s.slice(0, -1);
  return s.split('|').map((c) => c.trim());
}

function looksLikeUnifiedDiff(code) {
  const lines = String(code || '').split('\n');
  const limit = Math.min(lines.length, 20);
  let hasMinus = false;
  let hasPlus = false;
  for (let i = 0; i < limit; i++) {
    const line = lines[i].endsWith('\r') ? lines[i].slice(0, -1) : lines[i];
    if (/^@{2,} /.test(line)) return true;
    if (line.startsWith('--- ')) hasMinus = true;
    if (line.startsWith('+++ ')) hasPlus = true;
  }
  return hasMinus && hasPlus;
}

function highlightDiffHtml(diff, highlight = null) {
  if (highlight && typeof renderSemanticBlockHtml === 'function') {
    return renderSemanticBlockHtml(diff, highlight, true);
  }
  const lines = String(diff || '').split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  const roles = typeof classifyDiffLineRoles === 'function' ? classifyDiffLineRoles(lines) : null;
  return lines.map((line, idx) => {
    let cls = '';
    if (roles) {
      const r = roles[idx];
      if (r === 'add' || r === 'del' || r === 'hunk') cls = r;
    } else if (line.startsWith('+') && !line.startsWith('+++ ')) cls = 'add';
    else if (line.startsWith('-') && !line.startsWith('--- ')) cls = 'del';
    else if (line.startsWith('@@')) cls = 'hunk';
    return `<span class="rs-diff-line ${cls}">${escapeHtml(line || ' ')}</span>`;
  }).join('');
}

function renderCodeCard(lang, code, closed = true, precomputedHighlight = null, isDiffOverride = null) {
  const cleanLang = (lang || '').trim().toLowerCase();
  const isDiff = typeof isDiffOverride === 'boolean'
    ? isDiffOverride
    : (cleanLang === 'diff' || cleanLang === 'patch' || (!cleanLang && looksLikeUnifiedDiff(code)));
  const resolvedHl = precomputedHighlight
    || (closed && typeof getCachedHostHighlight === 'function'
      ? getCachedHostHighlight(code, cleanLang, '', isDiff)
      : null);
  const bodyHtml = isDiff
    ? `<pre style="padding:0.45rem 0;">${highlightDiffHtml(code, resolvedHl)}</pre>`
    : `<pre><code>${resolvedHl && typeof renderSemanticBlockHtml === 'function' ? renderSemanticBlockHtml(code, resolvedHl, false) : escapeHtml(code)}</code></pre>`;
  const encoded = typeof safeEncodeURIComponent === 'function' ? safeEncodeURIComponent(code) : encodeURIComponent(code);
  const displayLang = cleanLang
    || (resolvedHl && resolvedHl.language && resolvedHl.language !== 'Plain Text' && resolvedHl.language !== 'Code'
      ? resolvedHl.language.toLowerCase()
      : (isDiff ? 'diff' : 'code'));
  const pendingAttr = resolvedHl ? '0' : '1';
  return `<div class="rs-code-card" data-hl-lang="${escapeHtml(cleanLang)}" data-hl-diff="${isDiff ? '1' : '0'}" data-hl-complete="${closed ? '1' : '0'}" data-hl-pending="${pendingAttr}"><div class="rs-code-hdr"><span>${escapeHtml(displayLang)}</span><button type="button" class="rs-mini-icon-btn rs-copy-code" data-code="${encoded}" title="Copy code">${lucideSvg('copy', 13)}</button></div>${bodyHtml}</div>`;
}

function isTableSep(line) {
  return /^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?$/.test((line || '').trim());
}

function renderMarkdown(md, isStreaming = false) {
  const lines = String(md || '').split('\n');
  let html = '';
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      const fence = trimmed.startsWith('```') ? '```' : '~~~';
      const lang = trimmed.slice(3).trim();
      const code = [];
      let closed = false;
      i++;
      while (i < lines.length && !lines[i].trimStart().startsWith(fence)) {
        code.push(lines[i]);
        i++;
      }
      if (i < lines.length) {
        closed = true;
        i++;
      }
      const langLower = lang.toLowerCase();
      if ((langLower === 'mermaid' || langLower === 'svg') && typeof renderSvgCardHtml === 'function') {
        html += renderSvgCardHtml(langLower, code.join('\n'), closed || !isStreaming);
      } else {
        html += renderCodeCard(lang, code.join('\n'), closed || !isStreaming);
      }
      continue;
    }
    if ((trimmed.startsWith('![') || trimmed.startsWith('[![')) && typeof tryRenderStandaloneWorkspaceMedia === 'function') {
      const mediaHtml = tryRenderStandaloneWorkspaceMedia(trimmed);
      if (mediaHtml) { html += mediaHtml; i++; continue; }
    }
    if (trimmed.startsWith('$$') && typeof renderSvgCardHtml === 'function') {
      if (trimmed.length > 4 && trimmed.endsWith('$$')) {
        html += renderSvgCardHtml('math', trimmed.slice(2, -2).trim(), true);
        i++;
        continue;
      }
      const mathLines = [];
      const firstRest = trimmed.slice(2).trim();
      if (firstRest) mathLines.push(firstRest);
      let closed = false;
      i++;
      while (i < lines.length) {
        const curTrim = lines[i].trim();
        if (curTrim === '$$' || (curTrim.endsWith('$$') && curTrim.length > 2)) {
          if (curTrim.length > 2) mathLines.push(curTrim.slice(0, -2).trim());
          closed = true;
          i++;
          break;
        }
        mathLines.push(lines[i++]);
      }
      html += renderSvgCardHtml('math', mathLines.join('\n').trim(), closed);
      continue;
    }
    if (line.includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1])) {
      const headers = splitTableCells(line);
      const aligns = splitTableCells(lines[i + 1]).map((c) => (c.startsWith(':') && c.endsWith(':') ? 'center' : (c.endsWith(':') ? 'right' : 'left')));
      i += 2;
      const rows = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        rows.push(splitTableCells(lines[i]));
        i++;
      }
      html += '<div class="rs-table-wrap" style="overflow-x:auto"><table><thead><tr>' +
        headers.map((h, c) => `<th style="text-align:${aligns[c] || 'left'}">${renderInlineMd(h)}</th>`).join('') +
        '</tr></thead><tbody>' +
        rows.map((r) => '<tr>' + headers.map((_, c) => `<td style="text-align:${aligns[c] || 'left'}">${renderInlineMd(r[c] || '')}</td>`).join('') + '</tr>').join('') +
        '</tbody></table></div>';
      continue;
    }
    if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) {
      html += '<hr>';
      i++;
      continue;
    }
    if (trimmed.startsWith('>')) {
      const rawQ = [];
      while (i < lines.length && lines[i].trimStart().startsWith('>')) {
        rawQ.push(lines[i].trimStart().replace(/^>\s?/, ''));
        i++;
      }
      const calloutM = rawQ.length > 0
        ? rawQ[0].trim().match(/^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*$/i)
        : null;
      if (calloutM && typeof renderCalloutHtml === 'function') {
        html += renderCalloutHtml(calloutM[1], rawQ.slice(1));
      } else {
        html += `<blockquote>${rawQ.map(renderInlineMd).join('<br>')}</blockquote>`;
      }
      continue;
    }
    const hm = trimmed.match(/^(#{1,6})\s+(.*)$/);
    if (hm) {
      const lvl = hm[1].length;
      html += `<h${lvl} style="margin:0.4rem 0">${renderInlineMd(hm[2])}</h${lvl}>`;
      i++;
      continue;
    }
    if (typeof collectAndRenderList === 'function') {
      const listRes = collectAndRenderList(lines, i);
      if (listRes) {
        html += listRes.html;
        i = listRes.nextIdx;
        continue;
      }
    }
    if (!trimmed) {
      i++;
      continue;
    }
    const para = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !lines[i].trim().startsWith('```') &&
      !lines[i].trim().startsWith('~~~') &&
      !(typeof renderSvgCardHtml === 'function' && lines[i].trim().startsWith('$$')) &&
      !lines[i].trim().startsWith('>') &&
      !/^#{1,6}\s+/.test(lines[i].trim()) &&
      !(typeof parseListLine === 'function' && parseListLine(lines[i])) &&
      !(typeof isStandaloneWorkspaceMediaLine === 'function' && isStandaloneWorkspaceMediaLine(lines[i])) &&
      !/^(?:[-*_]\s*){3,}$/.test(lines[i].trim()) &&
      !(lines[i].includes('|') && i + 1 < lines.length && isTableSep(lines[i + 1]))
    ) {
      para.push(renderInlineMd(lines[i]));
      i++;
    }
    if (para.length) {
      html += `<p>${para.join('<br>')}</p>`;
    } else {
      html += `<p>${renderInlineMd(lines[i])}</p>`;
      i++;
    }
  }
  return html;
}

function wireCopyCodeButtons(root) {
  root.querySelectorAll('.rs-copy-code').forEach((btn) => {
    btn.onclick = () => {
      navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || '')).catch(() => {});
      btn.innerHTML = lucideSvg('check', 13);
      setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
    };
  });
  if (typeof hydrateSvgCards === 'function') hydrateSvgCards(root);
  if (typeof hydrateCodeCards === 'function') hydrateCodeCards(root);
  if (typeof hydrateWorkspaceMedia === 'function') hydrateWorkspaceMedia(root);
}

function markStreamBlockIn(el) {
  el.classList.add('rs-stream-block-in');
  el.addEventListener('animationend', () => el.classList.remove('rs-stream-block-in'), { once: true });
}

const setInlineHtmlSafe = (el, html) => (typeof replaceInnerHtmlPreservingMedia === 'function' ? replaceInnerHtmlPreservingMedia(el, html) : (el.innerHTML = html));
const replaceChildSafe = (parent, cur, next, hydrate = true) => {
  if (cur) { if (typeof teardownMediaElements === 'function') teardownMediaElements(cur); cur.replaceWith(next); }
  else parent.appendChild(next);
  if (hydrate && typeof hydrateWorkspaceMedia === 'function') hydrateWorkspaceMedia(next);
};
const removeChildSafe = (node) => { if (typeof teardownMediaElements === 'function') teardownMediaElements(node); node.remove(); };

function patchStreamingInlineElement(cur, nextEl, isStreaming) {
  const nextInner = nextEl.innerHTML;
  const prevInner = cur._rsPlainHtml != null ? cur._rsPlainHtml : cur.innerHTML;
  if (prevInner === nextInner) {
    if (!isStreaming && cur._rsHasTokenFades) {
      setInlineHtmlSafe(cur, nextInner);
      cur._rsHasTokenFades = false;
    }
    return;
  }
  if (isStreaming && nextInner.startsWith(prevInner) && nextInner.length > prevInner.length) {
    const tailHtml = nextInner.slice(prevInner.length);
    if (tailHtml && !/[<>]/.test(tailHtml) && !/&[^;\s]*$/.test(prevInner.slice(-16))) {
      const span = document.createElement('span');
      span.className = 'rs-token-fade';
      span.innerHTML = tailHtml;
      cur.appendChild(span);
      cur._rsPlainHtml = nextInner;
      cur._rsHtml = nextEl.outerHTML;
      cur._rsHasTokenFades = true;
      return;
    }
  }
  const prevTextLen = (cur.textContent || '').length;
  setInlineHtmlSafe(cur, nextInner);
  cur._rsPlainHtml = nextInner;
  cur._rsHtml = nextEl.outerHTML;
  cur._rsHasTokenFades = false;
  if (isStreaming) {
    const last = cur.lastChild;
    const added = (cur.textContent || '').length - prevTextLen;
    if (last && last.nodeType === 3 && added > 0 && last.nodeValue) {
      const val = last.nodeValue;
      const cut = Math.max(0, val.length - added);
      const before = val.slice(0, cut);
      const fresh = val.slice(cut);
      if (fresh) {
        if (before) last.nodeValue = before;
        else last.remove();
        const span = document.createElement('span');
        span.className = 'rs-token-fade';
        span.textContent = fresh;
        cur.appendChild(span);
        cur._rsHasTokenFades = true;
      }
    }
  }
}

function patchListInPlace(cur, nextEl, isStreaming, animateNew) {
  if (cur.className !== nextEl.className) cur.className = nextEl.className;
  if (nextEl.hasAttribute('start')) cur.setAttribute('start', nextEl.getAttribute('start'));
  else cur.removeAttribute('start');
  const nextItems = Array.from(nextEl.children);
  const prevCount = cur.children.length;
  nextItems.forEach((nextLi, idx) => {
    const curLi = cur.children[idx];
    if (curLi && curLi.tagName === nextLi.tagName) {
      patchStreamingInlineElement(curLi, nextLi, isStreaming);
      return;
    }
    nextLi._rsPlainHtml = nextLi.innerHTML;
    nextLi._rsHtml = nextLi.outerHTML;
    if (animateNew && idx >= prevCount) markStreamBlockIn(nextLi);
    replaceChildSafe(cur, curLi, nextLi);
  });
  while (cur.children.length > nextItems.length) removeChildSafe(cur.lastElementChild);
  cur._rsHtml = nextEl.outerHTML;
}

function patchCodeCardInPlace(curCard, nextCard) {
  const curPre = curCard.querySelector('pre');
  const nextPre = nextCard.querySelector('pre');
  const curHdrSpan = curCard.querySelector('.rs-code-hdr > span');
  const nextHdrSpan = nextCard.querySelector('.rs-code-hdr > span');
  const curCopy = curCard.querySelector('.rs-copy-code');
  const nextCopy = nextCard.querySelector('.rs-copy-code');
  if (!curPre || !nextPre) return false;
  const prevEncoded = curCopy ? (curCopy.dataset.code || '') : '';
  const nextEncoded = nextCopy ? (nextCopy.dataset.code || '') : '';
  const codeChanged = prevEncoded !== nextEncoded || curCard.dataset.hlLang !== nextCard.dataset.hlLang || curCard.dataset.hlDiff !== nextCard.dataset.hlDiff;
  curCard.dataset.hlLang = nextCard.dataset.hlLang || '';
  curCard.dataset.hlDiff = nextCard.dataset.hlDiff || '0';
  curCard.dataset.hlComplete = nextCard.dataset.hlComplete || '1';
  if (curCopy && nextCopy) curCopy.dataset.code = nextEncoded;
  if (codeChanged || curCard.dataset.hlPending !== '0') {
    if (curHdrSpan && nextHdrSpan && curHdrSpan.textContent !== nextHdrSpan.textContent) {
      curHdrSpan.textContent = nextHdrSpan.textContent;
    }
    curCard.dataset.hlPending = nextCard.dataset.hlPending || '1';
    if (codeChanged) {
      delete curCard._rsHlKey;
      delete curCard._rsHlReqKey;
    }
    if (curPre.innerHTML !== nextPre.innerHTML) curPre.innerHTML = nextPre.innerHTML;
  }
  curCard._rsHtml = nextCard.outerHTML;
  if (typeof hydrateCodeCards === 'function') hydrateCodeCards(curCard);
  return true;
}

function patchMarkdownBlocksInPlace(body, markdown, isStreaming, animateNewBlocks) {
  const tpl = document.createElement('template');
  tpl.innerHTML = renderMarkdown(markdown, Boolean(isStreaming));
  const nextChildren = Array.from(tpl.content.children);
  const prevCount = body.children.length;
  const shouldAnimate = Boolean(animateNewBlocks);

  nextChildren.forEach((nextEl, i) => {
    const nextHtml = nextEl.outerHTML;
    const cur = body.children[i];
    const isInlineBlock = nextEl.tagName === 'P' || nextEl.tagName === 'BLOCKQUOTE' || /^H[1-6]$/.test(nextEl.tagName);
    const isListBlock = nextEl.tagName === 'UL' || nextEl.tagName === 'OL';
    if (cur && cur._rsHtml === nextHtml && (!cur._rsHasTokenFades || isStreaming)) {
      if (!isStreaming && isListBlock) {
        Array.from(cur.children).forEach((li) => {
          if (li._rsHasTokenFades && li._rsPlainHtml != null) {
            setInlineHtmlSafe(li, li._rsPlainHtml);
            li._rsHasTokenFades = false;
          }
        });
      }
      return;
    }
    if (cur && cur.tagName === nextEl.tagName && isInlineBlock) {
      patchStreamingInlineElement(cur, nextEl, isStreaming);
      return;
    }
    if (cur && cur.tagName === nextEl.tagName && isListBlock) {
      patchListInPlace(cur, nextEl, isStreaming, shouldAnimate);
      return;
    }
    if (cur && cur.classList.contains('rs-table-wrap') && nextEl.classList.contains('rs-table-wrap') && typeof patchTableInPlace === 'function') {
      if (patchTableInPlace(cur, nextEl, shouldAnimate)) return;
    }
    if (cur && cur.classList.contains('rs-callout') && nextEl.classList.contains('rs-callout') && typeof patchCalloutInPlace === 'function') {
      if (patchCalloutInPlace(cur, nextEl, isStreaming)) return;
    }
    if (cur && cur.classList.contains('rs-ws-media-card') && nextEl.classList.contains('rs-ws-media-card') && typeof patchWorkspaceMediaCardInPlace === 'function') {
      if (patchWorkspaceMediaCardInPlace(cur, nextEl)) return;
    }
    if (cur && cur.classList.contains('rs-svg-card') && nextEl.classList.contains('rs-svg-card') && typeof patchSvgCardInPlace === 'function') {
      if (patchSvgCardInPlace(cur, nextEl)) return;
    }
    if (cur && cur.classList.contains('rs-code-card') && nextEl.classList.contains('rs-code-card')
      && !cur.classList.contains('rs-svg-card') && !nextEl.classList.contains('rs-svg-card')) {
      if (patchCodeCardInPlace(cur, nextEl)) return;
    }
    nextEl._rsPlainHtml = nextEl.innerHTML;
    nextEl._rsHtml = nextHtml;
    if (typeof initMarkdownBlockPlainHtml === 'function') initMarkdownBlockPlainHtml(nextEl);
    if (shouldAnimate && (i >= prevCount || (prevCount === 0 && isStreaming))) markStreamBlockIn(nextEl);
    replaceChildSafe(body, cur, nextEl, false);
    wireCopyCodeButtons(nextEl);
  });
  while (body.children.length > nextChildren.length) removeChildSafe(body.lastElementChild);
}
