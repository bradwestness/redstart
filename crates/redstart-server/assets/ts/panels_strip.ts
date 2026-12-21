/** Collapsible pinned-panel chip strip rendered above the Web UI composer when panels exist. */
import { $, isRecord, lucideSvg } from '@rs/dom';

export interface PanelStripItem {
  panelId: string;
  title: string;
  icon: string;
  isLive: boolean;
}

const PANEL_ICON_PATHS: Record<string, string> = {
  layout_grid:
    '<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>',
  activity:
    '<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>',
  check_square:
    '<path d="m9 11 3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>',
  table:
    '<path d="M12 3v18"/><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/>',
  code: '<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>',
  terminal: '<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>',
  git_branch:
    '<line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>',
  cpu:
    '<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>',
  alert_triangle:
    '<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
  sparkles:
    '<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>',
  list:
    '<line x1="8" x2="21" y1="6" y2="6"/><line x1="8" x2="21" y1="12" y2="12"/><line x1="8" x2="21" y1="18" y2="18"/><line x1="3" x2="3.01" y1="6" y2="6"/><line x1="3" x2="3.01" y1="12" y2="12"/><line x1="3" x2="3.01" y1="18" y2="18"/>',
  file_text:
    '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>',
  gauge: '<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>',
};

let stripBound = false;
let stripCollapsed = false;
let pendingFocusPanelId: string | null = null;
let highlightTimer: ReturnType<typeof setTimeout> | null = null;
let lastStripItems: PanelStripItem[] = [];

function panelIconSvg(icon: string): string {
  const path = PANEL_ICON_PATHS[icon] ?? PANEL_ICON_PATHS.layout_grid;
  return `<svg class="rs-icon" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${path}</svg>`;
}

export function extractPanelStripItemsFromJson(res: unknown): PanelStripItem[] {
  if (!isRecord(res) || !Array.isArray(res.panels)) return [];
  const items: PanelStripItem[] = [];
  for (const raw of res.panels) {
    if (!isRecord(raw)) continue;
    const panelId = typeof raw.panel_id === 'string' ? raw.panel_id.trim() : '';
    const title = typeof raw.title === 'string' ? raw.title.trim() : '';
    if (!panelId || !title) continue;
    const icon = typeof raw.icon === 'string' ? raw.icon : 'layout_grid';
    items.push({ panelId, title, icon, isLive: isRecord(raw.live_binding) });
  }
  return items;
}

interface PanelCardLike {
  dataset: Record<string, string | undefined>;
  querySelector: (selector: string) => { textContent: string | null } | null;
}

interface PanelDeckLike {
  querySelectorAll: (selector: string) => Iterable<PanelCardLike>;
}

export function extractPanelStripItemsFromDeck(deck: PanelDeckLike | null): PanelStripItem[] {
  if (!deck) return [];
  const cards = deck.querySelectorAll('.rs-panel-card[data-panel-id]');
  const items: PanelStripItem[] = [];
  for (const card of cards) {
    const panelId = (card.dataset.panelId || '').trim();
    const title = (
      card.dataset.panelTitle ||
      card.querySelector('.rs-panel-card-title')?.textContent ||
      ''
    ).trim();
    if (!panelId || !title) continue;
    items.push({
      panelId,
      title,
      icon: card.dataset.panelIcon || 'layout_grid',
      isLive: card.dataset.panelLive === 'true',
    });
  }
  return items;
}

function clearElementChildren(el: Element): void {
  while (el.firstElementChild) el.removeChild(el.firstElementChild);
  el.innerHTML = '';
}

export function renderPanelsStrip(items: PanelStripItem[]): void {
  lastStripItems = items.slice();
  const strip = $('rs-panels-strip');
  if (!strip || typeof document === 'undefined' || typeof document.createElement !== 'function') {
    return;
  }
  if (items.length === 0) {
    strip.hidden = true;
    clearElementChildren(strip);
    return;
  }
  strip.hidden = false;
  strip.classList.toggle('is-collapsed', stripCollapsed);
  clearElementChildren(strip);

  const hdr = document.createElement('button');
  hdr.type = 'button';
  hdr.className = 'rs-panels-strip-hdr';
  hdr.dataset.panelsStripToggle = 'true';
  hdr.setAttribute('aria-expanded', stripCollapsed ? 'false' : 'true');

  const labelWrap = document.createElement('span');
  labelWrap.className = 'rs-panels-strip-label-wrap';
  const label = document.createElement('span');
  label.className = 'rs-panels-strip-label';
  label.textContent = 'Panels';
  const count = document.createElement('span');
  count.className = 'rs-tab-badge';
  count.textContent = String(items.length);
  labelWrap.appendChild(label);
  labelWrap.appendChild(count);

  const chev = document.createElement('span');
  chev.className = 'rs-panels-strip-chev';
  chev.innerHTML = lucideSvg('chevronRight', 13);

  hdr.appendChild(labelWrap);
  hdr.appendChild(chev);
  strip.appendChild(hdr);

  if (stripCollapsed) return;

  const chips = document.createElement('div');
  chips.className = 'rs-panels-strip-chips';
  for (const item of items) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'rs-panels-strip-chip';
    btn.dataset.stripPanelId = item.panelId;
    btn.title = item.title;

    const iconEl = document.createElement('span');
    iconEl.className = 'rs-panels-strip-chip-icon';
    iconEl.innerHTML = panelIconSvg(item.icon);
    btn.appendChild(iconEl);

    const titleEl = document.createElement('span');
    titleEl.className = 'rs-panels-strip-chip-title';
    titleEl.textContent = item.title;
    btn.appendChild(titleEl);

    if (item.isLive) {
      const dot = document.createElement('span');
      dot.className = 'rs-panels-strip-live-dot';
      dot.title = 'Live panel';
      btn.appendChild(dot);
    }
    chips.appendChild(btn);
  }
  strip.appendChild(chips);
}

export function setPendingPanelFocus(panelId: string | null): void {
  pendingFocusPanelId = panelId ? panelId.trim() || null : null;
}

export function focusDynamicPanelCard(panelId: string): boolean {
  const container = $('rs-inspector-panel-panels');
  if (!container) return false;
  const cards = container.querySelectorAll<HTMLElement>('.rs-panel-card[data-panel-id]');
  let match: HTMLElement | null = null;
  for (const card of cards) {
    card.classList.remove('is-highlighted');
    if (card.dataset.panelId === panelId) match = card;
  }
  if (!match) return false;
  pendingFocusPanelId = null;
  match.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
  match.classList.add('is-highlighted');
  if (highlightTimer !== null) clearTimeout(highlightTimer);
  highlightTimer = setTimeout(() => {
    match?.classList.remove('is-highlighted');
    highlightTimer = null;
  }, 1800);
  return true;
}

export function consumePendingPanelFocus(): void {
  if (!pendingFocusPanelId) return;
  focusDynamicPanelCard(pendingFocusPanelId);
}

export function bindPanelsStripEvents(onOpenPanel: (panelId: string) => void): void {
  if (stripBound || typeof document === 'undefined') return;
  const strip = $('rs-panels-strip');
  if (!strip) return;
  stripBound = true;
  strip.addEventListener('click', (ev) => {
    const rawTarget = ev.target;
    if (!rawTarget || typeof rawTarget !== 'object') return;
    const target = rawTarget as Partial<Element>;
    if (typeof target.closest !== 'function') return;
    if (target.closest('button.rs-panels-strip-hdr')) {
      stripCollapsed = !stripCollapsed;
      renderPanelsStrip(lastStripItems);
      return;
    }
    const chip = target.closest('button.rs-panels-strip-chip') as HTMLElement | null;
    const panelId = chip?.dataset?.stripPanelId;
    if (panelId) onOpenPanel(panelId);
  });
}

export function resetPanelsStripForTest(): void {
  stripBound = false;
  stripCollapsed = false;
  pendingFocusPanelId = null;
  lastStripItems = [];
  if (highlightTimer !== null) {
    clearTimeout(highlightTimer);
    highlightTimer = null;
  }
}
