function viewerIconBtn(id, icon, title, extraClass = 'outline secondary') {
  return `<button type="button" class="${extraClass} rs-icon-btn" id="${id}" aria-label="${title}" title="${title}">${lucideSvg(icon, 16)}</button>`;
}

function revokeViewerBlobUrls(container) {
  if (!container) return;
  container.querySelectorAll('img').forEach((img) => {
    img._rsBlobSeq = (img._rsBlobSeq || 0) + 1;
    const u = img.dataset && img.dataset.blobUrl;
    if (u) {
      try { URL.revokeObjectURL(u); } catch {}
      delete img.dataset.blobUrl;
    }
  });
}

function openViewerDialog({ title, subtitle = '', actionsHtml = '', bodyHtml = '' }) {
  const dlg = $('rs-viewer-dialog');
  $('rs-viewer-title').textContent = title || 'Preview';
  $('rs-viewer-title').title = title || '';
  const subEl = $('rs-viewer-subtitle');
  subEl.textContent = subtitle || '';
  subEl.hidden = !subtitle;
  $('rs-viewer-extra-actions').innerHTML = actionsHtml;
  const body = $('rs-viewer-body');
  revokeViewerBlobUrls(body);
  body.innerHTML = bodyHtml;
  body.scrollTop = 0;
  body.querySelectorAll('.rs-copy-code').forEach((btn) => {
    btn.onclick = () => {
      navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || '')).catch(() => {});
      btn.innerHTML = lucideSvg('check', 13);
      setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
    };
  });
  if (typeof hydrateSvgCards === 'function') hydrateSvgCards(body);
  if (!dlg.open) dlg.showModal();
  return body;
}

function closeViewerDialog() {
  revokeViewerBlobUrls($('rs-viewer-body'));
  const dlg = $('rs-viewer-dialog');
  if (dlg && dlg.open) dlg.close();
}

function authorInitials(name) {
  const parts = String(name || '?').trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return '?';
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return (parts[0][0] + parts[parts.length - 1][0]).toUpperCase();
}

function parseUnifiedDiffFiles(rawDiff) {
  const text = String(rawDiff || '').trim();
  if (!text) return [];
  const lines = text.split('\n');
  const files = [];
  let current = null;
  for (const line of lines) {
    if (line.startsWith('diff --git ')) {
      if (current) files.push(current);
      const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
      current = {
        path: match ? match[2] : line.replace(/^diff --git\s+/, ''),
        oldPath: match ? match[1] : null,
        badge: '',
        lines: [],
        added: 0,
        removed: 0,
      };
      continue;
    }
    if (!current) {
      current = { path: 'diff', oldPath: null, badge: '', lines: [], added: 0, removed: 0 };
    }
    if (line.startsWith('new file mode ')) { current.badge = 'added'; continue; }
    if (line.startsWith('deleted file mode ')) { current.badge = 'deleted'; continue; }
    if (line.startsWith('rename from ') || line.startsWith('rename to ')) { current.badge = 'renamed'; continue; }
    if (line.startsWith('Binary files ') || line.startsWith('GIT binary patch')) { current.badge = 'binary'; current.lines.push(line); continue; }
    if (
      line.startsWith('index ') ||
      line.startsWith('--- ') ||
      line.startsWith('+++ ') ||
      line.startsWith('old mode ') ||
      line.startsWith('new mode ') ||
      line.startsWith('similarity index ')
    ) {
      continue;
    }
    if (line.startsWith('+')) current.added++;
    else if (line.startsWith('-')) current.removed++;
    current.lines.push(line);
  }
  if (current) files.push(current);
  return files;
}

function renderStructuredDiffTable(patchLines) {
  const lines = Array.isArray(patchLines) ? patchLines : String(patchLines || '').split('\n');
  const hasHunk = lines.some((l) => l.startsWith('@@ '));
  if (!hasHunk) {
    return `<pre style="padding:0.55rem 0;margin:0;overflow:auto;font-size:0.78rem;">${highlightDiffHtml(lines.join('\n') || '(no text changes)')}</pre>`;
  }
  let oldLn = 0;
  let newLn = 0;
  const rows = [];
  for (const line of lines) {
    if (line.startsWith('@@')) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
      if (m) {
        oldLn = parseInt(m[1], 10);
        newLn = parseInt(m[2], 10);
        const ctx = (m[3] || '').trim();
        const label = ctx ? `Lines ${oldLn} → ${newLn} · ${ctx}` : `Lines ${oldLn} → ${newLn}`;
        rows.push(`<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${escapeHtml(label)}</td></tr>`);
      } else {
        rows.push(`<tr class="rs-diff-tr hunk"><td class="rs-diff-ln">…</td><td class="rs-diff-ln">…</td><td class="rs-diff-sign"></td><td class="rs-diff-code">${escapeHtml(line)}</td></tr>`);
      }
      continue;
    }
    if (line.startsWith('\\ No newline')) {
      rows.push(`<tr class="rs-diff-tr"><td class="rs-diff-ln"></td><td class="rs-diff-ln"></td><td class="rs-diff-sign"></td><td class="rs-diff-code rs-muted">${escapeHtml(line)}</td></tr>`);
      continue;
    }
    if (line.startsWith('+')) {
      rows.push(`<tr class="rs-diff-tr add"><td class="rs-diff-ln"></td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign">+</td><td class="rs-diff-code">${highlightLine(line.slice(1) || ' ')}</td></tr>`);
    } else if (line.startsWith('-')) {
      rows.push(`<tr class="rs-diff-tr del"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln"></td><td class="rs-diff-sign">-</td><td class="rs-diff-code">${highlightLine(line.slice(1) || ' ')}</td></tr>`);
    } else {
      const content = line.startsWith(' ') ? line.slice(1) : line;
      rows.push(`<tr class="rs-diff-tr"><td class="rs-diff-ln">${oldLn++}</td><td class="rs-diff-ln">${newLn++}</td><td class="rs-diff-sign"> </td><td class="rs-diff-code">${highlightLine(content || ' ')}</td></tr>`);
    }
  }
  return `<div class="rs-diff-table-wrap"><table class="rs-diff-table"><tbody>${rows.join('')}</tbody></table></div>`;
}

async function previewCommit(hash) {
  openViewerDialog({
    title: `Commit ${hash.slice(0, 7)}`,
    subtitle: 'Loading commit details…',
    bodyHtml: '<div class="rs-muted">Loading commit…</div>',
  });
  const pathParam = state.historyPath ? `&path=${encodeURIComponent(state.historyPath)}` : '';
  let data;
  try {
    data = await apiGet(`/workspace/commit?cwd=${encodeURIComponent(state.cwd)}&hash=${encodeURIComponent(hash)}${pathParam}`);
  } catch (err) {
    openViewerDialog({
      title: `Commit ${hash.slice(0, 7)}`,
      subtitle: 'Error',
      bodyHtml: `<div class="rs-muted">Failed to load commit (${escapeHtml(err.message || 'error')}).</div>`,
    });
    return;
  }
  const shortHash = data.short_hash || (data.hash || hash).slice(0, 7);
  const fullHash = data.hash || hash;
  const when = data.timestamp ? new Date(data.timestamp * 1000).toLocaleString() : '';
  const statsList = Array.isArray(data.files) ? data.files : [];
  const totalAdded = statsList.reduce((acc, f) => acc + (f.added || 0), 0);
  const totalRemoved = statsList.reduce((acc, f) => acc + (f.removed || 0), 0);
  const statByPath = new Map(statsList.map((f) => [f.path, f]));

  const parentsHtml = (data.parents || []).length
    ? `<span>Parents: ${(data.parents || []).map((p) => `<button type="button" class="rs-hash-btn rs-parent-commit" data-hash="${escapeHtml(p)}" title="Open parent commit ${escapeHtml(p)}">${escapeHtml(p.slice(0, 7))}</button>`).join(' ')}</span>`
    : '';

  const filesSummaryHtml = statsList.length
    ? `<div class="rs-commit-files">${statsList.map((f, idx) => `<button type="button" class="rs-file-pill" data-file-idx="${idx}" title="${escapeHtml(f.path)}"><span>${escapeHtml(f.path)}</span>${f.binary ? '<span class="rs-muted">bin</span>' : `<span class="rs-diff-add">+${f.added}</span><span class="rs-diff-del">-${f.removed}</span>`}</button>`).join('')}</div>`
    : '';

  const headerCard = `<div class="rs-commit-card">
    <h4 class="rs-commit-subject">${escapeHtml(data.subject || shortHash)}</h4>
    ${data.body ? `<pre class="rs-commit-body">${escapeHtml(data.body)}</pre>` : ''}
    <div class="rs-commit-meta">
      <span class="rs-commit-author"><span class="rs-avatar">${escapeHtml(authorInitials(data.author))}</span><strong>${escapeHtml(data.author || 'Unknown')}</strong>${data.author_email ? `<span class="rs-muted">&lt;${escapeHtml(data.author_email)}&gt;</span>` : ''}</span>
      ${when ? `<span>${escapeHtml(when)}</span>` : ''}
      <button type="button" class="rs-hash-btn" id="rs-copy-commit-hash" title="Copy full commit hash">${escapeHtml(shortHash)} ${lucideSvg('copy', 12)}</button>
      ${parentsHtml}
      ${statsList.length ? `<span>${statsList.length} file${statsList.length === 1 ? '' : 's'} · <span class="rs-diff-add">+${totalAdded}</span> <span class="rs-diff-del">-${totalRemoved}</span></span>` : ''}
    </div>
    ${filesSummaryHtml}
  </div>`;

  const parsedFiles = parseUnifiedDiffFiles(data.diff || '');
  const diffsHtml = parsedFiles.length
    ? parsedFiles.map((f, idx) => {
        const st = statByPath.get(f.path);
        const added = st ? st.added : f.added;
        const removed = st ? st.removed : f.removed;
        const badge = f.badge || (st && st.binary ? 'binary' : '');
        const badgeHtml = badge ? `<span class="rs-diff-badge">${escapeHtml(badge)}</span>` : '';
        const countsHtml = badge === 'binary'
          ? '<span class="rs-muted">binary</span>'
          : `<span class="rs-diff-add">+${added}</span> <span class="rs-diff-del">-${removed}</span>`;
        return `<details open class="rs-diff-file" id="rs-diff-file-${idx}">
          <summary class="rs-diff-file-hdr">
            <span class="rs-diff-file-hdr-left"><span class="rs-diff-file-path" title="${escapeHtml(f.path)}">${escapeHtml(f.path)}</span>${badgeHtml}</span>
            <span style="display:flex;align-items:center;gap:0.4rem;flex-shrink:0;">
              <span>${countsHtml}</span>
              <button type="button" class="rs-mini-icon-btn rs-diff-file-hist" data-path="${escapeHtml(f.path)}" aria-label="File git history" title="File git history">${lucideSvg('history', 13)}</button>
            </span>
          </summary>
          ${renderStructuredDiffTable(f.lines)}
        </details>`;
      }).join('')
    : '<div class="rs-muted">No diff hunks in this commit.</div>';

  const truncNote = data.truncated ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated at 128 KB.</div>' : '';
  const body = openViewerDialog({
    title: data.subject || `Commit ${shortHash}`,
    subtitle: `${shortHash}${state.historyPath ? ` · filtered to ${state.historyPath}` : ''}`,
    bodyHtml: headerCard + diffsHtml + truncNote,
  });

  const copyBtn = body.querySelector('#rs-copy-commit-hash');
  if (copyBtn) {
    copyBtn.onclick = () => {
      navigator.clipboard.writeText(fullHash).catch(() => {});
      const orig = copyBtn.innerHTML;
      copyBtn.innerHTML = `${escapeHtml(shortHash)} ${lucideSvg('check', 12)}`;
      setTimeout(() => { copyBtn.innerHTML = orig; }, 1200);
    };
  }
  body.querySelectorAll('.rs-parent-commit').forEach((btn) => {
    btn.onclick = () => previewCommit(btn.dataset.hash);
  });
  body.querySelectorAll('.rs-file-pill').forEach((btn) => {
    btn.onclick = () => {
      const target = body.querySelector(`#rs-diff-file-${btn.dataset.fileIdx}`);
      if (target) {
        target.open = true;
        target.scrollIntoView({ behavior: 'smooth', block: 'start' });
      }
    };
  });
  body.querySelectorAll('.rs-diff-file-hist').forEach((btn) => {
    btn.onclick = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      closeViewerDialog();
      openFileHistory(btn.dataset.path);
    };
  });
}


async function previewDiff(path) {
  openViewerDialog({
    title: path,
    subtitle: 'Working tree diff',
    bodyHtml: '<div class="rs-muted">Loading diff…</div>',
  });
  let data;
  try {
    data = await apiGet(`/workspace/diff?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`);
  } catch (err) {
    openViewerDialog({
      title: path,
      subtitle: 'Error',
      bodyHtml: `<div class="rs-muted">Failed to load diff (${escapeHtml(err.message || 'error')}).</div>`,
    });
    return;
  }
  const parsedFiles = parseUnifiedDiffFiles(data.diff || '');
  const diffHtml = parsedFiles.length
    ? parsedFiles.map((f) => `<div class="rs-diff-file"><div class="rs-diff-file-hdr"><span class="rs-diff-file-hdr-left"><span class="rs-diff-file-path">${escapeHtml(f.path)}</span>${f.badge ? `<span class="rs-diff-badge">${escapeHtml(f.badge)}</span>` : ''}</span><span><span class="rs-diff-add">+${f.added}</span> <span class="rs-diff-del">-${f.removed}</span></span></div>${renderStructuredDiffTable(f.lines)}</div>`).join('')
    : '<div class="rs-muted">No uncommitted diff for this file.</div>';
  openViewerDialog({
    title: path,
    subtitle: 'Working tree diff',
    actionsHtml: [
      viewerIconBtn('rs-viewer-open-file', 'fileCode', 'View full file'),
      viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history'),
      viewerIconBtn('rs-viewer-ask-btn', 'messageSquarePlus', 'Ask agent about this file', 'rs-icon-btn-accent'),
    ].join(''),
    bodyHtml: diffHtml + (data.truncated ? '<div class="rs-muted" style="font-size:0.76rem;">Diff output was truncated.</div>' : ''),
  });
  $('rs-viewer-open-file').onclick = () => previewFile(path);
  $('rs-viewer-hist-btn').onclick = () => { closeViewerDialog(); openFileHistory(path); };
  $('rs-viewer-ask-btn').onclick = () => attachWorkspaceFileToPrompt(path);
}

function attachWorkspaceFileToPrompt(path) {
  closeViewerDialog();
  const inp = $('rs-prompt-input');
  const prefix = inp.value && !inp.value.endsWith(' ') ? ' ' : '';
  inp.value = `${inp.value}${prefix}@${path} `;
  inp.focus();
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
}

function buildWorkspaceDownloadUrl(filePath, cwdOverride) {
  const cwd = cwdOverride || state.cwd || '.';
  return `${basePrefix}/workspace/download?cwd=${encodeURIComponent(cwd)}&path=${encodeURIComponent(filePath)}`;
}

function triggerAnchorDownload(href, filename) {
  const a = document.createElement('a');
  a.href = href;
  a.download = filename || 'download';
  a.rel = 'noopener noreferrer';
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => a.remove(), 200);
}

async function downloadWorkspaceFile(filePath, cwdOverride) {
  if (!filePath) return;
  const url = buildWorkspaceDownloadUrl(filePath, cwdOverride);
  const baseName = String(filePath).split(/[\\/]/).pop() || 'download';
  if (!token) {
    // Cookie / Tailscale auth: stream directly via native browser download without buffering in RAM.
    triggerAnchorDownload(url, baseName);
    return;
  }
  // Bearer-token mode: authenticate via Authorization header so the secret token never enters browser download history.
  try {
    const res = await fetch(url, { headers: authHeaders() });
    if (!res.ok) {
      const msg = (await res.text().catch(() => '')).trim() || `HTTP ${res.status}`;
      if (typeof showToast === 'function') showToast(`Download failed: ${msg}`);
      return;
    }
    const cd = res.headers.get('Content-Disposition') || '';
    const match = /filename="?([^";\r\n]+)"?/i.exec(cd);
    const filename = (match && match[1] ? match[1].trim() : '') || baseName;
    const blob = await res.blob();
    const objUrl = URL.createObjectURL(blob);
    triggerAnchorDownload(objUrl, filename);
    setTimeout(() => {
      try { URL.revokeObjectURL(objUrl); } catch {}
    }, 60_000);
  } catch (err) {
    if (typeof showToast === 'function') showToast(`Download failed: ${err.message || 'network error'}`);
  }
}

function normalizeHomeAliasPath(p) {
  return String(p || '').replace(/^\/var\/home\//, '/home/').replace(/\/+$/, '');
}

function resolveWorkspaceFileHref(fileHref, cwdOverride) {
  const raw = String(fileHref || '').trim();
  if (!/^file:\/\//i.test(raw)) return null;
  let stripped = raw.replace(/^file:\/\//i, '').split('#')[0].split('?')[0];
  try { stripped = decodeURIComponent(stripped); } catch {}
  if (!stripped) return null;
  const isArtifact = typeof isDownloadableArtifactPath === 'function' && isDownloadableArtifactPath(stripped);
  const normCwd = normalizeHomeAliasPath(cwdOverride || state.cwd || '');
  const normPath = normalizeHomeAliasPath(stripped);
  if (normCwd && normPath.startsWith(`${normCwd}/`)) {
    return { path: normPath.slice(normCwd.length + 1), isArtifact, isRelative: true };
  }
  return { path: stripped, isArtifact, isRelative: false };
}

async function previewFile(path) {
  openViewerDialog({
    title: path,
    subtitle: 'Loading file…',
    bodyHtml: '<div class="rs-muted">Loading file…</div>',
  });
  let data;
  try {
    data = await apiGet(`/workspace/file?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`);
  } catch (err) {
    openViewerDialog({
      title: path,
      subtitle: 'Error',
      bodyHtml: `<div class="rs-muted">Failed to load file (${escapeHtml(err.message || 'error')}).</div>`,
    });
    return;
  }
  const sizeLabel = data.size_bytes >= 1024 * 1024
    ? `${(data.size_bytes / (1024 * 1024)).toFixed(1)} MB`
    : (data.size_bytes >= 1024 ? `${(data.size_bytes / 1024).toFixed(1)} KB` : `${data.size_bytes} B`);
  const metaSub = data.is_binary
    ? `${data.mime_type} · ${sizeLabel}`
    : `${data.line_count} lines · ${sizeLabel}${data.truncated ? ' · truncated' : ''}`;
  const dlBtn = viewerIconBtn('rs-viewer-dl-btn', 'download', 'Download file from host');
  const histBtn = viewerIconBtn('rs-viewer-hist-btn', 'history', 'File git history');
  const askBtn = viewerIconBtn('rs-viewer-ask-btn', 'messageSquarePlus', 'Ask agent about this file', 'rs-icon-btn-accent');
  const wireCommon = () => {
    $('rs-viewer-hist-btn').onclick = () => { closeViewerDialog(); openFileHistory(path); };
    const dlEl = $('rs-viewer-dl-btn');
    if (dlEl) dlEl.onclick = () => downloadWorkspaceFile(path);
    const bodyDlEl = $('rs-viewer-body-dl-btn');
    if (bodyDlEl) bodyDlEl.onclick = () => downloadWorkspaceFile(path);
    $('rs-viewer-ask-btn').onclick = () => attachWorkspaceFileToPrompt(path);
  };

  if (data.is_binary && data.mime_type.startsWith('image/')) {
    const rawPath = `/workspace/raw?cwd=${encodeURIComponent(state.cwd)}&path=${encodeURIComponent(path)}`;
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: `${dlBtn}${histBtn}${askBtn}`,
      bodyHtml: '<div style="display:flex;justify-content:center;"><img id="rs-viewer-raw-img" alt="Preview" style="max-width:100%;max-height:72vh;border-radius:0.5rem;"></div>',
    });
    const rawImg = $('rs-viewer-raw-img');
    if (rawImg) loadAuthImageInto(rawImg, rawPath);
    wireCommon();
  } else if (data.is_binary) {
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: `${dlBtn}${histBtn}${askBtn}`,
      bodyHtml: `<div style="display:flex;flex-direction:column;align-items:flex-start;gap:0.75rem;"><div class="rs-muted">Binary file (${escapeHtml(data.mime_type)}, ${escapeHtml(sizeLabel)})</div><button type="button" class="rs-sm-btn" id="rs-viewer-body-dl-btn" style="display:inline-flex;align-items:center;gap:0.4rem;background:var(--rs-accent);border-color:var(--rs-accent);color:#fff;">${lucideSvg('download', 14)}<span>Download ${escapeHtml(path.split('/').pop() || 'file')}</span></button></div>`,
    });
    wireCommon();
  } else if (/\.(md|markdown|mdx)$/i.test(path)) {
    let rendered = true;
    const drawMd = () => {
      const mdModeBtn = rendered
        ? viewerIconBtn('rs-md-mode-btn', 'code', 'View source')
        : viewerIconBtn('rs-md-mode-btn', 'eye', 'View rendered Markdown', 'outline secondary active');
      openViewerDialog({
        title: path,
        subtitle: metaSub,
        actionsHtml: `${dlBtn}${histBtn}${mdModeBtn}${askBtn}`,
        bodyHtml: rendered ? `<div class="rs-agent-body">${renderMarkdown(data.content || '')}</div>` : renderCodeCard('markdown', data.content || ''),
      });
      wireCommon();
      $('rs-md-mode-btn').onclick = () => { rendered = !rendered; drawMd(); };
    };
    drawMd();
  } else {
    const ext = (path.split('.').pop() || '').toLowerCase();
    openViewerDialog({
      title: path,
      subtitle: metaSub,
      actionsHtml: `${dlBtn}${histBtn}${askBtn}`,
      bodyHtml: renderCodeCard(ext, data.content || ''),
    });
    wireCommon();
  }
}
