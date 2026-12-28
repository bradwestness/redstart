/** Semantic Git file-change icons, leading-path formatting, and diffstat visual helpers. */
import { escapeHtml, type LucideIconName, lucideSvg } from '@rs/dom';
import { classifyDiffLineRoles } from '@rs/diff_parse';

export type GitChangeKind = 'add' | 'del' | 'ren' | 'mod' | 'clean';

export interface GitStatusSummary {
  is_repo?: boolean;
  branch?: string | null;
  ahead?: number;
  behind?: number;
  files?: Array<{
    path: string;
    status: string;
    staged?: boolean;
    added?: number;
    removed?: number;
    generated?: boolean;
    vendored?: boolean;
  }>;
}

export interface SplitPath {
  dir: string | null;
  name: string;
}

export interface TreeFile {
  name: string;
  path: string;
  nested?: TreeFile[];
}

export interface TreeNode {
  name: string;
  path: string;
  dirs: TreeNode[];
  files: TreeFile[];
  fileCount: number;
}

interface MutableDir {
  name: string;
  path: string;
  dirs: Map<string, MutableDir>;
  files: TreeFile[];
}

const byTreeName = (a: { name: string }, b: { name: string }): number =>
  a.name.toLowerCase().localeCompare(b.name.toLowerCase());

function nestDirectoryFiles(
  files: TreeFile[],
  nestedChildren?: Readonly<Record<string, readonly string[]>>,
): TreeFile[] {
  if (!nestedChildren || files.length < 2) return files;
  const byPath = new Map<string, TreeFile>();
  for (const f of files) byPath.set(f.path, f);
  const claimed = new Set<string>();
  const childrenByParent = new Map<string, TreeFile[]>();
  for (const parent of files) {
    if (claimed.has(parent.path)) continue;
    const rawChildren = nestedChildren[parent.path];
    if (!rawChildren?.length) continue;
    const matched: TreeFile[] = [];
    for (const childPath of rawChildren) {
      if (childPath === parent.path || claimed.has(childPath)) continue;
      if (childrenByParent.has(childPath)) continue;
      const child = byPath.get(childPath);
      if (!child) continue;
      claimed.add(childPath);
      matched.push(child);
    }
    if (matched.length > 0) {
      matched.sort(byTreeName);
      childrenByParent.set(parent.path, matched);
    }
  }
  if (!claimed.size) return files;
  return files
    .filter((f) => !claimed.has(f.path))
    .map((f) => {
      const nested = childrenByParent.get(f.path);
      return nested ? { ...f, nested } : f;
    });
}

export function buildFileTree(
  paths: readonly string[],
  nestedChildren?: Readonly<Record<string, readonly string[]>>,
  compactFolders = true,
): TreeNode {
  const root: MutableDir = { name: '', path: '', dirs: new Map(), files: [] };
  for (const rawPath of paths) {
    const norm = String(rawPath || '').replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = norm.split('/').filter(Boolean);
    const leaf = parts[parts.length - 1];
    if (!norm || !leaf) continue;
    let node = root;
    for (const seg of parts.slice(0, -1)) {
      let child = node.dirs.get(seg);
      if (!child) {
        const path = node.path ? `${node.path}/${seg}` : seg;
        child = { name: seg, path, dirs: new Map(), files: [] };
        node.dirs.set(seg, child);
      }
      node = child;
    }
    node.files.push({ name: leaf, path: norm });
  }
  const finalize = (d: MutableDir, isRoot: boolean): TreeNode => {
    const dirs = [...d.dirs.values()].sort(byTreeName).map((c) => finalize(c, false));
    const sortedFiles = d.files.slice().sort(byTreeName);
    const fileCount = sortedFiles.length + dirs.reduce((acc, c) => acc + c.fileCount, 0);
    const files = nestDirectoryFiles(sortedFiles, nestedChildren);
    const only = dirs[0];
    if (compactFolders && !isRoot && !files.length && dirs.length === 1 && only) {
      return { ...only, name: `${d.name}/${only.name}` };
    }
    return { name: d.name, path: d.path, dirs, files, fileCount };
  };
  return finalize(root, true);
}

export function collectDirPaths(node: TreeNode, out: string[] = []): string[] {
  for (const d of node.dirs) {
    out.push(d.path);
    collectDirPaths(d, out);
  }
  return out;
}

export interface InferredDiffSummary {
  added: number;
  removed: number;
  status: 'A' | 'D' | 'M';
}

export function classifyGitStatus(status: string | null | undefined): GitChangeKind {
  const s = (status || '').trim().toUpperCase();
  if (!s) return 'clean';
  if (s === 'DELETED' || s.includes('D')) return 'del';
  if (s === 'RENAMED' || s.includes('R') || s.includes('C')) return 'ren';
  if (s === 'ADDED' || s.includes('A') || s.includes('?')) return 'add';
  return 'mod';
}

export function gitStatusIconName(kind: GitChangeKind): LucideIconName {
  switch (kind) {
    case 'add':
      return 'filePlus';
    case 'del':
      return 'fileMinus';
    case 'ren':
      return 'fileInput';
    case 'mod':
      return 'fileDiff';
    default:
      return 'file';
  }
}

export function gitStatusLabel(
  status: string | null | undefined,
  kind: GitChangeKind = classifyGitStatus(status),
): string {
  if ((status || '').trim() === '??') return 'Untracked';
  switch (kind) {
    case 'add':
      return 'Added';
    case 'del':
      return 'Deleted';
    case 'ren':
      return 'Renamed';
    case 'mod':
      return 'Modified';
    default:
      return 'File';
  }
}

export function renderGitFileIconHtml(status: string | null | undefined, size = 14): string {
  const kind = classifyGitStatus(status);
  const label = gitStatusLabel(status, kind);
  return `<span class="rs-git-icon ${kind}" title="${escapeHtml(label)}" aria-label="${
    escapeHtml(label)
  }">${lucideSvg(gitStatusIconName(kind), size)}</span>`;
}

export function splitLeadingPath(raw: string | null | undefined): SplitPath {
  const norm = String(raw || '').replace(/\\/g, '/').replace(/^\/+/, '');
  const idx = norm.lastIndexOf('/');
  if (idx > 0 && idx < norm.length - 1) {
    return { dir: norm.slice(0, idx), name: norm.slice(idx + 1) };
  }
  return { dir: null, name: norm };
}

export function renderLeadingPathHtml(raw: string | null | undefined): string {
  const { dir, name } = splitLeadingPath(raw);
  const dirHtml = dir
    ? `<span class="rs-file-dir"><bdi>${
      escapeHtml(dir)
    }</bdi></span><span class="rs-file-sep">/</span>`
    : '';
  return `<span class="rs-file-path">${dirHtml}<span class="rs-file-name">${
    escapeHtml(name)
  }</span></span>`;
}

export function diffstatFiveBlocks(added: number, removed: number): [number, number, number] {
  const a = Math.max(0, Math.floor(added || 0));
  const r = Math.max(0, Math.floor(removed || 0));
  const total = a + r;
  if (total === 0) return [0, 0, 5];
  if (a > 0 && r === 0) return [5, 0, 0];
  if (r > 0 && a === 0) return [0, 5, 0];
  const green = Math.min(4, Math.max(1, Math.round((a / total) * 5)));
  return [green, 5 - green, 0];
}

export function renderDiffstatBlocksHtml(added: number, removed: number): string {
  const [green, red, neutral] = diffstatFiveBlocks(added, removed);
  return `<span class="rs-diffstat-blocks" aria-hidden="true">${
    '<span class="rs-diffstat-blk add"></span>'.repeat(green)
  }${'<span class="rs-diffstat-blk del"></span>'.repeat(red)}${
    '<span class="rs-diffstat-blk mut"></span>'.repeat(neutral)
  }</span>`;
}

export function renderDiffCountsHtml(
  added: number,
  removed: number,
  binary = false,
): string {
  if (binary) return '<span class="rs-diff-bin">BIN</span>';
  const parts: string[] = [];
  if (added > 0) parts.push(`<span class="rs-diff-add">+${added}</span>`);
  if (removed > 0) parts.push(`<span class="rs-diff-del">-${removed}</span>`);
  return parts.join(' ');
}

export function inferDiffSummary(detail: string | null | undefined): InferredDiffSummary | null {
  const raw = String(detail || '');
  if (!raw.trim()) return null;
  const lines = raw.split('\n').map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l));
  let hasHeader = false;
  let hasMinus = false;
  let hasPlus = false;
  let isNewFile = false;
  let isDeletedFile = false;
  for (const line of lines.slice(0, 24)) {
    if (/^@{2,} /.test(line)) {
      hasHeader = true;
      break;
    }
    if (line.startsWith('--- ')) {
      hasMinus = true;
      if (line.includes('/dev/null')) isNewFile = true;
    }
    if (line.startsWith('+++ ')) {
      hasPlus = true;
      if (line.includes('/dev/null')) isDeletedFile = true;
    }
    if (line.startsWith('new file mode ')) isNewFile = true;
    if (line.startsWith('deleted file mode ')) isDeletedFile = true;
  }
  if (!hasHeader && !(hasMinus && hasPlus)) return null;
  const roles = classifyDiffLineRoles(lines);
  let added = 0;
  let removed = 0;
  for (const r of roles) {
    if (r === 'add') added += 1;
    else if (r === 'del') removed += 1;
  }
  if (added === 0 && removed === 0) return null;
  const status: 'A' | 'D' | 'M' = isDeletedFile || (removed > 0 && added === 0)
    ? 'D'
    : isNewFile || (added > 0 && removed === 0)
    ? 'A'
    : 'M';
  return { added, removed, status };
}
