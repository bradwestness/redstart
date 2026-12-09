/** Pure turn telemetry formatting helpers, inline SVG sparkline, and interactive popover DOM. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import { state } from '@rs/state';

export interface TurnTelemetryRecord {
  id: number;
  session_id: string;
  turn_index: number;
  agent_id?: string | null;
  model_id?: string | null;
  stop_reason?: string | null;
  started_at_ms: number;
  completed_at_ms: number;
  ttft_ms?: number | null;
  duration_ms: number;
  thinking_ms: number;
  streaming_ms: number;
  tool_ms: number;
  tool_count: number;
  input_tokens?: number | null;
  output_tokens: number;
  thought_tokens: number;
  cached_read_tokens?: number | null;
  cached_write_tokens?: number | null;
  cost_amount?: number | null;
  cost_currency?: string | null;
  is_estimated: boolean;
  active_tps_x10?: number | null;
  e2e_tps_x10?: number | null;
  sparkline_tps_x10: number[];
}

let activePopoverEl: HTMLElement | null = null;
let activePopoverCleanup: (() => void) | null = null;

export function formatCompactCount(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 10_000) return `${(n / 1_000).toFixed(1)}k`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(2)}k`;
  return String(Math.round(n));
}

export function formatDurationMs(ms: number): string {
  if (ms < 1000) return `${Math.max(1, Math.round(ms))}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(secs < 10 ? 1 : 0)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return rem > 0 ? `${mins}m ${rem}s` : `${mins}m`;
}

export function formatTps(tpsX10: number | null | undefined): string {
  if (tpsX10 == null || !Number.isFinite(tpsX10) || tpsX10 <= 0) return '—';
  const val = tpsX10 / 10;
  return val >= 100 ? `${Math.round(val)} tok/s` : `${val.toFixed(1)} tok/s`;
}

export function computeCacheHitPct(rec: TurnTelemetryRecord): number | null {
  const cached = rec.cached_read_tokens ?? 0;
  const input = rec.input_tokens ?? 0;
  const denom = cached > input ? cached + input : input;
  if (cached <= 0 || denom <= 0) return null;
  return Math.min(100, Math.round((cached / denom) * 100));
}

export function formatTurnPillLabel(
  bodyLen: number,
  telemetry: TurnTelemetryRecord | null,
): string {
  if (!telemetry) {
    return `~${Math.max(1, Math.floor(bodyLen / 4))} out`;
  }
  const prefix = telemetry.is_estimated ? '~' : '';
  const outPart = `${prefix}${formatCompactCount(Math.max(1, telemetry.output_tokens))} out`;
  const tps = telemetry.active_tps_x10 ?? telemetry.e2e_tps_x10;
  if (tps && tps > 0) {
    return `${outPart} · ${formatTps(tps)}`;
  }
  return `${outPart} · ${formatDurationMs(telemetry.duration_ms)}`;
}

export function buildSparklineSvg(points: number[]): string {
  if (points.length < 2) return '';
  const w = 248;
  const h = 44;
  const padY = 4;
  const maxVal = Math.max(10, ...points);
  const coords = points.map((v, idx) => {
    const x = (idx / (points.length - 1)) * w;
    const y = h - padY - (v / maxVal) * (h - padY * 2);
    return [Number(x.toFixed(1)), Number(y.toFixed(1))] as const;
  });
  const linePts = coords.map(([x, y]) => `${x},${y}`).join(' ');
  const areaPts = `0,${h} ${linePts} ${w},${h}`;
  return `<svg class="rs-telem-spark-svg" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none" aria-hidden="true">` +
    `<polygon class="rs-telem-spark-fill" points="${areaPts}"/>` +
    `<polyline class="rs-telem-spark-line" points="${linePts}"/>` +
    `</svg>`;
}

export function closeTurnTelemetryPopover(): void {
  if (activePopoverCleanup) {
    activePopoverCleanup();
    activePopoverCleanup = null;
  }
  if (activePopoverEl) {
    activePopoverEl.remove();
    activePopoverEl = null;
  }
}

function buildPhaseBarHtml(rec: TurnTelemetryRecord): string {
  const total = Math.max(1, rec.duration_ms);
  const activeSum = rec.thinking_ms + rec.streaming_ms + rec.tool_ms;
  const prefillMs = rec.ttft_ms != null
    ? Math.min(rec.ttft_ms, Math.max(0, total - activeSum))
    : Math.max(0, total - activeSum);
  const segs = [
    { key: 'prefill', label: 'Prefill', ms: prefillMs },
    { key: 'thinking', label: 'Thinking', ms: rec.thinking_ms },
    { key: 'decode', label: 'Decode', ms: rec.streaming_ms },
    { key: 'tools', label: 'Tools', ms: rec.tool_ms },
  ].filter((s) => s.ms > 0);
  if (!segs.length) return '';
  const segSum = segs.reduce((acc, s) => acc + s.ms, 0) || 1;
  const bars = segs
    .map((s) => {
      const pct = Math.max(3, Math.round((s.ms / segSum) * 100));
      return `<span class="rs-telem-seg rs-telem-seg-${s.key}" style="flex:${pct} 0 0;" title="${s.label}: ${
        formatDurationMs(s.ms)
      }"></span>`;
    })
    .join('');
  const legend = segs
    .map((s) =>
      `<span class="rs-telem-leg-item"><i class="rs-telem-dot rs-telem-seg-${s.key}"></i>${s.label} <strong class="rs-mono">${
        formatDurationMs(s.ms)
      }</strong></span>`
    )
    .join('');
  return `<div class="rs-telem-section"><div class="rs-telem-section-title">Phase breakdown</div>` +
    `<div class="rs-telem-phase-bar">${bars}</div>` +
    `<div class="rs-telem-legend">${legend}</div></div>`;
}

function buildTelemetryPopoverHtml(
  bodyLen: number,
  thoughtLen: number,
  rec: TurnTelemetryRecord | null,
): string {
  const effective: TurnTelemetryRecord = rec ?? {
    id: 0,
    session_id: state.sessionId || '',
    turn_index: 0,
    agent_id: state.activeAgentId || null,
    model_id: null,
    stop_reason: null,
    started_at_ms: 0,
    completed_at_ms: 0,
    ttft_ms: null,
    duration_ms: 0,
    thinking_ms: 0,
    streaming_ms: 0,
    tool_ms: 0,
    tool_count: 0,
    input_tokens: null,
    output_tokens: Math.max(1, Math.floor(bodyLen / 4)),
    thought_tokens: thoughtLen > 0 ? Math.max(1, Math.floor(thoughtLen / 4)) : 0,
    cached_read_tokens: null,
    cached_write_tokens: null,
    cost_amount: null,
    cost_currency: null,
    is_estimated: true,
    active_tps_x10: null,
    e2e_tps_x10: null,
    sparkline_tps_x10: [],
  };

  const sourceBadge = effective.is_estimated ? 'Estimated' : 'Exact ACP';
  const modelLabel = effective.model_id || effective.agent_id || 'Agent turn';
  const cacheHit = computeCacheHitPct(effective);
  const kpi4Label = cacheHit !== null ? 'Cache hit' : 'End-to-end';
  const kpi4Value = cacheHit !== null ? `${cacheHit}%` : formatTps(effective.e2e_tps_x10);
  const sparkSvg = buildSparklineSvg(effective.sparkline_tps_x10);
  const peakTps = effective.sparkline_tps_x10.length
    ? Math.max(...effective.sparkline_tps_x10)
    : null;

  const tokenRows: Array<[string, string]> = [];
  if (effective.input_tokens != null) {
    tokenRows.push(['Input', formatCompactCount(effective.input_tokens)]);
  }
  if (effective.cached_read_tokens != null && effective.cached_read_tokens > 0) {
    tokenRows.push(['Cache read', formatCompactCount(effective.cached_read_tokens)]);
  }
  if (effective.cached_write_tokens != null && effective.cached_write_tokens > 0) {
    tokenRows.push(['Cache write', formatCompactCount(effective.cached_write_tokens)]);
  }
  if (effective.thought_tokens > 0) {
    tokenRows.push([
      'Thought',
      `${effective.is_estimated ? '~' : ''}${formatCompactCount(effective.thought_tokens)}`,
    ]);
  }
  tokenRows.push([
    'Output',
    `${effective.is_estimated ? '~' : ''}${formatCompactCount(effective.output_tokens)}`,
  ]);
  if (effective.tool_count > 0) {
    tokenRows.push(['Tool calls', String(effective.tool_count)]);
  }
  if (effective.cost_amount != null && effective.cost_amount > 0) {
    const cur = effective.cost_currency === 'USD' || !effective.cost_currency
      ? '$'
      : `${effective.cost_currency} `;
    tokenRows.push(['Turn cost', `${cur}${effective.cost_amount.toFixed(4)}`]);
  }

  return `<div class="rs-telem-head">` +
    `<div class="rs-telem-title-row">` +
    `${lucideSvg('activity', 14)}` +
    `<span class="rs-telem-model rs-mono">${escapeHtml(modelLabel)}</span>` +
    `<span class="rs-telem-badge${effective.is_estimated ? ' is-est' : ''}">${sourceBadge}</span>` +
    `</div>` +
    `<button type="button" class="rs-mini-icon-btn rs-telem-close" aria-label="Close telemetry">${
      lucideSvg('x', 14)
    }</button>` +
    `</div>` +
    `<div class="rs-telem-kpis">` +
    `<div class="rs-telem-kpi"><span>Decode</span><strong class="rs-mono">${
      formatTps(effective.active_tps_x10)
    }</strong></div>` +
    `<div class="rs-telem-kpi"><span>TTFT</span><strong class="rs-mono">${
      effective.ttft_ms != null ? formatDurationMs(effective.ttft_ms) : '—'
    }</strong></div>` +
    `<div class="rs-telem-kpi"><span>Duration</span><strong class="rs-mono">${
      effective.duration_ms > 0 ? formatDurationMs(effective.duration_ms) : '—'
    }</strong></div>` +
    `<div class="rs-telem-kpi"><span>${kpi4Label}</span><strong class="rs-mono">${kpi4Value}</strong></div>` +
    `</div>` +
    (effective.duration_ms > 0 ? buildPhaseBarHtml(effective) : '') +
    (sparkSvg
      ? `<div class="rs-telem-section"><div class="rs-telem-section-head"><span>Throughput</span>` +
        `<span class="rs-mono rs-muted">peak ${formatTps(peakTps)}</span></div>${sparkSvg}</div>`
      : '') +
    `<div class="rs-telem-tokens">${
      tokenRows
        .map(([k, v]) =>
          `<div class="rs-telem-tok-cell"><span>${escapeHtml(k)}</span><strong class="rs-mono">${
            escapeHtml(v)
          }</strong></div>`
        )
        .join('')
    }</div>`;
}

export function openTurnTelemetryPopover(
  anchorEl: HTMLElement,
  bodyLen: number,
  thoughtLen: number,
  rec: TurnTelemetryRecord | null,
): void {
  if (typeof document === 'undefined' || !document.body) return;
  const wasSame = Boolean(
    activePopoverEl &&
      anchorEl.dataset.telemAnchor &&
      activePopoverEl.dataset.anchorKey === anchorEl.dataset.telemAnchor,
  );
  closeTurnTelemetryPopover();
  if (wasSame) return;

  const anchorKey = anchorEl.dataset.telemAnchor || `telem-${Date.now()}`;
  anchorEl.dataset.telemAnchor = anchorKey;

  const pop = document.createElement('div');
  pop.className = 'rs-telemetry-popover';
  pop.setAttribute('role', 'dialog');
  pop.setAttribute('aria-label', 'Turn telemetry');
  pop.dataset.anchorKey = anchorKey;
  pop.innerHTML = buildTelemetryPopoverHtml(bodyLen, thoughtLen, rec);
  document.body.appendChild(pop);

  const rect = typeof anchorEl.getBoundingClientRect === 'function'
    ? anchorEl.getBoundingClientRect()
    : { left: 16, top: 80, bottom: 100, right: 120, width: 104, height: 20 };
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1024;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 768;
  const popWidth = Math.min(312, vw - 24);
  const popHeight = pop.offsetHeight || 260;
  const left = Math.max(12, Math.min(rect.left, vw - popWidth - 12));
  const preferAbove = rect.top > popHeight + 20 && rect.bottom + popHeight + 16 > vh;
  const top = preferAbove
    ? Math.max(12, rect.top - popHeight - 8)
    : Math.min(vh - popHeight - 12, rect.bottom + 8);
  pop.style.left = `${Math.round(left)}px`;
  pop.style.top = `${Math.round(top)}px`;

  const closeBtn = pop.querySelector<HTMLButtonElement>('.rs-telem-close');
  if (closeBtn) closeBtn.onclick = () => closeTurnTelemetryPopover();

  const onKeyDown = (e: KeyboardEvent): void => {
    if (e.key === 'Escape') closeTurnTelemetryPopover();
  };
  const onPointerDown = (e: MouseEvent): void => {
    const target = e.target as Node | null;
    if (target && !pop.contains(target) && !anchorEl.contains(target)) {
      closeTurnTelemetryPopover();
    }
  };
  document.addEventListener('keydown', onKeyDown);
  const attachTimer = setTimeout(() => {
    document.addEventListener('pointerdown', onPointerDown);
  }, 0);

  activePopoverEl = pop;
  activePopoverCleanup = () => {
    clearTimeout(attachTimer);
    document.removeEventListener('keydown', onKeyDown);
    document.removeEventListener('pointerdown', onPointerDown);
  };
}
