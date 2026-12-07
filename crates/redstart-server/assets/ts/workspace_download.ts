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
    // Cookie / Tailscale auth: stream directly via native browser download without buffering in RAM.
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

function normalizeHomeAliasPath(p: string): string {
  return p.replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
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
  const isArtifact = isDownloadableArtifactPath(stripped);
  const normCwd = normalizeHomeAliasPath(cwdOverride || state.cwd || '');
  const normPath = normalizeHomeAliasPath(stripped);
  if (normCwd && normPath.startsWith(`${normCwd}/`)) {
    return { path: normPath.slice(normCwd.length + 1), isArtifact, isRelative: true };
  }
  return { path: stripped, isArtifact, isRelative: false };
}

export function formatFileSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}
