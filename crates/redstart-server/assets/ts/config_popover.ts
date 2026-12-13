/** Session config option chips/popover (re-exports New Session directory browser helpers). */
import { rpcCall } from '@rs/api';
import { $, escapeHtml, getErrorMessage, isRecord, lucideSvg } from '@rs/dom';
import {
  bindNewSessionDirControls,
  dedupeRecentDirectories,
  ensureDirBrowserDelegation,
  extractResponseDirHostId,
  getActiveDirHostId,
  loadDirSuggestions,
  openNewSessionDialog,
  renderDirBrowserNotice,
  renderRecentDirectories,
  resetDirBrowserForTest,
} from '@rs/dir_browser';
import {
  appHooks,
  isConfigOptionAvailable,
  normalizeConfigOption,
  showTransientNotice,
  state,
} from '@rs/state';
import type { ConfigOption, ConfigOptionChoice, ConfigOptionGroup } from '@rs/types';
import { renderUsagePill, renderUsagePopover } from '@rs/usage';

export {
  bindNewSessionDirControls,
  dedupeRecentDirectories,
  ensureDirBrowserDelegation,
  extractResponseDirHostId,
  getActiveDirHostId,
  loadDirSuggestions,
  openNewSessionDialog,
  renderDirBrowserNotice,
  renderRecentDirectories,
};

export const AMBIGUOUS_CONFIG_VALUES: ReadonlySet<string> = new Set([
  'auto',
  'off',
  'on',
  'default',
  'low',
  'medium',
  'high',
  'none',
  'ask',
  'allow',
  'deny',
  'enabled',
  'disabled',
]);

interface SetConfigOptionResponse {
  configOptions?: unknown[];
}

function elementContainsTarget(el: HTMLElement | null, target: EventTarget | null): boolean {
  if (!el || !target) return false;
  try {
    return el.contains(target as Node);
  } catch {
    return false;
  }
}

function isConfigChoice(
  entry: ConfigOptionChoice | ConfigOptionGroup,
): entry is ConfigOptionChoice {
  return 'value' in entry;
}

function flattenConfigChoices(
  entries: ReadonlyArray<ConfigOptionChoice | ConfigOptionGroup> | undefined,
): ConfigOptionChoice[] {
  if (!Array.isArray(entries)) return [];
  const choices: ConfigOptionChoice[] = [];
  for (const entry of entries) {
    if (isConfigChoice(entry)) {
      choices.push(entry);
    } else if (Array.isArray(entry.options)) {
      for (const sub of entry.options) {
        choices.push(sub);
      }
    }
  }
  return choices;
}

export function formatConfigChipLabel(
  optionName: string | undefined,
  currentValue: unknown,
  opt: ConfigOption | null = null,
): string {
  const val = String(currentValue || '').trim();
  const metaPrefix = opt?._meta?.redstart?.chipPrefix;
  const isFastModel = Boolean(
    opt && (opt.category === '_redstart_fast_model' || opt.id === 'fast_model'),
  ) || /^fast\s+model$/i.test(String(optionName || '').trim());
  const explicitPrefix = metaPrefix || (isFastModel ? 'Fast' : '');
  if (
    explicitPrefix &&
    val &&
    !val.toLowerCase().startsWith(`${explicitPrefix.toLowerCase()}:`)
  ) {
    return `${explicitPrefix}: ${val}`;
  }
  if (!AMBIGUOUS_CONFIG_VALUES.has(val.toLowerCase())) return val || String(optionName || '');
  const shortName = String(optionName || '')
    .replace(/reasoning\s+/i, '')
    .replace(/thinking\s+/i, '')
    .replace(/approval\s+/i, '')
    .trim() || String(optionName || '').trim();
  return shortName && shortName.toLowerCase() !== val.toLowerCase() ? `${shortName}: ${val}` : val;
}

export function closeConfigPopover(): void {
  if (state.openConfigId == null) return;
  state.openConfigId = null;
  renderConfigPopover();
  renderConfigOptions();
}

export function openConfigPopover(configId: string): void {
  if (state.usagePopoverOpen) {
    state.usagePopoverOpen = false;
    renderUsagePopover();
    renderUsagePill();
  }
  state.openConfigId = state.openConfigId === configId ? null : configId;
  renderConfigOptions();
  renderConfigPopover();
}

export function renderConfigPopover(): void {
  const pop = $('rs-config-popover');
  if (!pop) return;
  const opt = state.openConfigId != null
    ? (state.configOptions || []).find((o) => o && String(o.id) === String(state.openConfigId))
    : null;
  const choices = opt ? flattenConfigChoices(opt.options) : [];
  if (!opt || choices.length <= 1) {
    pop.hidden = true;
    pop.innerHTML = '';
    state.openConfigId = null;
    return;
  }
  const curVal = opt.currentValue !== undefined ? String(opt.currentValue) : '';
  const rowsHtml = choices.map((ch) => {
    const val = String(ch.value);
    const active = val === curVal;
    const desc = ch.description
      ? `<span class="rs-config-opt-desc">${escapeHtml(ch.description)}</span>`
      : '';
    const check = active
      ? `<span class="rs-config-opt-check">${lucideSvg('check', 14)}</span>`
      : '';
    return `<button type="button" class="rs-config-opt-row${
      active ? ' active' : ''
    }" role="option" aria-selected="${active}" data-config-val="${escapeHtml(val)}">` +
      `<span class="rs-config-opt-copy"><span class="rs-config-opt-name">${
        escapeHtml(ch.name || val)
      }</span>${desc}</span>${check}</button>`;
  }).join('');
  pop.innerHTML =
    `<div class="rs-config-pop-hdr"><strong>${escapeHtml(opt.name || String(opt.id))}</strong>` +
    `<button type="button" class="rs-mini-icon-btn" id="rs-config-pop-close" aria-label="Close options">${
      lucideSvg('x', 14)
    }</button></div>` +
    `<div class="rs-config-pop-list">${rowsHtml}</div>`;
  pop.hidden = false;
  const closeBtn = pop.querySelector<HTMLButtonElement>('#rs-config-pop-close');
  if (closeBtn) closeBtn.onclick = () => closeConfigPopover();
  const id = String(opt.id);
  pop.querySelectorAll<HTMLButtonElement>('.rs-config-opt-row').forEach((btn) => {
    btn.onclick = async () => {
      const nextVal = btn.dataset.configVal || '';
      closeConfigPopover();
      const sid = state.sessionId;
      if (!sid || nextVal === curVal) return;
      try {
        const r = await rpcCall<SetConfigOptionResponse>('session/set_config_option', {
          sessionId: sid,
          configId: id,
          value: nextVal,
        });
        if (state.sessionId === sid) {
          if (r && Array.isArray(r.configOptions)) {
            state.configOptions = r.configOptions
              .map(normalizeConfigOption)
              .filter((o): o is ConfigOption => o !== null);
          }
          renderConfigOptions();
        }
      } catch (err) {
        const msg = getErrorMessage(err, '');
        if (msg) showTransientNotice(msg);
      }
    };
  });
}

export function renderConfigOptions(): void {
  const wrap = $('rs-config-chips');
  if (!wrap) return;
  const valid = (state.configOptions || []).filter((o) =>
    isConfigOptionAvailable(o) && flattenConfigChoices(o.options).length > 0
  );
  const desiredIds = new Set(valid.map((o) => String(o.id)));
  if (state.openConfigId != null && !desiredIds.has(String(state.openConfigId))) {
    state.openConfigId = null;
  }
  wrap.innerHTML = '';
  for (const opt of valid) {
    const id = String(opt.id);
    const choices = flattenConfigChoices(opt.options);
    const curChoice = choices.find((ch) => String(ch.value) === String(opt.currentValue));
    const currentLabel = curChoice?.name || String(opt.currentValue || '');
    const chipLabel = formatConfigChipLabel(opt.name, currentLabel, opt);
    const multi = choices.length > 1;
    const isOpen = state.openConfigId === id;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = `rs-config-chip rs-mono${isOpen ? ' active' : ''}${multi ? '' : ' is-static'}`;
    btn.dataset.configId = id;
    btn.title = `${opt.name ?? id}: ${currentLabel}`;
    btn.setAttribute('aria-haspopup', 'listbox');
    btn.setAttribute('aria-expanded', String(isOpen));
    btn.disabled = !multi;
    btn.innerHTML = `<span class="rs-config-chip-lbl">${escapeHtml(chipLabel)}</span>${
      multi ? `<span class="rs-config-chip-chev">${lucideSvg('chevronDown', 12)}</span>` : ''
    }`;
    if (multi) {
      btn.onclick = (ev: MouseEvent) => {
        ev.stopPropagation();
        openConfigPopover(id);
      };
    }
    wrap.appendChild(btn);
  }
  if (state.openConfigId != null) renderConfigPopover();
}

let configPopoverDismissBound = false;

export function resetConfigPopoverForTest(): void {
  configPopoverDismissBound = false;
  resetDirBrowserForTest();
}

export function bindConfigPopoverDismiss(): void {
  if (
    configPopoverDismissBound ||
    typeof document === 'undefined' ||
    typeof document.addEventListener !== 'function'
  ) {
    return;
  }
  configPopoverDismissBound = true;
  document.addEventListener('click', (ev: Event) => {
    if (state.openConfigId == null) return;
    const pop = $('rs-config-popover');
    const chips = $('rs-config-chips');
    if (
      pop &&
      !elementContainsTarget(pop, ev.target) &&
      (!chips || !elementContainsTarget(chips, ev.target))
    ) {
      closeConfigPopover();
    }
  });
  document.addEventListener('keydown', (ev: KeyboardEvent) => {
    if (ev.key === 'Escape' && state.openConfigId != null) closeConfigPopover();
  });
}

bindConfigPopoverDismiss();

appHooks.renderConfigOptions = renderConfigOptions;
appHooks.closeConfigPopover = closeConfigPopover;
appHooks.openConfigPopover = openConfigPopover;
appHooks.openNewSessionDialog = openNewSessionDialog;

const asOptionStr = (v: unknown): string =>
  typeof v === 'string' ? v : (typeof v === 'number' ? String(v) : '');

function buildLegacyOption(
  id: 'mode' | 'model',
  name: string,
  container: unknown,
  keys: readonly [string, string, 'id' | 'modelId'],
): ConfigOption | null {
  if (!isRecord(container)) return null;
  const list = container[keys[0]];
  if (!Array.isArray(list) || !list.length) return null;
  const pick = (e: unknown): string =>
    isRecord(e) ? (asOptionStr(e[keys[2]]) || asOptionStr(e.id)) : '';
  const options = list.flatMap((e) =>
    isRecord(e) ? [{ value: pick(e), name: asOptionStr(e.name) || pick(e) }] : []
  );
  return options.length
    ? { id, name, currentValue: asOptionStr(container[keys[1]]) || pick(list[0]), options }
    : null;
}

export function extractConfigOptions(res: unknown): ConfigOption[] {
  if (!isRecord(res)) return [];
  if (Array.isArray(res.configOptions) && res.configOptions.length) {
    return res.configOptions.map(normalizeConfigOption).filter((o): o is ConfigOption => !!o);
  }
  return [
    buildLegacyOption('mode', 'Mode', res.modes, ['availableModes', 'currentModeId', 'id']),
    buildLegacyOption('model', 'Model', res.models, [
      'availableModels',
      'currentModelId',
      'modelId',
    ]),
  ].filter((o): o is ConfigOption => o !== null);
}
