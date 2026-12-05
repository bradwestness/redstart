function normalizeRateLimitUtil(raw) {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw < 0) return null;
  const norm = raw > 1 && raw <= 100 ? raw / 100 : raw;
  return Math.max(0, Math.min(1, norm));
}

function parseWebRateLimitObj(obj) {
  if (!obj || typeof obj !== 'object') return null;
  const label = String(obj.rateLimitType || obj.window || obj.label || obj.name || '').trim() || null;
  const status = String(obj.status || '').trim() || null;
  const util = normalizeRateLimitUtil(obj.utilization ?? obj.usedPercent ?? obj.used_percent);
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

function renderUsagePill() {
  const pill = $('rs-usage-pill');
  if (!pill) return;
  const u = state.usage;
  if (!u || (!u.hasUsed && !u.rateLimit)) {
    pill.hidden = true;
    pill.innerHTML = '';
    pill.title = '';
    pill.className = 'rs-usage-pill rs-mono';
    state.usagePopoverOpen = false;
    const pop = $('rs-usage-popover');
    if (pop) pop.hidden = true;
    return;
  }
  const costStr = u.costAmount != null ? formatSessionCost(u.costAmount, u.costCurrency) : '';
  const costSuffix = costStr ? ` · ${costStr}` : '';
  let cls = 'rs-usage-pill rs-mono' + (state.usagePopoverOpen ? ' active' : '');
  let text = '';
  let title = '';
  if (u.max > 0) {
    const pct = Math.min(100, Math.max(0, Math.round((u.used / u.max) * 100)));
    const remaining = Math.max(0, u.max - u.used);
    if (pct >= 95) cls += ' usage-crit';
    else if (pct >= 90) cls += ' usage-high';
    else if (pct >= 75) cls += ' usage-warn';
    text = `${formatShortTokens(u.used)}/${formatShortTokens(u.max)} · ${formatShortTokens(remaining)} left${costSuffix}`;
    title = `Context: ${u.used.toLocaleString()} / ${u.max.toLocaleString()} (${pct}% used · ${remaining.toLocaleString()} remaining)${costSuffix} — click to inspect`;
  } else if (u.hasUsed) {
    text = `${formatShortTokens(u.used)} tok${costSuffix}`;
    title = `Context: ${u.used.toLocaleString()} tokens${costSuffix} — click to inspect`;
  } else if (u.rateLimit && u.rateLimit.utilization != null) {
    const pct = Math.round(u.rateLimit.utilization * 100);
    text = `${formatRateLimitLabel(u.rateLimit.label)} ${pct}%`;
    title = 'Click to inspect usage & rate limits';
  }
  pill.className = cls;
  pill.innerHTML = `${lucideSvg('gauge', 12)}<span>${escapeHtml(text)}</span>`;
  pill.title = title;
  pill.setAttribute('aria-expanded', state.usagePopoverOpen ? 'true' : 'false');
  pill.hidden = false;
  if (state.usagePopoverOpen) renderUsagePopover();
}

function renderUsagePopover() {
  const pop = $('rs-usage-popover');
  if (!pop) return;
  const u = state.usage;
  if (!state.usagePopoverOpen || !u) {
    pop.hidden = true;
    return;
  }
  const hasMax = u.max > 0;
  const pct = hasMax ? Math.min(100, Math.max(0, (u.used / u.max) * 100)) : 0;
  const pctLabel = hasMax ? `${Math.round(pct)}%` : '';
  const remaining = hasMax ? Math.max(0, u.max - u.used) : null;
  const barColor = pct >= 95 ? '#f87171' : (pct >= 90 ? '#fb923c' : (pct >= 75 ? '#f59e0b' : 'var(--rs-accent)'));

  const inp = u.inputTokens || 0;
  const cached = u.cachedReadTokens || 0;
  const uncachedInp = Math.max(0, inp - cached);
  const thought = u.thoughtTokens || 0;
  const out = u.outputTokens || 0;
  const hasBreakdown = u.inputTokens != null || u.outputTokens != null || u.thoughtTokens != null;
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
  if (u.inputTokens != null) {
    const sub = cacheHitPct != null ? `<span class="rs-usage-sub" style="color:#38bdf8;">${cacheHitPct}% cached (${formatShortTokens(cached)})</span>` : '';
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Input</span><strong class="rs-mono">${u.inputTokens.toLocaleString()}</strong>${sub}</div>`);
  }
  if (u.outputTokens != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Output</span><strong class="rs-mono" style="color:#4ade80;">${u.outputTokens.toLocaleString()}</strong></div>`);
  }
  if (u.thoughtTokens != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Thinking</span><strong class="rs-mono" style="color:#c084fc;">${u.thoughtTokens.toLocaleString()}</strong></div>`);
  }
  if (u.costAmount != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Session Cost</span><strong class="rs-mono">${escapeHtml(formatSessionCost(u.costAmount, u.costCurrency))}</strong></div>`);
  } else if (remaining != null) {
    tiles.push(`<div class="rs-usage-tile"><span class="rs-usage-k">Remaining</span><strong class="rs-mono">${remaining.toLocaleString()}</strong><span class="rs-usage-sub">tokens left</span></div>`);
  }

  let rlHtml = '';
  if (u.rateLimit) {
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
  pop.innerHTML = `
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
      </div>` : (u.hasUsed ? `<div class="rs-mono" style="font-size:0.8rem;">${u.used.toLocaleString()} tokens used</div>` : '')}
    ${tiles.length ? `<div class="rs-usage-grid">${tiles.join('')}</div>` : ''}
    ${rlHtml}
    ${state.sessionId ? `
      <div style="display:flex;justify-content:flex-end;margin-top:0.55rem;padding-top:0.5rem;border-top:1px solid var(--rs-border);">
        <button type="button" class="outline secondary rs-sm-btn" id="rs-usage-compact-btn" ${(state.isGenerating || state.activeTurns.has(state.sessionId)) ? 'disabled title="Wait for the current turn to finish before compacting"' : ''} style="display:inline-flex;align-items:center;gap:0.35rem;">
          ${lucideSvg('minimize2', 13)}<span>Compact Context</span>
        </button>
      </div>` : ''}
  `;
  pop.hidden = false;
  const closeBtn = $('rs-usage-close-btn');
  if (closeBtn) {
    closeBtn.onclick = () => {
      state.usagePopoverOpen = false;
      renderUsagePopover();
      renderUsagePill();
    };
  }
  const compactBtn = $('rs-usage-compact-btn');
  if (compactBtn) {
    compactBtn.onclick = () => {
      state.usagePopoverOpen = false;
      renderUsagePopover();
      renderUsagePill();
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
      const nextOpen = !state.usagePopoverOpen;
      if (nextOpen && typeof closeConfigPopover === 'function') closeConfigPopover();
      state.usagePopoverOpen = nextOpen;
      renderUsagePill();
      renderUsagePopover();
    });
  }
  document.addEventListener('click', (ev) => {
    if (!state.usagePopoverOpen) return;
    const pop = $('rs-usage-popover');
    if (pop && !pop.contains(ev.target) && ev.target !== pill && !(pill && pill.contains(ev.target))) {
      state.usagePopoverOpen = false;
      renderUsagePopover();
      renderUsagePill();
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && state.usagePopoverOpen) {
      state.usagePopoverOpen = false;
      renderUsagePopover();
      renderUsagePill();
    }
  });
})();
