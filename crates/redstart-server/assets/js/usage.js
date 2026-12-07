function normalizeRateLimitUtil(raw, isPercent = false) {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw < 0) return null;
  const norm = isPercent ? raw / 100 : (raw > 1 && raw <= 100 ? raw / 100 : raw);
  return Math.max(0, Math.min(1, norm));
}

function parseWebRateLimitObj(obj) {
  if (!obj || typeof obj !== 'object') return null;
  const label = String(obj.rateLimitType || obj.window || obj.label || obj.name || '').trim() || null;
  const status = String(obj.status || '').trim() || null;
  const util = normalizeRateLimitUtil(obj.utilization, false)
    ?? normalizeRateLimitUtil(obj.usedPercent ?? obj.used_percent, true);
  const rawReset = obj.resetsAt ?? obj.resets_at;
  const resetsAt = (typeof rawReset === 'string' && rawReset.trim())
    ? rawReset.trim()
    : (typeof rawReset === 'number' && Number.isFinite(rawReset) ? String(rawReset) : null);
  if (util == null && !status && !resetsAt) return null;
  return { label, status, utilization: util, resetsAt };
}

function extractRateLimitFromMeta(meta) {
  if (!meta || typeof meta !== 'object') return null;
  for (const k of ['_claude/rateLimit', 'claude/rateLimit', 'rateLimit', 'rate_limit']) {
    if (meta[k] && typeof meta[k] === 'object') {
      const parsed = parseWebRateLimitObj(meta[k]);
      if (parsed) return parsed;
    }
  }
  return null;
}

function extractWebUsage(obj) {
  if (!obj || typeof obj !== 'object') return null;
  const usedRaw = obj.used ?? obj.totalTokens ?? obj.inputTokens;
  const hasUsed = typeof usedRaw === 'number' && Number.isFinite(usedRaw) && usedRaw >= 0;
  const maxRaw = obj.size ?? obj.contextWindow ?? 0;
  const max = (typeof maxRaw === 'number' && Number.isFinite(maxRaw) && maxRaw > 0) ? Math.floor(maxRaw) : 0;
  const numOrNull = (v) => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? Math.floor(v) : null);
  const costObj = obj.cost && typeof obj.cost === 'object' ? obj.cost : null;
  const costAmount = costObj && typeof costObj.amount === 'number' && Number.isFinite(costObj.amount) && costObj.amount >= 0
    ? costObj.amount
    : null;
  const costCurrency = costObj && typeof costObj.currency === 'string' && costObj.currency.trim()
    ? costObj.currency.trim()
    : null;
  const rl = extractRateLimitFromMeta(obj._meta) || parseWebRateLimitObj(obj._rateLimit);
  if (!hasUsed && max === 0 && !rl) return null;
  return {
    used: hasUsed ? Math.floor(usedRaw) : 0,
    hasUsed,
    max,
    inputTokens: numOrNull(obj.inputTokens),
    outputTokens: numOrNull(obj.outputTokens),
    thoughtTokens: numOrNull(obj.thoughtTokens ?? obj.reasoningTokens),
    cachedReadTokens: numOrNull(obj.cachedReadTokens),
    cachedWriteTokens: numOrNull(obj.cachedWriteTokens),
    costAmount,
    costCurrency,
    rateLimit: rl,
  };
}

function mergeWebUsage(prev, incoming) {
  if (!incoming) return prev;
  if (!prev) return { ...incoming };
  return {
    used: (incoming.hasUsed && (incoming.used > 0 || incoming.max > 0)) ? incoming.used : prev.used,
    hasUsed: incoming.hasUsed || prev.hasUsed,
    max: incoming.max > 0 ? incoming.max : prev.max,
    inputTokens: incoming.inputTokens != null ? incoming.inputTokens : prev.inputTokens,
    outputTokens: incoming.outputTokens != null ? incoming.outputTokens : prev.outputTokens,
    thoughtTokens: incoming.thoughtTokens != null ? incoming.thoughtTokens : prev.thoughtTokens,
    cachedReadTokens: incoming.cachedReadTokens != null ? incoming.cachedReadTokens : prev.cachedReadTokens,
    cachedWriteTokens: incoming.cachedWriteTokens != null ? incoming.cachedWriteTokens : prev.cachedWriteTokens,
    costAmount: incoming.costAmount != null ? incoming.costAmount : prev.costAmount,
    costCurrency: incoming.costCurrency || prev.costCurrency,
    rateLimit: incoming.rateLimit || prev.rateLimit,
  };
}

function formatShortTokens(n) {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.floor(n / 1_000)}k`;
  return String(n);
}

function formatSessionCost(amount, currency) {
  if (typeof amount !== 'number' || !Number.isFinite(amount) || amount < 0) return '';
  const cur = (currency || 'USD').toUpperCase();
  const formatted = amount >= 0.01 ? amount.toFixed(2) : amount.toFixed(4);
  return cur === 'USD' ? `$${formatted}` : `${formatted} ${cur}`;
}

function formatResetCountdown(raw) {
  if (!raw) return '';
  let targetMs = NaN;
  if (/^\d+$/.test(raw)) {
    const n = Number(raw);
    targetMs = n > 1e12 ? n : n * 1000;
  } else {
    targetMs = Date.parse(raw);
  }
  if (!Number.isFinite(targetMs)) return raw;
  const diffSecs = Math.max(0, Math.round((targetMs - Date.now()) / 1000));
  if (diffSecs < 60) return 'in <1m';
  const mins = Math.floor(diffSecs / 60);
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hrs >= 24) {
    const days = Math.floor(hrs / 24);
    const remHrs = hrs % 24;
    return `in ${days}d ${remHrs}h`;
  }
  return hrs > 0 ? `in ${hrs}h ${remMins}m` : `in ${mins}m`;
}

function formatRateLimitLabel(raw) {
  const s = String(raw || 'Quota window').trim();
  if (s === 'five_hour') return '5-hour window';
  if (s === 'seven_day') return '7-day window';
  return s.replace(/_/g, ' ');
}

function applySessionMetaTier(meta) {
  const tierName = meta && meta.antigravity && meta.antigravity.tier && meta.antigravity.tier.name;
  if (typeof tierName === 'string' && tierName.trim()) {
    state.agentTier = tierName.trim();
    if (state.usagePopoverOpen) renderUsagePopover();
  }
}

function buildContextRingSvg(pct, color) {
  const r = 9;
  const c = 2 * Math.PI * r;
  if (pct == null) {
    return `<svg class="rs-context-ring-svg" viewBox="0 0 24 24" aria-hidden="true">`
      + `<circle cx="12" cy="12" r="${r}" fill="none" stroke="currentColor" stroke-opacity="0.26" stroke-width="2"></circle>`
      + `<g transform="translate(6 6)">${lucideSvg('gauge', 12)}</g>`
      + `</svg>`;
  }
  const clamped = Math.max(0, Math.min(100, Math.round(pct)));
  const dashOffset = (c * (1 - clamped / 100)).toFixed(2);
  const label = clamped >= 100 ? '99' : String(clamped);
  return `<svg class="rs-context-ring-svg" viewBox="0 0 24 24" aria-hidden="true">`
    + `<circle cx="12" cy="12" r="${r}" fill="none" stroke="currentColor" stroke-opacity="0.2" stroke-width="2.2"></circle>`
    + `<circle cx="12" cy="12" r="${r}" fill="none" stroke="${color}" stroke-width="2.2" stroke-linecap="round" stroke-dasharray="${c.toFixed(2)}" stroke-dashoffset="${dashOffset}" transform="rotate(-90 12 12)"></circle>`
    + `<text x="12" y="12.5" text-anchor="middle" dominant-baseline="central" fill="${color}" font-size="7.4" font-weight="700" font-family="ui-monospace,SFMono-Regular,Menlo,monospace">${label}</text>`
    + `</svg>`;
}

function renderUsagePill() {
  const pill = $('rs-usage-pill');
  if (!pill) return;
  const u = state.usage;
  const hasUsage = Boolean(u && (u.hasUsed || u.rateLimit));
  if (!hasUsage && !state.activeAgentId) {
    pill.hidden = true;
    pill.innerHTML = '';
    pill.title = '';
    pill.className = 'outline secondary rs-icon-btn rs-usage-ring-btn';
    clearUsageOutsideClickSuppression();
    state.usagePopoverOpen = false;
    const pop = $('rs-usage-popover');
    if (pop) pop.hidden = true;
    return;
  }
  const costStr = u && u.costAmount != null ? formatSessionCost(u.costAmount, u.costCurrency) : '';
  const costSuffix = costStr ? ` · ${costStr}` : '';
  let cls = 'outline secondary rs-icon-btn rs-usage-ring-btn' + (state.usagePopoverOpen ? ' active' : '');
  let pct = null;
  let ringColor = 'var(--rs-accent)';
  let title = 'Inspect context usage & account quota';
  if (u && u.max > 0) {
    pct = Math.min(100, Math.max(0, Math.round((u.used / u.max) * 100)));
    const remaining = Math.max(0, u.max - u.used);
    if (pct >= 95) { cls += ' usage-crit'; ringColor = '#f87171'; }
    else if (pct >= 90) { cls += ' usage-high'; ringColor = '#fb923c'; }
    else if (pct >= 75) { cls += ' usage-warn'; ringColor = '#f59e0b'; }
    title = `Context: ${u.used.toLocaleString()} / ${u.max.toLocaleString()} (${pct}% used · ${remaining.toLocaleString()} left)${costSuffix} — click to inspect`;
  } else if (u && u.hasUsed) {
    title = `Context: ${u.used.toLocaleString()} tokens${costSuffix} — click to inspect`;
  } else if (u && u.rateLimit && u.rateLimit.utilization != null) {
    pct = Math.min(100, Math.max(0, Math.round(u.rateLimit.utilization * 100)));
    if (pct >= 95) { cls += ' usage-crit'; ringColor = '#f87171'; }
    else if (pct >= 85) { cls += ' usage-high'; ringColor = '#fb923c'; }
    else if (pct >= 70) { cls += ' usage-warn'; ringColor = '#f59e0b'; }
    title = `${formatRateLimitLabel(u.rateLimit.label)}: ${pct}% used — click to inspect`;
  }
  pill.className = cls;
  pill.innerHTML = buildContextRingSvg(pct, ringColor);
  pill.title = title;
  pill.setAttribute('aria-label', title);
  pill.setAttribute('aria-expanded', state.usagePopoverOpen ? 'true' : 'false');
  pill.hidden = false;
  if (state.usagePopoverOpen) renderUsagePopover();
  else {
    const pop = $('rs-usage-popover');
    if (pop) pop.hidden = true;
  }
}

let quotaRequestSeq = 0;
let activeQuotaXhr = null;
let suppressUsageOutsideClick = false;
let suppressUsageOutsideClickTimer = null;

function clearUsageOutsideClickSuppression() {
  suppressUsageOutsideClick = false;
  if (suppressUsageOutsideClickTimer != null) {
    clearTimeout(suppressUsageOutsideClickTimer);
    suppressUsageOutsideClickTimer = null;
  }
}

function closeUsagePopover() {
  clearUsageOutsideClickSuppression();
  state.usagePopoverOpen = false;
  renderUsagePopover();
  renderUsagePill();
}

function openUsagePopover(forceRefresh = false) {
  if (typeof closeConfigPopover === 'function') closeConfigPopover();
  state.usagePopoverOpen = true;
  clearUsageOutsideClickSuppression();
  suppressUsageOutsideClick = true;
  suppressUsageOutsideClickTimer = setTimeout(() => {
    suppressUsageOutsideClick = false;
    suppressUsageOutsideClickTimer = null;
  }, 0);
  renderUsagePill();
  renderUsagePopover();
  loadAgentQuotaPartial(forceRefresh);
}

function abortInFlightQuotaRequest() {
  quotaRequestSeq += 1;
  const xhr = activeQuotaXhr;
  activeQuotaXhr = null;
  if (xhr) { try { xhr.abort(); } catch {} }
}

function resetAgentQuotaState() {
  clearUsageOutsideClickSuppression();
  abortInFlightQuotaRequest();
  const host = $('rs-usage-quota-host');
  if (host) { host.dataset.loadedAgent = ''; host.innerHTML = ''; }
}

function bindQuotaHostHtmxGuards(quotaEl) {
  quotaEl.addEventListener('htmx:beforeRequest', (ev) => {
    const detail = ev && ev.detail;
    if (!detail || detail.target !== quotaEl || !detail.xhr) return;
    quotaRequestSeq += 1;
    detail.xhr._rsQuotaSeq = quotaRequestSeq;
    detail.xhr._rsQuotaAgent = state.activeAgentId || '';
    const prev = activeQuotaXhr;
    activeQuotaXhr = detail.xhr;
    if (prev && prev !== detail.xhr) { try { prev.abort(); } catch {} }
  });
  quotaEl.addEventListener('htmx:beforeSwap', (ev) => {
    const detail = ev && ev.detail;
    if (!detail || detail.target !== quotaEl || !detail.xhr) return;
    if (detail.xhr._rsQuotaSeq !== quotaRequestSeq
      || detail.xhr._rsQuotaAgent !== (state.activeAgentId || '')) {
      detail.shouldSwap = false;
    }
  });
  quotaEl.addEventListener('htmx:afterSwap', (ev) => {
    const detail = ev && ev.detail;
    if (!detail || detail.target !== quotaEl) return;
    if (!detail.xhr || detail.xhr._rsQuotaSeq === quotaRequestSeq) {
      activeQuotaXhr = null;
      quotaEl.dataset.loadedAgent = (detail.xhr && detail.xhr._rsQuotaAgent != null)
        ? detail.xhr._rsQuotaAgent
        : (state.activeAgentId || '');
    }
  });
  const handleQuotaErr = (ev) => {
    const detail = ev && ev.detail;
    if (detail && detail.target && detail.target !== quotaEl) return;
    if (detail && detail.xhr && detail.xhr._rsQuotaSeq !== quotaRequestSeq) return;
    if (!detail || !detail.xhr || activeQuotaXhr === detail.xhr) activeQuotaXhr = null;
    if (ev && ev.type === 'htmx:sendAbort') return;
    quotaEl.dataset.loadedAgent = '';
    quotaEl.innerHTML = '<div class="rs-muted" style="font-size:0.74rem;color:#fb923c;">Unable to load account quota.</div>';
  };
  for (const evt of ['htmx:responseError', 'htmx:sendError', 'htmx:timeout', 'htmx:sendAbort']) {
    quotaEl.addEventListener(evt, handleQuotaErr);
  }
}

function ensureUsagePopoverShell(pop) {
  let sessionEl = $('rs-usage-session-body');
  let quotaEl = $('rs-usage-quota-host');
  let footerEl = $('rs-usage-footer-host');
  if (!sessionEl || !quotaEl || !footerEl) {
    pop.innerHTML = `
      <div id="rs-usage-session-body" style="display:flex;flex-direction:column;gap:0.65rem;"></div>
      <div id="rs-usage-quota-host" class="rs-usage-quota-host" hx-sync="#rs-usage-quota-host:replace"></div>
      <div id="rs-usage-footer-host"></div>
    `;
    sessionEl = $('rs-usage-session-body');
    quotaEl = $('rs-usage-quota-host');
    footerEl = $('rs-usage-footer-host');
    if (quotaEl) bindQuotaHostHtmxGuards(quotaEl);
  }
  return { sessionEl, quotaEl, footerEl };
}

function loadAgentQuotaPartial(forceRefresh) {
  const host = $('rs-usage-quota-host');
  if (!host || !state.usagePopoverOpen) return;
  const agent = state.activeAgentId || '';
  if (!forceRefresh && host.dataset.loadedAgent === agent && host.innerHTML.trim()) return;
  abortInFlightQuotaRequest();
  host.dataset.loadedAgent = '';
  host.innerHTML = '<div class="rs-muted" style="font-size:0.74rem;">Checking account quota…</div>';
  const params = new URLSearchParams();
  if (agent) {
    params.set('agent', agent);
    params.set('active', agent);
  }
  if (forceRefresh) params.set('refresh', '1');
  const qs = params.toString();
  const url = `${basePrefix}/partials/agent-quota${qs ? `?${qs}` : ''}`;
  if (window.htmx) {
    window.htmx.trigger(host, 'htmx:abort');
    window.htmx.ajax('GET', url, { source: host, target: host, swap: 'innerHTML' });
  }
}

function renderUsagePopover() {
  const pop = $('rs-usage-popover');
  if (!pop) return;
  const u = state.usage;
  if (!state.usagePopoverOpen) {
    pop.hidden = true;
    return;
  }
  const { sessionEl, footerEl } = ensureUsagePopoverShell(pop);
  const hasMax = Boolean(u && u.max > 0);
  const pct = hasMax ? Math.min(100, Math.max(0, (u.used / u.max) * 100)) : 0;
  const pctLabel = hasMax ? `${Math.round(pct)}%` : '';
  const remaining = hasMax ? Math.max(0, u.max - u.used) : null;
  const barColor = pct >= 95 ? '#f87171' : (pct >= 90 ? '#fb923c' : (pct >= 75 ? '#f59e0b' : 'var(--rs-accent)'));

  const inp = (u && u.inputTokens) || 0;
  const cached = (u && u.cachedReadTokens) || 0;
  const uncachedInp = Math.max(0, inp - cached);
  const thought = (u && u.thoughtTokens) || 0;
  const out = (u && u.outputTokens) || 0;
  const hasBreakdown = Boolean(u && (u.inputTokens != null || u.outputTokens != null || u.thoughtTokens != null));
  const cacheHitPct = (inp > 0 && cached > 0) ? Math.round((cached / inp) * 100) : null;

  let barSegmentsHtml = '';
  if (hasMax && hasBreakdown) {
    const seg = (val, color, lbl) => {
      const w = Math.min(100, (val / u.max) * 100);
      return w > 0.1 ? `<div style="width:${w.toFixed(2)}%;background:${color};height:100%;" title="${escapeHtml(lbl)}: ${val.toLocaleString()}"></div>` : '';
    };
    barSegmentsHtml = seg(cached, '#38bdf8', 'Cached read')
      + seg(uncachedInp, barColor, 'Input')
      + seg(thought, '#c084fc', 'Thinking')
      + seg(out, '#4ade80', 'Output');
  }
  if (!barSegmentsHtml && hasMax) {
    barSegmentsHtml = `<div style="width:${Math.max(pct > 0 ? 1.5 : 0, pct).toFixed(2)}%;background:${barColor};height:100%;"></div>`;
  }

  const tiles = [];
  if (u && u.inputTokens != null) {
    const sub = cacheHitPct != null ? `<span class="rs-usage-sub" style="color:#38bdf8;">${cacheHitPct}% cached (${formatShortTokens(cached)})</span>` : '';
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Input</span><strong class="rs-mono">${u.inputTokens.toLocaleString()}</strong>${sub}</div>`);
  }
  if (u && u.outputTokens != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Output</span><strong class="rs-mono" style="color:#4ade80;">${u.outputTokens.toLocaleString()}</strong></div>`);
  }
  if (u && u.thoughtTokens != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Thinking</span><strong class="rs-mono" style="color:#c084fc;">${u.thoughtTokens.toLocaleString()}</strong></div>`);
  }
  if (u && u.costAmount != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Session Cost</span><strong class="rs-mono">${escapeHtml(formatSessionCost(u.costAmount, u.costCurrency))}</strong></div>`);
  } else if (remaining != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Remaining</span><strong class="rs-mono">${remaining.toLocaleString()}</strong><span class="rs-usage-sub">tokens left</span></div>`);
  }

  let rlHtml = '';
  if (u && u.rateLimit) {
    const rl = u.rateLimit;
    const rlPct = rl.utilization != null ? Math.round(rl.utilization * 100) : null;
    const rlColor = rlPct != null ? (rlPct >= 95 ? '#f87171' : (rlPct >= 85 ? '#fb923c' : (rlPct >= 70 ? '#f59e0b' : '#4ade80'))) : 'var(--rs-accent)';
    const resetText = rl.resetsAt ? formatResetCountdown(rl.resetsAt) : '';
    rlHtml = `
      <div class="rs-usage-rl">
        <div class="rs-usage-row">
          <span class="rs-usage-k">${escapeHtml(formatRateLimitLabel(rl.label))}</span>
          <span class="rs-mono" style="font-size:0.74rem;color:${rlColor};">
            ${rlPct != null ? `${rlPct}% used · ${100 - rlPct}% left` : escapeHtml(rl.status || 'Active')}
            ${resetText ? ` · resets ${escapeHtml(resetText)}` : ''}
          </span>
        </div>
        ${rlPct != null ? `<div class="rs-usage-track"><div style="width:${rlPct}%;background:${rlColor};height:100%;"></div></div>` : ''}
      </div>`;
  }

  const tierPill = state.agentTier ? `<span class="rs-usage-tier rs-mono">${escapeHtml(state.agentTier)}</span>` : '';
  sessionEl.innerHTML = `
    <div class="rs-usage-head">
      <div style="display:flex;align-items:center;gap:0.45rem;min-width:0;">
        <span style="color:var(--rs-accent);display:inline-flex;">${lucideSvg('gauge', 15)}</span>
        <strong style="font-size:0.84rem;">Context &amp; Usage</strong>
        ${tierPill}
      </div>
      <button type="button" class="rs-mini-icon-btn" id="rs-usage-close-btn" aria-label="Close usage inspector">${lucideSvg('x', 14)}</button>
    </div>
    ${hasMax ? `
      <div class="rs-usage-meter">
        <div class="rs-usage-row">
          <span class="rs-mono" style="font-size:0.78rem;"><strong>${u.used.toLocaleString()}</strong> / ${u.max.toLocaleString()} tokens</span>
          <span class="rs-mono" style="font-size:0.75rem;color:${barColor};">${pctLabel} used · ${formatShortTokens(remaining)} left</span>
        </div>
        <div class="rs-usage-track">${barSegmentsHtml}</div>
      </div>` : (u && u.hasUsed ? `<div class="rs-mono" style="font-size:0.8rem;">${u.used.toLocaleString()} tokens used</div>` : `<div class="rs-muted" style="font-size:0.75rem;">No session token telemetry reported yet.</div>`)}
    ${tiles.length ? `<div class="rs-usage-grid">${tiles.join('')}</div>` : ''}
    ${rlHtml}
  `;
  const canExport = Array.isArray(state.items) && state.items.length > 0;
  const canCompact = Boolean(state.sessionId);
  footerEl.innerHTML = (canExport || canCompact) ? `
    <div style="display:flex;justify-content:flex-end;gap:0.4rem;flex-wrap:wrap;margin-top:0.2rem;padding-top:0.5rem;border-top:1px solid var(--rs-border);">
      ${canExport ? `
        <button type="button" class="outline secondary rs-sm-btn" id="rs-usage-export-btn" title="Download Markdown transcript" style="display:inline-flex;align-items:center;gap:0.35rem;">
          ${lucideSvg('download', 13)}<span>Export</span>
        </button>` : ''}
      ${canCompact ? `
        <button type="button" class="outline secondary rs-sm-btn" id="rs-usage-compact-btn" ${(state.isGenerating || state.activeTurns.has(state.sessionId)) ? 'disabled title="Wait for the current turn to finish before compacting"' : ''} style="display:inline-flex;align-items:center;gap:0.35rem;">
          ${lucideSvg('minimize2', 13)}<span>Compact Context</span>
        </button>` : ''}
    </div>` : '';
  pop.hidden = false;
  const closeBtn = $('rs-usage-close-btn');
  if (closeBtn) closeBtn.onclick = () => closeUsagePopover();
  const exportBtn = $('rs-usage-export-btn');
  if (exportBtn) {
    exportBtn.onclick = () => {
      closeUsagePopover();
      if (typeof exportCurrentTranscript === 'function') exportCurrentTranscript();
    };
  }
  const compactBtn = $('rs-usage-compact-btn');
  if (compactBtn) {
    compactBtn.onclick = () => {
      closeUsagePopover();
      if (typeof compactCurrentSession === 'function') compactCurrentSession();
    };
  }
}

function applyUsageUpdate(rawObj) {
  const parsed = extractWebUsage(rawObj);
  if (!parsed) return;
  if (state.isReplaying) {
    state.replayUsage = mergeWebUsage(state.replayUsage, parsed);
    return;
  }
  state.usage = mergeWebUsage(state.usage, parsed);
  renderUsagePill();
}

function applyUsageFromResult(result) {
  if (!result || typeof result !== 'object') return;
  if (result._meta) applySessionMetaTier(result._meta);
  if (!result.usage) return;
  const payload = result.cost && !result.usage.cost ? { ...result.usage, cost: result.cost } : result.usage;
  applyUsageUpdate(payload);
}

(function bindUsagePopoverControls() {
  const pill = $('rs-usage-pill');
  if (pill) {
    pill.addEventListener('click', (ev) => {
      ev.stopPropagation();
      if (state.usagePopoverOpen) closeUsagePopover();
      else openUsagePopover(false);
    });
  }
  document.addEventListener('click', (ev) => {
    if (!state.usagePopoverOpen || suppressUsageOutsideClick) return;
    const pop = $('rs-usage-popover');
    if (pop && !pop.contains(ev.target) && ev.target !== pill && !(pill && pill.contains(ev.target))) {
      closeUsagePopover();
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && state.usagePopoverOpen) closeUsagePopover();
  });
})();
