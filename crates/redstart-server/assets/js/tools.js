function formatJsonAsKv(val, indent = 0) {
  if (indent > 6) return String(val);
  const pad = '  '.repeat(indent);
  if (Array.isArray(val)) {
    if (!val.length) return `${pad}[]`;
    return val.slice(0, 24).map((item) => {
      if (item && typeof item === 'object' && !Array.isArray(item)) {
        const entries = Object.entries(item);
        if (!entries.length) return `${pad}- {}`;
        return entries.map(([k, v], idx) => {
          const pfx = idx === 0 ? `${pad}- ` : `${pad}  `;
          if (v && typeof v === 'object') return `${pfx}${k}:\n${formatJsonAsKv(v, indent + 2)}`;
          return `${pfx}${k}: ${v == null ? 'null' : String(v)}`;
        }).join('\n');
      }
      return `${pad}- ${item == null ? 'null' : String(item)}`;
    }).join('\n');
  }
  if (val && typeof val === 'object') {
    const entries = Object.entries(val);
    if (!entries.length) return `${pad}{}`;
    return entries.map(([k, v]) => {
      if (v && typeof v === 'object') {
        if (Array.isArray(v) && !v.length) return `${pad}${k}: []`;
        if (!Array.isArray(v) && !Object.keys(v).length) return `${pad}${k}: {}`;
        return `${pad}${k}:\n${formatJsonAsKv(v, indent + 1)}`;
      }
      const s = v == null ? 'null' : String(v);
      if (s.includes('\n')) {
        const sub = s.split('\n').slice(0, 20).map((l) => `${pad}  ${l}`).join('\n');
        return `${pad}${k}:\n${sub}`;
      }
      return `${pad}${k}: ${s}`;
    }).join('\n');
  }
  return String(val);
}

function isAskQuestionTitle(title) {
  const low = String(title || '').trim().toLowerCase();
  return low.includes('ask_question') || low.includes('ask_user_question') || low.includes('askuserquestion') || low.includes('request_user_input') || low === 'question' || low === 'run question';
}

function parseAskQuestionTool(title, rawObj, uiCard = null) {
  if (uiCard && uiCard.cardType === 'ask_question' && Array.isArray(uiCard.questions) && uiCard.questions.length) {
    return uiCard.questions;
  }
  const obj = (rawObj && typeof rawObj === 'object' && !Array.isArray(rawObj)) ? rawObj : null;
  if (!obj || !Array.isArray(obj.questions) || !obj.questions.length) return null;
  if (!isAskQuestionTitle(title) && !obj.questions[0].question) return null;
  const out = obj.questions
    .filter((q) => q && typeof q.question === 'string' && q.question.trim())
    .map((q) => ({
      question: q.question.trim(),
      header: q.header || '',
      multiSelect: Boolean(q.is_multi_select || q.multiSelect || q.multi_select || q.multiple),
      options: (Array.isArray(q.options) ? q.options : []).map((o) => {
        if (typeof o === 'string') return { label: o, description: '' };
        if (o && typeof o === 'object') return { label: String(o.label || o.name || ''), description: String(o.description || '') };
        return null;
      }).filter((o) => o && o.label),
    }));
  return out.length ? out : null;
}

function renderChecklistStepsHtml(steps) {
  const done = steps.filter((s) => s.status === 'done' || s.status === 'completed').length;
  const badgeColor = done === steps.length ? '#4ade80' : 'var(--rs-accent)';
  const rows = steps.map((s) => {
    const st = String(s.status || 'pending').toLowerCase();
    const mark = (st === 'done' || st === 'completed')
      ? `<span style="color:#4ade80;display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('check', 13)}</span>`
      : (st === 'in_progress'
        ? `<span style="color:var(--rs-accent);display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('chevronRight', 13)}</span>`
        : (st === 'failed'
          ? `<span style="color:#f87171;display:inline-flex;align-items:center;margin-top:0.12rem;flex-shrink:0;">${lucideSvg('x', 13)}</span>`
          : `<span class="rs-muted" style="display:inline-flex;align-items:center;margin-top:0.18rem;flex-shrink:0;">${lucideSvg('circle', 11)}</span>`));
    return `<div style="display:flex;gap:0.45rem;align-items:flex-start;padding:0.12rem 0;">${mark}<span>${escapeHtml(s.content || s.title || s.step || s.description)}</span></div>`;
  }).join('');
  return {
    badgeHtml: `<span class="rs-mono" style="font-size:0.72rem;color:${badgeColor};">${done}/${steps.length}</span>`,
    bodyHtml: `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${rows}</div>`,
  };
}

function renderWellKnownOrDetail(title, detail, rawObj, uiCard = null) {
  if (uiCard && typeof uiCard === 'object') {
    if (uiCard.cardType === 'checklist' && Array.isArray(uiCard.steps) && uiCard.steps.length) {
      return renderChecklistStepsHtml(uiCard.steps);
    }
    if (uiCard.cardType === 'plan_approval' && uiCard.summary) {
      return {
        badgeHtml: '<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">Plan ready</span>',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;white-space:pre-wrap;">${escapeHtml(uiCard.summary)}</div>`,
      };
    }
    if (['subagent', 'web_search', 'web_fetch', 'memory'].includes(uiCard.cardType)) {
      const pills = (uiCard.pills || []).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
      const badge = uiCard.badge ? `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(uiCard.badge)}</span>` : '';
      return {
        badgeHtml: badge,
        bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;">${pills ? `<div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div>` : ''}${uiCard.summary ? `<div style="white-space:pre-wrap;">${escapeHtml(uiCard.summary)}</div>` : ''}</div>`,
      };
    }
  }
  const low = String(title || '').toLowerCase();
  const obj = (rawObj && typeof rawObj === 'object' && !Array.isArray(rawObj)) ? rawObj : null;
  if (obj && (Array.isArray(obj.steps) || Array.isArray(obj.todos) || Array.isArray(obj.plan))) {
    const steps = (obj.steps || obj.todos || obj.plan).filter((s) => s && (s.title || s.content || s.step || s.description));
    if (steps.length) return renderChecklistStepsHtml(steps);
  }
  if (obj && (low.includes('invoke_subagent') || low.includes('subagent') || low === 'run agent' || low === 'run task')) {
    const role = obj.Role || obj.role || obj.description || '';
    const kind = obj.TypeName || obj.typeName || obj.subagent_type || '';
    const prompt = obj.Prompt || obj.prompt || '';
    if (role || kind || prompt) {
      const pills = [role, kind].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
      return {
        badgeHtml: role ? `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(String(role).slice(0, 22))}</span>` : '',
        bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.35rem;font-size:0.82rem;">${pills ? `<div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div>` : ''}${prompt ? `<div class="rs-muted" style="white-space:pre-wrap;">${escapeHtml(prompt)}</div>` : ''}</div>`,
      };
    }
  }
  if (obj && (low.includes('search_web') || low.includes('web_search') || low.includes('websearch')) && obj.query) {
    const pills = ['Web search', obj.domain ? `site:${obj.domain}` : ''].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
    return {
      badgeHtml: '',
      bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div style="display:flex;gap:0.35rem;">${pills}</div><div>${escapeHtml(obj.query)}</div></div>`,
    };
  }
  if (obj && (low.includes('web_fetch') || low.includes('webfetch') || low.includes('fetch_url')) && (obj.url || obj.prompt)) {
    const pills = ['Web fetch', obj.url ? String(obj.url).slice(0, 48) : ''].filter(Boolean).map((p) => `<span class="rs-branch-pill rs-mono">${escapeHtml(p)}</span>`).join(' ');
    return {
      badgeHtml: '',
      bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div style="display:flex;gap:0.35rem;flex-wrap:wrap;">${pills}</div><div>${escapeHtml(obj.prompt || obj.url)}</div></div>`,
    };
  }
  if (obj && low.includes('save_memory') && (obj.fact || obj.memory || obj.content)) {
    return {
      badgeHtml: '',
      bodyHtml: `<div style="padding:0.45rem 0.65rem;display:flex;flex-direction:column;gap:0.3rem;font-size:0.82rem;"><div><span class="rs-branch-pill rs-mono">Memory</span></div><div>${escapeHtml(obj.fact || obj.memory || obj.content)}</div></div>`,
    };
  }
  if (obj && (low.includes('exitplanmode') || low.includes('exit_plan_mode')) && (obj.plan || obj.summary)) {
    return {
      badgeHtml: '<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">Plan ready</span>',
      bodyHtml: `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;white-space:pre-wrap;">${escapeHtml(obj.plan || obj.summary)}</div>`,
    };
  }
  return {
    badgeHtml: '',
    bodyHtml: detail ? renderToolDetailHtml(detail) : '',
  };
}

function renderToolDetailHtml(detail) {
  const trimmed = String(detail || '').trim();
  if (trimmed.startsWith('--- ') || trimmed.startsWith('diff --git ')) {
    return `<pre>${highlightDiffHtml(detail)}</pre>`;
  }
  const htmlLines = String(detail || '').split('\n').map((line) => {
    const lnMatch = /^(\s*\d+:\s?)(.*)$/.exec(line);
    if (lnMatch) {
      return `<span class="hl-cmt">${escapeHtml(lnMatch[1])}</span>${highlightLine(lnMatch[2])}`;
    }
    const kvMatch = /^(\s*(?:-\s+)?[A-Za-z0-9_.-]+)(:)(\s.*)?$/.exec(line);
    if (kvMatch) {
      return `<span class="hl-kw">${escapeHtml(kvMatch[1])}</span><span>${escapeHtml(kvMatch[2])}</span>${escapeHtml(kvMatch[3] || '')}`;
    }
    return highlightLine(line);
  });
  return `<pre>${htmlLines.join('\n')}</pre>`;
}

function formatToolOutput(raw) {
  if (raw == null) return '';
  if (typeof raw === 'string') {
    const t = raw.trim();
    if ((t.startsWith('{') || t.startsWith('['))) {
      try {
        const parsed = JSON.parse(t);
        if (parsed && typeof parsed === 'object') return formatJsonAsKv(parsed);
      } catch {}
    }
    return raw;
  }
  if (Array.isArray(raw)) {
    if (!raw.length) return '';
    const diffs = raw.filter((c) => c && c.type === 'diff').map((c) => {
      const p = c.path || 'file';
      const oldLines = c.oldText ? String(c.oldText).split('\n').slice(0, 20).map((l) => `-${l}`) : [];
      const newLines = c.newText ? String(c.newText).split('\n').slice(0, 20).map((l) => `+${l}`) : [];
      return [`--- ${p}`, `+++ ${p}`, ...oldLines, ...newLines].join('\n');
    });
    if (diffs.length) return diffs.join('\n');
    const texts = raw.map((c) => (typeof c === 'string' ? c : (c && (c.text || (c.content && c.content.text))))).filter(Boolean);
    if (texts.length) return formatToolOutput(texts.join('\n'));
  }
  if (typeof raw === 'object') {
    if (!Array.isArray(raw) && !Object.keys(raw).length) return '';
    if (typeof raw.output === 'string') return formatToolOutput(raw.output);
    if (typeof raw.stdout === 'string' || typeof raw.stderr === 'string') {
      return [raw.stdout, raw.stderr].filter(Boolean).join('\n');
    }
    if (typeof raw.text === 'string') return formatToolOutput(raw.text);
    return formatJsonAsKv(raw);
  }
  return String(raw);
}

function extractToolDetail(u) {
  if (!u || typeof u !== 'object') return '';
  for (const cand of [u.content, u.rawOutput, u.rawInput]) {
    const out = formatToolOutput(cand);
    if (out && out.trim()) return out;
  }
  return '';
}

function patchToolDetailsNode(d, item, idx, qList, qAnswered, isTopLevel, qSuppressed = false) {
  const detailKey = `tool:${item.toolCallId || idx}`;
  const normStatus = String(item.status || 'in_progress').toLowerCase();
  const effectiveDone = normStatus === 'completed' || Boolean(qAnswered);
  const isFailed = normStatus === 'failed' || normStatus === 'error';
  const isCancelled = normStatus === 'cancelled' || normStatus === 'canceled';
  const icon = effectiveDone
    ? `<span style="color:#4ade80">${lucideSvg('checkCircle', 14)}</span>`
    : (isFailed
      ? `<span style="color:#f87171">${lucideSvg('x', 14)}</span>`
      : (isCancelled
        ? `<span class="rs-muted">${lucideSvg('x', 14)}</span>`
        : `<span style="color:var(--rs-accent)">${lucideSvg('chevronRight', 14)}</span>`));
  const statusPill = isCancelled
    ? '<span class="rs-mono rs-muted" style="font-size:0.7rem;">Cancelled</span>'
    : (isFailed ? '<span class="rs-mono" style="font-size:0.7rem;color:#f87171;">Failed</span>' : '');
  const mediaTarget = resolveToolMediaTarget(item.title, item.kind, item.detail, state.cwd);

  let sum = d.querySelector(':scope > summary');
  if (!sum) {
    sum = document.createElement('summary');
    sum.style.cssText = 'display:flex;align-items:center;gap:0.4rem;';
    d.appendChild(sum);
  }
  d._rsIsTopLevel = Boolean(isTopLevel);
  const ensureToggleBound = () => {
    if (!d._rsToggleBound) {
      d._rsToggleBound = true;
      bindDetailsToggle(d, detailKey, isTopLevel, () => {
        if (typeof d._rsMediaLoader === 'function') d._rsMediaLoader();
      });
    }
  };
  if (mediaTarget) {
    const staleBody = d.querySelector(':scope > .rs-tool-body');
    if (staleBody) staleBody.remove();
    const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(mediaTarget.badgeLabel)}</span>`;
    sum.title = item.title || '';
    sum.innerHTML = `${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(`File ${mediaTarget.fileName}`)}</span>${statusPill}${badgeHtml}`;
    let slot = d.querySelector(':scope > .rs-tool-media-slot');
    if (!slot) {
      slot = document.createElement('div');
      slot.className = 'rs-tool-media-slot';
      slot.style.cssText = 'padding:0.45rem 0.65rem;font-size:0.82rem;';
      slot.innerHTML = '<span class="rs-muted">Expand to load preview…</span>';
      d.appendChild(slot);
    }
    const targetKey = `${mediaTarget.fetchCwd}/${mediaTarget.fetchPath}`;
    d._rsMediaLoader = () => {
      if (d._rsLoadedMediaKey === targetKey) return;
      d._rsLoadedMediaKey = targetKey;
      loadToolMediaPreview(slot, mediaTarget, item.detail || '');
    };
    const wasBound = Boolean(d._rsToggleBound);
    ensureToggleBound();
    if (wasBound && d.open && d._rsLoadedMediaKey !== targetKey) {
      d._rsMediaLoader();
    }
    return;
  }
  const staleSlot = d.querySelector(':scope > .rs-tool-media-slot');
  if (staleSlot) staleSlot.remove();
  delete d._rsMediaLoader;
  delete d._rsLoadedMediaKey;
  let bodyWrap = d.querySelector(':scope > .rs-tool-body');
  if (!bodyWrap) {
    bodyWrap = document.createElement('div');
    bodyWrap.className = 'rs-tool-body';
    d.appendChild(bodyWrap);
  }
  if (qList) {
    const badgeHtml = qAnswered
      ? '<span class="rs-mono" style="font-size:0.72rem;color:#4ade80;">Answered</span>'
      : (qSuppressed ? '<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">Waiting</span>' : '');
    const summaryTitle = qList[0].question || item.title;
    sum.title = summaryTitle || '';
    sum.innerHTML = `${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(summaryTitle)}</span>${badgeHtml}`;
    bodyWrap.innerHTML = `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${qList.map((q) => `<div><strong>${escapeHtml(q.question)}</strong></div>${(q.options || []).map((o) => `<div class="rs-muted">• ${escapeHtml(o.label)}</div>`).join('')}`).join('')}</div>`;
  } else {
    const { badgeHtml, bodyHtml } = renderWellKnownOrDetail(item.title, item.detail, item.rawObj, item.uiCard);
    const compactTitle = typeof formatCompactWebToolTitle === 'function' ? formatCompactWebToolTitle(item.title) : item.title;
    sum.title = item.title || '';
    sum.innerHTML = `${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(compactTitle)}</span>${statusPill}${badgeHtml}`;
    if (bodyWrap._rsHtml !== bodyHtml) {
      bodyWrap._rsHtml = bodyHtml;
      bodyWrap.innerHTML = bodyHtml;
    }
  }
  ensureToggleBound();
}
