/** Context-usage ring pill, inspector popover, and HTMX account-quota loader with race guards. */
import { $, getBasePrefix, isRecord } from '@rs/dom';
import { appHooks, state } from '@rs/state';
import {
  buildContextRingSvg,
  buildUsageFooterHtml,
  buildUsageSessionBodyHtml,
  extractRateLimitFromMeta,
  extractWebUsage,
  formatRateLimitLabel,
  formatResetCountdown,
  formatSessionCost,
  formatShortTokens,
  mergeWebUsage,
  normalizeRateLimitUtil,
  parseWebRateLimitObj,
} from '@rs/usage_parse';

export {
  buildContextRingSvg,
  extractRateLimitFromMeta,
  extractWebUsage,
  formatRateLimitLabel,
  formatResetCountdown,
  formatSessionCost,
  formatShortTokens,
  mergeWebUsage,
  normalizeRateLimitUtil,
  parseWebRateLimitObj,
};

export interface UsagePopoverShell {
  sessionEl: HTMLElement | null;
  quotaEl: HTMLElement | null;
  footerEl: HTMLElement | null;
}

export interface UsageExternalHooks {
  compactCurrentSession?: () => Promise<void> | void;
}

export const usageHooks: UsageExternalHooks = {};

interface QuotaXhr {
  abort: () => void;
  _rsQuotaSeq?: number;
  _rsQuotaAgent?: string;
}

interface HtmxQuotaEventDetail {
  target?: EventTarget | null;
  xhr?: QuotaXhr | null;
  shouldSwap?: boolean;
}

interface HtmxQuotaEvent extends Event {
  detail?: HtmxQuotaEventDetail;
}

interface HtmxApi {
  trigger: (elt: EventTarget, eventName: string) => void;
  ajax: (
    method: string,
    url: string,
    opts: { source: Element; target: Element; swap: string },
  ) => void;
}

interface GlobalWithUsageExtras {
  htmx?: HtmxApi;
  compactCurrentSession?: () => Promise<void> | void;
}

const globalExtras = globalThis as typeof globalThis & GlobalWithUsageExtras;

let quotaRequestSeq = 0;
let activeQuotaXhr: QuotaXhr | null = null;
let suppressUsageOutsideClick = false;
let suppressUsageOutsideClickTimer: ReturnType<typeof setTimeout> | null = null;
let usagePopoverControlsBound = false;

function getHtmxQuotaDetail(ev: Event): HtmxQuotaEventDetail | null {
  const htmxEv: HtmxQuotaEvent = ev;
  return htmxEv.detail ?? null;
}

function elementContainsTarget(el: HTMLElement | null, target: EventTarget | null): boolean {
  if (!el || !target) return false;
  try {
    return el.contains(target as Node);
  } catch {
    return false;
  }
}

function invokeCompactCurrentSession(): void {
  if (typeof usageHooks.compactCurrentSession === 'function') {
    void usageHooks.compactCurrentSession();
    return;
  }
  if (typeof globalExtras.compactCurrentSession === 'function') {
    void globalExtras.compactCurrentSession();
  }
}

function clearUsageOutsideClickSuppression(): void {
  suppressUsageOutsideClick = false;
  if (suppressUsageOutsideClickTimer !== null) {
    clearTimeout(suppressUsageOutsideClickTimer);
    suppressUsageOutsideClickTimer = null;
  }
}

function abortInFlightQuotaRequest(): void {
  quotaRequestSeq += 1;
  const xhr = activeQuotaXhr;
  activeQuotaXhr = null;
  if (xhr) {
    try {
      xhr.abort();
    } catch {
      /* ignore abort error */
    }
  }
}

export function applySessionMetaTier(meta: unknown): void {
  if (!isRecord(meta)) return;
  const agy = isRecord(meta.antigravity) ? meta.antigravity : null;
  const tier = agy && isRecord(agy.tier) ? agy.tier : null;
  const tierName = tier?.name;
  if (typeof tierName === 'string' && tierName.trim()) {
    state.agentTier = tierName.trim();
    if (state.usagePopoverOpen) renderUsagePopover();
  }
}

export function renderUsagePill(): void {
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
  let cls = 'outline secondary rs-icon-btn rs-usage-ring-btn' +
    (state.usagePopoverOpen ? ' active' : '');
  let pct: number | null = null;
  let ringColor = 'var(--rs-accent)';
  let title = 'Inspect context usage & account quota';
  if (u && u.max > 0) {
    pct = Math.min(100, Math.max(0, Math.round((u.used / u.max) * 100)));
    const remaining = Math.max(0, u.max - u.used);
    if (pct >= 95) {
      cls += ' usage-crit';
      ringColor = '#f87171';
    } else if (pct >= 90) {
      cls += ' usage-high';
      ringColor = '#fb923c';
    } else if (pct >= 75) {
      cls += ' usage-warn';
      ringColor = '#f59e0b';
    }
    title =
      `Context: ${u.used.toLocaleString()} / ${u.max.toLocaleString()} (${pct}% used · ${remaining.toLocaleString()} left)${costSuffix} — click to inspect`;
  } else if (u && u.hasUsed) {
    title = `Context: ${u.used.toLocaleString()} tokens${costSuffix} — click to inspect`;
  } else if (u && u.rateLimit && u.rateLimit.utilization != null) {
    pct = Math.min(100, Math.max(0, Math.round(u.rateLimit.utilization * 100)));
    if (pct >= 95) {
      cls += ' usage-crit';
      ringColor = '#f87171';
    } else if (pct >= 85) {
      cls += ' usage-high';
      ringColor = '#fb923c';
    } else if (pct >= 70) {
      cls += ' usage-warn';
      ringColor = '#f59e0b';
    }
    title = `${formatRateLimitLabel(u.rateLimit.label)}: ${pct}% used — click to inspect`;
  }
  pill.className = cls;
  pill.innerHTML = buildContextRingSvg(pct, ringColor);
  pill.title = title;
  pill.setAttribute('aria-label', title);
  pill.setAttribute('aria-expanded', state.usagePopoverOpen ? 'true' : 'false');
  pill.hidden = false;
  if (state.usagePopoverOpen) {
    renderUsagePopover();
  } else {
    const pop = $('rs-usage-popover');
    if (pop) pop.hidden = true;
  }
}

export function closeUsagePopover(): void {
  clearUsageOutsideClickSuppression();
  state.usagePopoverOpen = false;
  renderUsagePopover();
  renderUsagePill();
}

export function openUsagePopover(forceRefresh = false): void {
  appHooks.closeConfigPopover();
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

export function toggleUsagePopover(forceRefresh = false): void {
  if (state.usagePopoverOpen) closeUsagePopover();
  else openUsagePopover(forceRefresh);
}

function setQuotaHostLoading(quotaEl: HTMLElement | null, loading: boolean): void {
  if (!quotaEl) return;
  if (quotaEl.classList && typeof quotaEl.classList.toggle === 'function') {
    quotaEl.classList.toggle('is-quota-loading', loading);
  }
  if (loading) {
    if (typeof quotaEl.setAttribute === 'function') quotaEl.setAttribute('aria-busy', 'true');
  } else if (typeof quotaEl.removeAttribute === 'function') {
    quotaEl.removeAttribute('aria-busy');
  }
}

export function renderQuotaLoadingShimmer(): string {
  const buckets = [
    { labelW: 44, metaW: 30 },
    { labelW: 52, metaW: 26 },
  ];
  const bucketRows = buckets
    .map(
      ({ labelW, metaW }) =>
        `<div class="rs-quota-shimmer-bucket">` +
        `<div class="rs-quota-shimmer-meta">` +
        `<span class="rs-shimmer-line" style="width:${labelW}%;height:0.62rem;"></span>` +
        `<span class="rs-shimmer-line" style="width:${metaW}%;height:0.62rem;"></span>` +
        `</div>` +
        `<div class="rs-quota-shimmer-track"></div>` +
        `</div>`,
    )
    .join('');
  return (
    `<div class="rs-quota-shimmer" role="status" aria-label="Checking account quota">` +
    `<div class="rs-quota-shimmer-hdr">` +
    `<span class="rs-usage-k">Account quota</span>` +
    `<span class="rs-shimmer-pill" style="width:4.4rem;height:1.15rem;"></span>` +
    `</div>` +
    `<div class="rs-quota-shimmer-group">` +
    `<span class="rs-shimmer-line" style="width:36%;height:0.68rem;"></span>` +
    bucketRows +
    `</div>` +
    `</div>`
  );
}

export function resetAgentQuotaState(): void {
  clearUsageOutsideClickSuppression();
  abortInFlightQuotaRequest();
  const host = $('rs-usage-quota-host');
  if (host) {
    setQuotaHostLoading(host, false);
    host.dataset.loadedAgent = '';
    host.innerHTML = '';
  }
}

function bindQuotaHostHtmxGuards(quotaEl: HTMLElement): void {
  quotaEl.addEventListener('htmx:beforeRequest', (ev: Event) => {
    const detail = getHtmxQuotaDetail(ev);
    if (!detail || detail.target !== quotaEl || !detail.xhr) return;
    quotaRequestSeq += 1;
    detail.xhr._rsQuotaSeq = quotaRequestSeq;
    detail.xhr._rsQuotaAgent = state.activeAgentId || '';
    setQuotaHostLoading(quotaEl, true);
    const prev = activeQuotaXhr;
    activeQuotaXhr = detail.xhr;
    if (prev && prev !== detail.xhr) {
      try {
        prev.abort();
      } catch {
        /* ignore abort error */
      }
    }
  });
  quotaEl.addEventListener('htmx:beforeSwap', (ev: Event) => {
    const detail = getHtmxQuotaDetail(ev);
    if (!detail || detail.target !== quotaEl || !detail.xhr) return;
    if (
      detail.xhr._rsQuotaSeq !== quotaRequestSeq ||
      detail.xhr._rsQuotaAgent !== (state.activeAgentId || '')
    ) {
      detail.shouldSwap = false;
    }
  });
  quotaEl.addEventListener('htmx:afterSwap', (ev: Event) => {
    const detail = getHtmxQuotaDetail(ev);
    if (!detail || detail.target !== quotaEl) return;
    if (!detail.xhr || detail.xhr._rsQuotaSeq === quotaRequestSeq) {
      activeQuotaXhr = null;
      setQuotaHostLoading(quotaEl, false);
      quotaEl.dataset.loadedAgent = detail.xhr && detail.xhr._rsQuotaAgent != null
        ? detail.xhr._rsQuotaAgent
        : (state.activeAgentId || '');
    }
  });
  const handleQuotaErr = (ev: Event): void => {
    const detail = getHtmxQuotaDetail(ev);
    if (detail && detail.target && detail.target !== quotaEl) return;
    if (detail && detail.xhr && detail.xhr._rsQuotaSeq !== quotaRequestSeq) return;
    if (!detail || !detail.xhr || activeQuotaXhr === detail.xhr) activeQuotaXhr = null;
    setQuotaHostLoading(quotaEl, false);
    if (ev && ev.type === 'htmx:sendAbort') return;
    quotaEl.dataset.loadedAgent = '';
    quotaEl.innerHTML =
      '<div class="rs-muted" style="font-size:0.74rem;color:var(--rs-caution-text);">Unable to load account quota.</div>';
  };
  for (const evt of ['htmx:responseError', 'htmx:sendError', 'htmx:timeout', 'htmx:sendAbort']) {
    quotaEl.addEventListener(evt, handleQuotaErr);
  }
}

export function ensureUsagePopoverShell(pop: HTMLElement): UsagePopoverShell {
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

export function loadAgentQuotaPartial(forceRefresh = false): void {
  const host = $('rs-usage-quota-host');
  if (!host || !state.usagePopoverOpen) return;
  const agent = state.activeAgentId || '';
  if (!forceRefresh && host.dataset.loadedAgent === agent && host.innerHTML.trim()) return;
  abortInFlightQuotaRequest();
  host.dataset.loadedAgent = '';
  setQuotaHostLoading(host, true);
  host.innerHTML = renderQuotaLoadingShimmer();
  const params = new URLSearchParams();
  if (agent) {
    params.set('agent', agent);
    params.set('active', agent);
  }
  if (forceRefresh) params.set('refresh', '1');
  const qs = params.toString();
  const url = `${getBasePrefix()}/partials/agent-quota${qs ? `?${qs}` : ''}`;
  if (globalExtras.htmx) {
    globalExtras.htmx.trigger(host, 'htmx:abort');
    globalExtras.htmx.ajax('GET', url, { source: host, target: host, swap: 'innerHTML' });
  }
}

export function renderUsagePopover(): void {
  const pop = $('rs-usage-popover');
  if (!pop) return;
  if (!state.usagePopoverOpen) {
    pop.hidden = true;
    return;
  }
  const { sessionEl, footerEl } = ensureUsagePopoverShell(pop);
  if (!sessionEl || !footerEl) return;
  sessionEl.innerHTML = buildUsageSessionBodyHtml(state.usage, state.agentTier);
  const canExport = Array.isArray(state.items) && state.items.length > 0;
  const canCompact = Boolean(state.sessionId);
  const compactDisabled = state.isGenerating ||
    (state.sessionId ? state.activeTurns.has(state.sessionId) : false);
  footerEl.innerHTML = buildUsageFooterHtml(canExport, canCompact, compactDisabled);
  pop.hidden = false;
  const closeBtn = $('rs-usage-close-btn');
  if (closeBtn) closeBtn.onclick = () => closeUsagePopover();
  const exportBtn = $('rs-usage-export-btn');
  if (exportBtn) {
    exportBtn.onclick = () => {
      closeUsagePopover();
      appHooks.exportCurrentSessionMarkdown();
    };
  }
  const compactBtn = $('rs-usage-compact-btn');
  if (compactBtn) {
    compactBtn.onclick = () => {
      closeUsagePopover();
      invokeCompactCurrentSession();
    };
  }
}

export function applyUsageUpdate(rawObj: unknown): void {
  const parsed = extractWebUsage(rawObj);
  if (!parsed) return;
  if (state.isReplaying) {
    state.replayUsage = mergeWebUsage(state.replayUsage, parsed);
    return;
  }
  state.usage = mergeWebUsage(state.usage, parsed);
  renderUsagePill();
}

export function applyUsageFromResult(result: unknown): void {
  if (!isRecord(result)) return;
  if (result._meta) applySessionMetaTier(result._meta);
  if (!isRecord(result.usage)) return;
  const payload = result.cost && !result.usage.cost
    ? { ...result.usage, cost: result.cost }
    : result.usage;
  applyUsageUpdate(payload);
}

export function bindUsagePopoverControls(): void {
  if (usagePopoverControlsBound || typeof document === 'undefined') return;
  usagePopoverControlsBound = true;
  const pill = $('rs-usage-pill');
  if (pill) {
    pill.addEventListener('click', (ev: Event) => {
      ev.stopPropagation();
      toggleUsagePopover(false);
    });
  }
  document.addEventListener('click', (ev: Event) => {
    if (!state.usagePopoverOpen || suppressUsageOutsideClick) return;
    const pop = $('rs-usage-popover');
    if (
      pop &&
      !elementContainsTarget(pop, ev.target) &&
      ev.target !== pill &&
      !elementContainsTarget(pill, ev.target)
    ) {
      closeUsagePopover();
    }
  });
  document.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key === 'Escape' && state.usagePopoverOpen) closeUsagePopover();
  });
}

appHooks.renderUsagePill = renderUsagePill;
