/** DOM anchor lookup, viewport visibility, overlay detection, nudge specs, and coach-mark rendering. */
import { $, lucideSvg } from '@rs/dom';
import { appHooks, state } from '@rs/state';

export type NudgeId =
  | 'hands_free_mode'
  | 'host_switcher'
  | 'file_mentions'
  | 'slash_commands'
  | 'prompt_queue'
  | 'diagram_export'
  | 'git_actions';

export type ActiveNudgeId = NudgeId | 'server_update';

export type NudgeTipState = 'active' | 'dismissed' | 'used';

export const ALL_NUDGE_IDS: readonly NudgeId[] = [
  'hands_free_mode',
  'host_switcher',
  'file_mentions',
  'slash_commands',
  'prompt_queue',
  'diagram_export',
  'git_actions',
];

export interface WebNudgeSpec {
  id: NudgeId;
  title: string;
  body: string;
  anchorSelector: string;
  priority: number;
  isContextualMatch: () => boolean;
}

let multipleHostsAvailable = false;

export function setHasMultipleHosts(value: boolean): void {
  multipleHostsAvailable = Boolean(value);
}

export function getHasMultipleHosts(): boolean {
  return multipleHostsAvailable;
}

export function isNudgeTipState(v: unknown): v is NudgeTipState {
  return v === 'active' || v === 'dismissed' || v === 'used';
}

export function isNudgeId(v: string): v is NudgeId {
  return (ALL_NUDGE_IDS as readonly string[]).includes(v);
}

export const WEB_NUDGES: readonly WebNudgeSpec[] = [
  {
    id: 'diagram_export',
    title: 'Export diagrams in multiple formats',
    body: 'Click Export on any diagram to download SVG, high-res PNG, or Mermaid source.',
    anchorSelector:
      '.rs-svg-card[data-svg-ready="1"] .rs-svg-dl:not([hidden]), .rs-svg-card[data-svg-ready="1"]',
    priority: 10,
    isContextualMatch: () => Boolean(document.querySelector('.rs-svg-card[data-svg-ready="1"]')),
  },
  {
    id: 'git_actions',
    title: 'Stage, commit & push in-app',
    body:
      'Open Workspace Changes to stage files, commit, switch branches, or push without spending an agent turn.',
    anchorSelector: '#rs-branch-pill:not([hidden]), #rs-ws-toggle-btn',
    priority: 20,
    isContextualMatch: () => (state.gitStatus?.files?.length ?? 0) > 0,
  },
  {
    id: 'host_switcher',
    title: 'Switch hosts & manage peers',
    body:
      'Click your hostname to jump between tailnet machines, wake sleeping hosts, or sync settings.',
    anchorSelector: '#rs-host-switcher-btn',
    priority: 30,
    isContextualMatch: () =>
      multipleHostsAvailable && Boolean(state.ws && state.ws.readyState === WebSocket.OPEN),
  },
  {
    id: 'file_mentions',
    title: 'Reference files with @',
    body:
      'Type @ followed by a filename to search and attach workspace files directly into your prompt.',
    anchorSelector: '#rs-prompt-input',
    priority: 40,
    isContextualMatch: () => state.wsFiles.length > 0,
  },
  {
    id: 'slash_commands',
    title: 'Quick commands with /',
    body: 'Type / to browse agent slash commands, /compact, /usage, or installed skills.',
    anchorSelector: '#rs-prompt-input',
    priority: 50,
    isContextualMatch: () =>
      Boolean(state.ws && state.ws.readyState === WebSocket.OPEN) &&
      (state.slashCommands.length > 0 || state.items.length > 0),
  },
  {
    id: 'prompt_queue',
    title: 'Queue follow-ups while busy',
    body:
      'Send another message while an agent is replying to queue it—or switch to Interrupt mode in Preferences.',
    anchorSelector: '#rs-send-btn',
    priority: 60,
    isContextualMatch: () => state.items.length >= 2,
  },
];

export function hasPendingInteractive(): boolean {
  if (appHooks.getActivePendingElicitation()) return true;
  if (
    state.items.some((it) =>
      (it.type === 'permission' || it.type === 'elicitation') && !it.resolved
    )
  ) {
    return true;
  }
  if (state.sessionId) {
    if (state.pendingPermissions.get(state.sessionId)?.some((p) => !p.resolved)) return true;
    if (state.pendingElicitations.get(state.sessionId)?.some((e) => !e.resolved)) return true;
  }
  if (
    document.querySelector('.rs-perm-card:not(.resolved)') ||
    document.querySelector('.rs-elicit-card:not(.resolved)')
  ) {
    return true;
  }
  return false;
}

export const POPOVER_ID = 'rs-nudge-popover';
export const ANCHOR_RING_CLASS = 'rs-nudge-anchor-ring';

export const BLOCKING_OVERLAY_IDS: readonly string[] = [
  'rs-usage-popover',
  'rs-attention-popover',
  'rs-config-popover',
  'rs-slash-popup',
  'rs-drop-overlay',
];

const RELEASE_VERSION_RE = /^[0-9][0-9A-Za-z.+-]{0,63}$/;

export function normalizeReleaseVersion(raw: unknown): string {
  if (typeof raw !== 'string') return '';
  const stripped = raw.trim().replace(/^[vV]/, '');
  return RELEASE_VERSION_RE.test(stripped) ? stripped : '';
}

export function buildServerUpdatePopoverContent(
  latestVersion: string,
  currentVersion: string,
): NudgePopoverContent {
  const fromPart = currentVersion ? ` (running v${currentVersion})` : '';
  return {
    id: 'server_update',
    title: `Update available: v${latestVersion}`,
    body:
      `redstart-server v${latestVersion} is ready${fromPart}. Update in place and restart cleanly.`,
    icon: 'download',
    primaryLabel: 'Update now',
    secondaryLabel: 'Later',
  };
}

export interface NudgePopoverContent {
  id: string;
  title: string;
  body: string;
  icon?: 'sparkles' | 'download';
  primaryLabel?: string;
  secondaryLabel?: string;
}

export interface NudgePopoverCallbacks {
  onDismiss: () => void;
  onDisable: () => void;
  onPrimary?: () => void;
  onSecondary?: () => void;
}

export function isElementVisibleForAnchor(el: HTMLElement | null): el is HTMLElement {
  if (!el || el.hidden || !el.isConnected) return false;
  if (typeof el.getBoundingClientRect !== 'function') return true;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1280;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 800;
  return rect.right > 0 && rect.left < vw && rect.bottom > 0 && rect.top < vh;
}

export function findAnchorElement(selector: string): HTMLElement | null {
  if (typeof document === 'undefined') return null;
  for (const part of selector.split(',')) {
    const sel = part.trim();
    if (!sel) continue;
    const list = typeof document.querySelectorAll === 'function'
      ? Array.from(document.querySelectorAll<HTMLElement>(sel))
      : [];
    for (const candidate of list) {
      if (isElementVisibleForAnchor(candidate)) return candidate;
    }
    if (list.length === 0) {
      const single = document.querySelector<HTMLElement>(sel);
      if (isElementVisibleForAnchor(single)) return single;
    }
  }
  return null;
}

export function hasBlockingWebOverlay(): boolean {
  if (typeof document === 'undefined') return true;
  if (document.querySelector('dialog[open]')) return true;
  const shell = document.querySelector<HTMLElement>('.rs-shell');
  if (
    shell &&
    (shell.classList.contains('show-mobile-sidebar') ||
      shell.classList.contains('show-mobile-inspector'))
  ) {
    return true;
  }
  for (const id of BLOCKING_OVERLAY_IDS) {
    const el = $(id);
    if (el && !el.hidden) return true;
  }
  if (document.querySelector('.rs-svg-export-menu')) return true;
  return false;
}

function isSvgExportMenuNode(node: Node): boolean {
  const cls = (node as { classList?: { contains?: (c: string) => boolean } })?.classList;
  return Boolean(cls && typeof cls.contains === 'function' && cls.contains('rs-svg-export-menu'));
}

function hasSvgExportMenuMutation(records: MutationRecord[]): boolean {
  for (const rec of records) {
    for (const n of Array.from(rec.addedNodes || [])) {
      if (isSvgExportMenuNode(n)) return true;
    }
    for (const n of Array.from(rec.removedNodes || [])) {
      if (isSvgExportMenuNode(n)) return true;
    }
  }
  return false;
}

/**
 * Watches modals, mobile drawers, non-dialog popovers, drop overlay, and SVG export menus so an
 * active nudge hides immediately when any blocking surface opens and re-evaluates when cleared.
 */
export function observeWebBlockingOverlays(
  onBlocked: () => void,
  onCleared: () => void,
): (() => void) | null {
  if (typeof MutationObserver !== 'function' || typeof document === 'undefined') return null;
  const observers: MutationObserver[] = [];
  const handleOverlayChange = (): void => {
    if (hasBlockingWebOverlay()) onBlocked();
    else onCleared();
  };
  if (document.body) {
    const dialogObs = new MutationObserver(handleOverlayChange);
    dialogObs.observe(document.body, {
      attributes: true,
      attributeFilter: ['open'],
      subtree: true,
    });
    observers.push(dialogObs);

    const bodyChildObs = new MutationObserver((records: MutationRecord[]) => {
      if (hasSvgExportMenuMutation(records)) handleOverlayChange();
    });
    bodyChildObs.observe(document.body, { childList: true });
    observers.push(bodyChildObs);
  }
  const shell = document.querySelector('.rs-shell');
  if (shell) {
    const shellObs = new MutationObserver(handleOverlayChange);
    shellObs.observe(shell, { attributes: true, attributeFilter: ['class'] });
    observers.push(shellObs);
  }
  const overlayEls = BLOCKING_OVERLAY_IDS.map((id) => $(id)).filter(
    (el): el is HTMLElement => el !== null,
  );
  if (overlayEls.length > 0) {
    const hiddenObs = new MutationObserver(handleOverlayChange);
    for (const el of overlayEls) {
      hiddenObs.observe(el, { attributes: true, attributeFilter: ['hidden'] });
    }
    observers.push(hiddenObs);
  }
  if (observers.length === 0) return null;
  return () => {
    for (const obs of observers) obs.disconnect();
  };
}

export function positionNudgePopover(pop: HTMLElement, anchor: HTMLElement): void {
  if (typeof anchor.getBoundingClientRect !== 'function') return;
  const rect = anchor.getBoundingClientRect();
  const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1280;
  const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 800;
  const popWidth = Math.min(300, Math.max(220, vw - 24));
  const estHeight = pop.offsetHeight || 128;
  const margin = 12;
  const gap = 10;

  const placeAbove = rect.bottom + gap + estHeight > vh - margin &&
    rect.top - gap - estHeight >= margin;
  const top = placeAbove
    ? Math.max(margin, rect.top - estHeight - gap)
    : Math.min(vh - estHeight - margin, rect.bottom + gap);
  const anchorCenterX = rect.left + rect.width / 2;
  const left = Math.max(margin, Math.min(vw - popWidth - margin, anchorCenterX - popWidth / 2));
  const arrowLeft = Math.max(18, Math.min(popWidth - 18, anchorCenterX - left));

  pop.dataset.placement = placeAbove ? 'top' : 'bottom';
  pop.style.width = `${popWidth}px`;
  pop.style.left = `${Math.round(left)}px`;
  pop.style.top = `${Math.round(top)}px`;
  if (typeof pop.style.setProperty === 'function') {
    pop.style.setProperty('--rs-nudge-arrow-x', `${Math.round(arrowLeft)}px`);
  }
}

export function buildNudgePopoverElement(
  spec: NudgePopoverContent,
  callbacks: NudgePopoverCallbacks,
): HTMLDivElement {
  const pop = document.createElement('div');
  pop.id = POPOVER_ID;
  pop.className = 'rs-nudge-popover';
  pop.setAttribute('role', 'status');
  pop.setAttribute('aria-live', 'polite');
  pop.dataset.nudgeId = spec.id;
  const iconName = spec.icon ?? 'sparkles';
  const primaryLabel = spec.primaryLabel ?? 'Got it';
  const secondaryLabel = spec.secondaryLabel ?? "Don't show tips";

  const arrow = document.createElement('div');
  arrow.className = 'rs-nudge-arrow';
  arrow.setAttribute('aria-hidden', 'true');
  pop.appendChild(arrow);

  const hdr = document.createElement('div');
  hdr.className = 'rs-nudge-hdr';
  const titleWrap = document.createElement('span');
  titleWrap.className = 'rs-nudge-title';
  const iconSpan = document.createElement('span');
  iconSpan.innerHTML = lucideSvg(iconName, 14);
  const titleText = document.createElement('span');
  titleText.textContent = spec.title;
  titleWrap.appendChild(iconSpan);
  titleWrap.appendChild(titleText);

  const dismissBtn = document.createElement('button');
  dismissBtn.type = 'button';
  dismissBtn.className = 'rs-mini-icon-btn';
  dismissBtn.setAttribute('data-nudge-dismiss', '');
  dismissBtn.setAttribute('aria-label', 'Dismiss tip');
  dismissBtn.innerHTML = lucideSvg('x', 13);
  dismissBtn.addEventListener('click', callbacks.onDismiss);
  hdr.appendChild(titleWrap);
  hdr.appendChild(dismissBtn);
  pop.appendChild(hdr);

  const bodyEl = document.createElement('p');
  bodyEl.className = 'rs-nudge-body';
  bodyEl.textContent = spec.body;
  pop.appendChild(bodyEl);

  const actions = document.createElement('div');
  actions.className = 'rs-nudge-actions';
  const secondaryBtn = document.createElement('button');
  secondaryBtn.type = 'button';
  secondaryBtn.className = 'rs-nudge-mute';
  secondaryBtn.setAttribute('data-nudge-disable', '');
  secondaryBtn.textContent = secondaryLabel;
  secondaryBtn.addEventListener('click', callbacks.onSecondary ?? callbacks.onDisable);

  const primaryBtn = document.createElement('button');
  primaryBtn.type = 'button';
  primaryBtn.className = 'rs-sm-btn rs-btn-accent';
  primaryBtn.setAttribute('data-nudge-got-it', '');
  primaryBtn.textContent = primaryLabel;
  primaryBtn.addEventListener('click', callbacks.onPrimary ?? callbacks.onDismiss);

  actions.appendChild(secondaryBtn);
  actions.appendChild(primaryBtn);
  pop.appendChild(actions);
  return pop;
}
