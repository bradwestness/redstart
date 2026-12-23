/** Pure session usage / rate-limit parsers, formatters, and popover HTML/SVG builders. */
import { escapeHtml, isRecord, lucideSvg } from '@rs/dom';
import type { RateLimitInfo, SessionUsage } from '@rs/types';

const RATE_LIMIT_META_KEYS = [
  '_claude/rateLimit',
  'claude/rateLimit',
  'rateLimit',
  'rate_limit',
] as const;

function nonNegativeIntOrNull(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) && v >= 0 ? Math.floor(v) : null;
}

export function normalizeRateLimitUtil(raw: unknown, isPercent = false): number | null {
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw < 0) return null;
  const norm = isPercent ? raw / 100 : (raw > 1 && raw <= 100 ? raw / 100 : raw);
  return Math.max(0, Math.min(1, norm));
}

export function parseWebRateLimitObj(obj: unknown): RateLimitInfo | null {
  if (!isRecord(obj)) return null;
  const label = String(obj.rateLimitType || obj.window || obj.label || obj.name || '').trim() ||
    null;
  const status = String(obj.status || '').trim() || null;
  const util = normalizeRateLimitUtil(obj.utilization, false) ??
    normalizeRateLimitUtil(obj.usedPercent ?? obj.used_percent, true);
  const rawReset = obj.resetsAt ?? obj.resets_at;
  const resetsAt = typeof rawReset === 'string' && rawReset.trim()
    ? rawReset.trim()
    : (typeof rawReset === 'number' && Number.isFinite(rawReset) ? String(rawReset) : null);
  if (util == null && !status && !resetsAt) return null;
  return { label, status, utilization: util, resetsAt };
}

export function extractRateLimitFromMeta(meta: unknown): RateLimitInfo | null {
  if (!isRecord(meta)) return null;
  for (const k of RATE_LIMIT_META_KEYS) {
    const candidate = meta[k];
    if (isRecord(candidate)) {
      const parsed = parseWebRateLimitObj(candidate);
      if (parsed) return parsed;
    }
  }
  return null;
}

export function extractWebUsage(obj: unknown): SessionUsage | null {
  if (!isRecord(obj)) return null;
  const usedRaw = obj.used ?? obj.totalTokens ?? obj.inputTokens;
  const hasUsed = typeof usedRaw === 'number' && Number.isFinite(usedRaw) && usedRaw >= 0;
  const maxRaw = obj.size ?? obj.contextWindow ?? 0;
  const max = typeof maxRaw === 'number' && Number.isFinite(maxRaw) && maxRaw > 0
    ? Math.floor(maxRaw)
    : 0;
  const costObj = isRecord(obj.cost) ? obj.cost : null;
  const costAmount = costObj && typeof costObj.amount === 'number' &&
      Number.isFinite(costObj.amount) && costObj.amount >= 0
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
    inputTokens: nonNegativeIntOrNull(obj.inputTokens),
    outputTokens: nonNegativeIntOrNull(obj.outputTokens),
    thoughtTokens: nonNegativeIntOrNull(obj.thoughtTokens ?? obj.reasoningTokens),
    cachedReadTokens: nonNegativeIntOrNull(obj.cachedReadTokens),
    cachedWriteTokens: nonNegativeIntOrNull(obj.cachedWriteTokens),
    costAmount,
    costCurrency,
    rateLimit: rl,
  };
}

export function mergeWebUsage(
  prev: SessionUsage | null,
  incoming: SessionUsage | null,
): SessionUsage | null {
  if (!incoming) return prev;
  if (!prev) return { ...incoming };
  return {
    used: incoming.hasUsed && (incoming.used > 0 || incoming.max > 0) ? incoming.used : prev.used,
    hasUsed: incoming.hasUsed || prev.hasUsed,
    max: incoming.max > 0 ? incoming.max : prev.max,
    inputTokens: incoming.inputTokens != null ? incoming.inputTokens : prev.inputTokens,
    outputTokens: incoming.outputTokens != null ? incoming.outputTokens : prev.outputTokens,
    thoughtTokens: incoming.thoughtTokens != null ? incoming.thoughtTokens : prev.thoughtTokens,
    cachedReadTokens: incoming.cachedReadTokens != null
      ? incoming.cachedReadTokens
      : prev.cachedReadTokens,
    cachedWriteTokens: incoming.cachedWriteTokens != null
      ? incoming.cachedWriteTokens
      : prev.cachedWriteTokens,
    costAmount: incoming.costAmount != null ? incoming.costAmount : prev.costAmount,
    costCurrency: incoming.costCurrency || prev.costCurrency,
    rateLimit: incoming.rateLimit || prev.rateLimit,
  };
}

export function formatShortTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.floor(n / 1_000)}k`;
  return String(n);
}

export function formatSessionCost(amount: unknown, currency?: string | null): string {
  if (typeof amount !== 'number' || !Number.isFinite(amount) || amount < 0) return '';
  const cur = (currency || 'USD').toUpperCase();
  const formatted = amount >= 0.01 ? amount.toFixed(2) : amount.toFixed(4);
  return cur === 'USD' ? `$${formatted}` : `${formatted} ${cur}`;
}

export function formatResetCountdown(raw: string | null | undefined): string {
  if (!raw) return '';
  let targetMs = Number.NaN;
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

export function formatRateLimitLabel(raw: string | null | undefined): string {
  const s = String(raw || 'Quota window').trim();
  if (s === 'five_hour') return '5-hour window';
  if (s === 'seven_day') return '7-day window';
  return s.replace(/_/g, ' ');
}

export function buildContextRingSvg(pct: number | null | undefined, color: string): string {
  const r = 9;
  const c = 2 * Math.PI * r;
  if (pct == null) {
    return '<svg class="rs-context-ring-svg" viewBox="0 0 24 24" aria-hidden="true">' +
      `<circle cx="12" cy="12" r="${r}" fill="none" stroke="currentColor" stroke-opacity="0.26" stroke-width="2"></circle>` +
      `<g transform="translate(6 6)">${lucideSvg('gauge', 12)}</g>` +
      '</svg>';
  }
  const clamped = Math.max(0, Math.min(100, Math.round(pct)));
  const dashOffset = (c * (1 - clamped / 100)).toFixed(2);
  const label = clamped >= 100 ? '99' : String(clamped);
  return '<svg class="rs-context-ring-svg" viewBox="0 0 24 24" aria-hidden="true">' +
    `<circle cx="12" cy="12" r="${r}" fill="none" stroke="currentColor" stroke-opacity="0.2" stroke-width="2.2"></circle>` +
    `<circle cx="12" cy="12" r="${r}" fill="none" stroke="${color}" stroke-width="2.2" stroke-linecap="round" stroke-dasharray="${
      c.toFixed(2)
    }" stroke-dashoffset="${dashOffset}" transform="rotate(-90 12 12)"></circle>` +
    `<text x="12" y="12.5" text-anchor="middle" dominant-baseline="central" fill="${color}" font-size="7.4" font-weight="700" font-family="ui-monospace,SFMono-Regular,Menlo,monospace">${label}</text>` +
    '</svg>';
}

export function buildUsageSessionBodyHtml(
  u: SessionUsage | null,
  agentTier: string | null,
): string {
  const maxTokens = u && u.max > 0 ? u.max : 0;
  const usedTokens = u ? u.used : 0;
  const hasMax = maxTokens > 0;
  const pct = hasMax ? Math.min(100, Math.max(0, (usedTokens / maxTokens) * 100)) : 0;
  const pctLabel = hasMax ? `${Math.round(pct)}%` : '';
  const remaining = hasMax ? Math.max(0, maxTokens - usedTokens) : null;
  const barColor = pct >= 95
    ? 'var(--rs-err-text)'
    : (pct >= 90
      ? 'var(--rs-caution-text)'
      : (pct >= 75 ? 'var(--rs-warn-text)' : 'var(--rs-accent)'));

  const inp = (u && u.inputTokens) || 0;
  const cached = (u && u.cachedReadTokens) || 0;
  const uncachedInp = Math.max(0, inp - cached);
  const thought = (u && u.thoughtTokens) || 0;
  const out = (u && u.outputTokens) || 0;
  const hasBreakdown = Boolean(
    u && (u.inputTokens != null || u.outputTokens != null || u.thoughtTokens != null),
  );
  const cacheHitPct = inp > 0 && cached > 0 ? Math.round((cached / inp) * 100) : null;

  let barSegmentsHtml = '';
  if (hasMax && hasBreakdown) {
    const seg = (val: number, color: string, lbl: string): string => {
      const w = Math.min(100, (val / maxTokens) * 100);
      return w > 0.1
        ? `<div style="width:${w.toFixed(2)}%;background:${color};height:100%;" title="${
          escapeHtml(lbl)
        }: ${val.toLocaleString()}"></div>`
        : '';
    };
    barSegmentsHtml = seg(cached, 'var(--rs-info-text)', 'Cached read') +
      seg(uncachedInp, barColor, 'Input') +
      seg(thought, 'var(--rs-purple-text)', 'Thinking') +
      seg(out, 'var(--rs-ok-text)', 'Output');
  }
  if (!barSegmentsHtml && hasMax) {
    barSegmentsHtml = `<div style="width:${
      Math.max(pct > 0 ? 1.5 : 0, pct).toFixed(2)
    }%;background:${barColor};height:100%;"></div>`;
  }

  const tiles: string[] = [];
  if (u && u.inputTokens != null) {
    const sub = cacheHitPct != null
      ? `<span class="rs-usage-sub" style="color:var(--rs-info-text);">${cacheHitPct}% cached (${
        formatShortTokens(cached)
      })</span>`
      : '';
    tiles.push(
      `<div class="rs-usage-tile"><span class="rs-usage-k">Input</span><strong class="rs-mono">${u.inputTokens.toLocaleString()}</strong>${sub}</div>`,
    );
  }
  if (u && u.outputTokens != null) {
    tiles.push(
      `<div class="rs-usage-tile"><span class="rs-usage-k">Output</span><strong class="rs-mono" style="color:var(--rs-ok-text);">${u.outputTokens.toLocaleString()}</strong></div>`,
    );
  }
  if (u && u.thoughtTokens != null) {
    tiles.push(
      `<div class="rs-usage-tile"><span class="rs-usage-k">Thinking</span><strong class="rs-mono" style="color:var(--rs-purple-text);">${u.thoughtTokens.toLocaleString()}</strong></div>`,
    );
  }
  if (u && u.costAmount != null) {
    tiles.push(
      `<div class="rs-usage-tile"><span class="rs-usage-k">Session Cost</span><strong class="rs-mono">${
        escapeHtml(formatSessionCost(u.costAmount, u.costCurrency))
      }</strong></div>`,
    );
  } else if (remaining != null) {
    tiles.push(
      `<div class="rs-usage-tile"><span class="rs-usage-k">Remaining</span><strong class="rs-mono">${remaining.toLocaleString()}</strong><span class="rs-usage-sub">tokens left</span></div>`,
    );
  }

  let rlHtml = '';
  if (u && u.rateLimit) {
    const rl = u.rateLimit;
    const rlPct = rl.utilization != null ? Math.round(rl.utilization * 100) : null;
    const rlColor = rlPct != null
      ? (rlPct >= 95
        ? 'var(--rs-err-text)'
        : (rlPct >= 85
          ? 'var(--rs-caution-text)'
          : (rlPct >= 70 ? 'var(--rs-warn-text)' : 'var(--rs-ok-text)')))
      : 'var(--rs-accent)';
    const resetText = rl.resetsAt ? formatResetCountdown(rl.resetsAt) : '';
    rlHtml = `
      <div class="rs-usage-rl">
        <div class="rs-usage-row">
          <span class="rs-usage-k">${escapeHtml(formatRateLimitLabel(rl.label))}</span>
          <span class="rs-mono" style="font-size:0.74rem;color:${rlColor};">
            ${
      rlPct != null ? `${rlPct}% used · ${100 - rlPct}% left` : escapeHtml(rl.status || 'Active')
    }
            ${resetText ? ` · resets ${escapeHtml(resetText)}` : ''}
          </span>
        </div>
        ${
      rlPct != null
        ? `<div class="rs-usage-track"><div style="width:${rlPct}%;background:${rlColor};height:100%;"></div></div>`
        : ''
    }
      </div>`;
  }

  const tierPill = agentTier
    ? `<span class="rs-usage-tier rs-mono">${escapeHtml(agentTier)}</span>`
    : '';
  return `
    <div class="rs-usage-head">
      <div style="display:flex;align-items:center;gap:0.45rem;min-width:0;">
        <span style="color:var(--rs-accent);display:inline-flex;">${lucideSvg('gauge', 15)}</span>
        <strong style="font-size:0.84rem;">Context &amp; Usage</strong>
        ${tierPill}
      </div>
      <button type="button" class="rs-mini-icon-btn" id="rs-usage-close-btn" aria-label="Close usage inspector">${
    lucideSvg('x', 14)
  }</button>
    </div>
    ${
    hasMax && remaining != null
      ? `
      <div class="rs-usage-meter">
        <div class="rs-usage-row">
          <span class="rs-mono" style="font-size:0.78rem;"><strong>${usedTokens.toLocaleString()}</strong> / ${maxTokens.toLocaleString()} tokens</span>
          <span class="rs-mono" style="font-size:0.75rem;color:${barColor};">${pctLabel} used · ${
        formatShortTokens(remaining)
      } left</span>
        </div>
        <div class="rs-usage-track">${barSegmentsHtml}</div>
      </div>`
      : (u && u.hasUsed
        ? `<div class="rs-mono" style="font-size:0.8rem;">${usedTokens.toLocaleString()} tokens used</div>`
        : '<div class="rs-muted" style="font-size:0.75rem;">No session token telemetry reported yet.</div>')
  }
    ${tiles.length ? `<div class="rs-usage-grid">${tiles.join('')}</div>` : ''}
    ${rlHtml}
  `;
}

export function buildUsageFooterHtml(
  canExport: boolean,
  canCompact: boolean,
  compactDisabled: boolean,
): string {
  if (!canExport && !canCompact) return '';
  return `
    <div style="display:flex;justify-content:flex-end;gap:0.4rem;flex-wrap:wrap;margin-top:0.2rem;padding-top:0.5rem;border-top:1px solid var(--rs-border);">
      ${
    canExport
      ? `
        <button type="button" class="outline secondary rs-sm-btn" id="rs-usage-export-btn" title="Download Markdown transcript" style="display:inline-flex;align-items:center;gap:0.35rem;">
          ${lucideSvg('download', 13)}<span>Export</span>
        </button>`
      : ''
  }
      ${
    canCompact
      ? `
        <button type="button" class="outline secondary rs-sm-btn" id="rs-usage-compact-btn" ${
        compactDisabled
          ? 'disabled title="Wait for the current turn to finish before compacting"'
          : ''
      } style="display:inline-flex;align-items:center;gap:0.35rem;">
          ${lucideSvg('minimize2', 13)}<span>Compact Context</span>
        </button>`
      : ''
  }
    </div>`;
}
