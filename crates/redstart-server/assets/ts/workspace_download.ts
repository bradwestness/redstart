/** Workspace file download helpers and `file://` href resolution for the Web UI. */
import { getBasePrefix, getErrorMessage, getToken } from '@rs/dom';
import { authHeaders } from '@rs/api';
import { isDownloadableArtifactPath } from '@rs/markdown';
import { showTransientNotice, state } from '@rs/state';

export interface ResolvedWorkspaceFileHref {
  path: string;
  isArtifact: boolean;
  isRelative: boolean;
}

export function buildWorkspaceDownloadUrl(filePath: string, cwdOverride?: string | null): string {
  const cwd = cwdOverride || state.cwd || '.';
  const q = `cwd=${encodeURIComponent(cwd)}&path=${encodeURIComponent(filePath)}`;
  return `${getBasePrefix()}/workspace/download?${q}`;
}

function triggerAnchorDownload(href: string, filename: string): void {
  const a = document.createElement('a');
  a.href = href;
  a.download = filename || 'download';
  a.rel = 'noopener noreferrer';
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => a.remove(), 200);
}

export async function downloadWorkspaceFile(
  filePath: string,
  cwdOverride?: string | null,
): Promise<void> {
  if (!filePath) return;
  const url = buildWorkspaceDownloadUrl(filePath, cwdOverride);
  const baseName = String(filePath).split(/[\\/]/).pop() || 'download';
  if (!getToken()) {
    // Cookie / Tailscale auth: run a lightweight HEAD preflight so failures surface a clean notice
    // instead of a broken Chrome "Site wasn't available" download entry, then stream natively via <a>.
    try {
      const pre = await fetch(url, { method: 'HEAD' });
      if (!pre.ok) {
        // Older servers without HEAD support return 405 — fall through to native GET download.
        if (pre.status !== 405) {
          const errHdr = (pre.headers.get('X-Redstart-Error') || '').trim();
          showTransientNotice(`Download failed: ${errHdr || `HTTP ${pre.status}`}`);
          return;
        }
      }
    } catch (err) {
      showTransientNotice(`Download failed: ${getErrorMessage(err, 'network error')}`);
      return;
    }
    triggerAnchorDownload(url, baseName);
    return;
  }
  // Bearer-token mode: authenticate via Authorization header so the secret token never enters browser download history.
  try {
    const res = await fetch(url, { headers: authHeaders() });
    if (!res.ok) {
      const msg = (await res.text().catch(() => '')).trim() || `HTTP ${res.status}`;
      showTransientNotice(`Download failed: ${msg}`);
      return;
    }
    const cd = res.headers.get('Content-Disposition') || '';
    const match = /filename="?([^";\r\n]+)"?/i.exec(cd);
    const filename = (match?.[1] ? match[1].trim() : '') || baseName;
    const blob = await res.blob();
    const objUrl = URL.createObjectURL(blob);
    triggerAnchorDownload(objUrl, filename);
    setTimeout(() => {
      try {
        URL.revokeObjectURL(objUrl);
      } catch {
        /* ignore revoke error */
      }
    }, 60_000);
  } catch (err) {
    showTransientNotice(`Download failed: ${getErrorMessage(err, 'network error')}`);
  }
}

function isWindowsPath(p: string): boolean {
  return /^(?:[a-zA-Z]:(?:[\\/]|$)|\/[a-zA-Z]:[\\/]|\\\\\?\\|(?:\\\\|\/\/)[^\\/])/.test(p);
}

function normalizeWorkspacePath(p: string): string {
  let s = p;
  if (isWindowsPath(s)) {
    if (/^\\\\\?\\unc\\/i.test(s)) s = `//${s.slice(8)}`;
    else if (/^\\\\\?\\[a-zA-Z]:[\\/]/.test(s)) s = s.slice(4);
    s = s.replace(/\\/g, '/');
    if (/^\/[a-zA-Z]:\//.test(s)) s = s.slice(1);
    return s.replace(/\/+$/, '');
  }
  return s.replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
}

export function resolveWorkspaceFileHref(
  fileHref: string | null | undefined,
  cwdOverride?: string | null,
): ResolvedWorkspaceFileHref | null {
  const raw = String(fileHref || '').trim();
  if (!/^file:\/\//i.test(raw)) return null;
  let stripped = (raw.replace(/^file:\/\//i, '').split('#')[0] ?? '').split('?')[0] ?? '';
  try {
    stripped = decodeURIComponent(stripped);
  } catch {
    /* keep undecoded path */
  }
  if (!stripped) return null;
  if (/^\/[a-zA-Z]:[\\/]/.test(stripped)) {
    stripped = stripped.slice(1).replace(/\\/g, '/');
  }
  const isArtifact = isDownloadableArtifactPath(stripped);
  const normCwd = normalizeWorkspacePath(cwdOverride || state.cwd || '');
  const normPath = normalizeWorkspacePath(stripped);
  if (normCwd) {
    if (isWindowsPath(normCwd) && isWindowsPath(normPath)) {
      const cwdParts = normCwd.split('/');
      const pathParts = normPath.split('/');
      if (
        pathParts.length > cwdParts.length &&
        cwdParts.every((seg, i) => seg.toLowerCase() === pathParts[i]!.toLowerCase())
      ) {
        return {
          path: pathParts.slice(cwdParts.length).join('/'),
          isArtifact,
          isRelative: true,
        };
      }
    } else if (normPath.startsWith(`${normCwd}/`)) {
      return { path: normPath.slice(normCwd.length + 1), isArtifact, isRelative: true };
    }
  }
  return { path: stripped, isArtifact, isRelative: false };
}

export function formatFileSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}
