/** Thin workspace LSP diagnostics badge enhancer for the Changes inspector panel. */
import { apiGet } from '@rs/api';
import { isRecord } from '@rs/dom';
import * as ps from '@rs/panel_store';
import { state } from '@rs/state';

export interface LspFileDiagnosticSummary {
  readonly path: string;
  readonly errors: number;
  readonly warnings: number;
  readonly infos: number;
  readonly hints: number;
}

export interface LspDiagnosticsSnapshot {
  readonly available: boolean;
  readonly language: string | null;
  readonly serverName: string | null;
  readonly totalErrors: number;
  readonly totalWarnings: number;
  readonly files: readonly LspFileDiagnosticSummary[];
}

const ICON_ERR =
  '<svg class="rs-icon" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/></svg>';
const ICON_WARN =
  '<svg class="rs-icon" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><path d="M12 9v4"/><path d="M12 17h.01"/></svg>';

function normalizeRelPath(raw: string): string {
  return raw.trim().replaceAll('\\', '/').replace(/^\.\//, '');
}

function asCount(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? Math.floor(v) : 0;
}

/** Parses `/api/workspace/diagnostics` JSON into a compact typed snapshot. */
export function parseLspDiagnosticsSnapshot(raw: unknown): LspDiagnosticsSnapshot | null {
  if (!isRecord(raw)) return null;
  const available = raw.available === true;
  const filesRaw = Array.isArray(raw.files) ? raw.files : [];
  const files: LspFileDiagnosticSummary[] = [];
  for (const entry of filesRaw) {
    if (!isRecord(entry) || typeof entry.path !== 'string') continue;
    const path = normalizeRelPath(entry.path);
    if (!path) continue;
    files.push({
      path,
      errors: asCount(entry.errors),
      warnings: asCount(entry.warnings),
      infos: asCount(entry.infos),
      hints: asCount(entry.hints),
    });
  }
  return {
    available,
    language: typeof raw.language === 'string' && raw.language ? raw.language : null,
    serverName: typeof raw.server_name === 'string' && raw.server_name ? raw.server_name : null,
    totalErrors: asCount(raw.total_errors),
    totalWarnings: asCount(raw.total_warnings),
    files,
  };
}

function makeBadgePill(kindClass: string, iconSvg: string, countValue: number): HTMLSpanElement {
  const el = document.createElement('span');
  el.className = `rs-lsp-badge ${kindClass}`;
  const icon = document.createElement('span');
  icon.className = 'rs-lsp-badge-icon';
  icon.innerHTML = iconSvg;
  const count = document.createElement('span');
  count.textContent = String(countValue);
  el.appendChild(icon);
  el.appendChild(count);
  return el;
}

function buildBadgePair(
  className: string,
  errors: number,
  warnings: number,
  serverName: string | null,
): HTMLSpanElement {
  const wrap = document.createElement('span');
  wrap.className = className;
  const prefix = serverName ? `${serverName}: ` : '';
  const parts: string[] = [];
  if (errors > 0) parts.push(`${errors} error${errors === 1 ? '' : 's'}`);
  if (warnings > 0) parts.push(`${warnings} warning${warnings === 1 ? '' : 's'}`);
  wrap.title = `${prefix}${parts.join(', ')}`;
  if (errors > 0) wrap.appendChild(makeBadgePill('err', ICON_ERR, errors));
  if (warnings > 0) wrap.appendChild(makeBadgePill('warn', ICON_WARN, warnings));
  return wrap;
}

/** Applies or clears inline LSP diagnostic badges inside the Changes inspector panel. */
export function applyLspDiagnosticsBadges(
  changesPanel: HTMLElement,
  snapshot: LspDiagnosticsSnapshot | null,
): void {
  for (const sel of ['.rs-lsp-summary-badges', '.rs-lsp-file-badges']) {
    changesPanel.querySelectorAll(sel).forEach((el) => el.remove());
  }
  if (!snapshot || !snapshot.available) return;
  if (snapshot.totalErrors === 0 && snapshot.totalWarnings === 0) return;

  const summaryEl = changesPanel.querySelector<HTMLElement>('.rs-git-summary');
  if (summaryEl) {
    summaryEl.appendChild(
      buildBadgePair(
        'rs-lsp-summary-badges',
        snapshot.totalErrors,
        snapshot.totalWarnings,
        snapshot.serverName,
      ),
    );
  }

  const byPath = new Map<string, LspFileDiagnosticSummary>();
  for (const file of snapshot.files) {
    if (file.errors > 0 || file.warnings > 0) {
      byPath.set(file.path, file);
    }
  }
  if (byPath.size === 0) return;

  changesPanel.querySelectorAll<HTMLElement>('.rs-file-row[data-preview-diff]').forEach((row) => {
    const key = normalizeRelPath(row.dataset.previewDiff || '');
    const entry = byPath.get(key);
    if (!entry) return;
    const badges = buildBadgePair(
      'rs-lsp-file-badges',
      entry.errors,
      entry.warnings,
      snapshot.serverName,
    );
    const statsEl = row.querySelector<HTMLElement>('.rs-file-stats');
    if (statsEl && statsEl.parentElement === row) {
      row.insertBefore(badges, statsEl);
    } else {
      row.appendChild(badges);
    }
  });
}

/** Fetches workspace diagnostics for `cwd` and patches badges onto `changesPanel` if still current. */
export async function syncLspDiagnosticsBadges(
  changesPanel: HTMLElement,
  cwd: string,
): Promise<void> {
  const reqCwd = (cwd || '').trim();
  if (!reqCwd) return;
  await ps.panelEffects.runLatest(ps.PANEL_EFFECT_SLOTS.LSP_DIAGNOSTICS, async (ctx) => {
    try {
      const raw = await apiGet<unknown>(
        `/api/workspace/diagnostics?cwd=${encodeURIComponent(reqCwd)}`,
        { signal: ctx.signal },
      );
      if (!ctx.isCurrent() || state.cwd !== reqCwd || !changesPanel.isConnected) return;
      applyLspDiagnosticsBadges(changesPanel, parseLspDiagnosticsSnapshot(raw));
    } catch {
      /* LSP diagnostics are best-effort; never disrupt git changes view */
    }
  });
}

export function resetLspBadgesForTest(): void {
  ps.panelEffects.cancel(ps.PANEL_EFFECT_SLOTS.LSP_DIAGNOSTICS);
}
