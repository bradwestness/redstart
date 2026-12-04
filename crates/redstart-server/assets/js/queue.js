function getSessionQueue(sid) {
  if (!sid) return [];
  if (!state.promptQueues.has(sid)) state.promptQueues.set(sid, []);
  return state.promptQueues.get(sid);
}

function buildQueueBlocks(entry) {
  const images = entry.images || [];
  const files = entry.files || [];
  const blocks = images.map((img) => ({ type: 'image', mimeType: img.mimeType, data: img.data }));
  const uploadedNotes = [];
  let attachCount = images.length;
  for (const f of files) {
    if (f.uploading || f.error) continue;
    attachCount += 1;
    if (f.kind === 'audio') {
      blocks.push({ type: 'audio', mimeType: f.mimeType, data: f.data });
    } else if (f.kind === 'uploaded' && f.serverPath) {
      uploadedNotes.push(`[Attached file: ${f.serverPath} (${f.mimeType || 'application/octet-stream'})]`);
    } else {
      blocks.push({
        type: 'resource',
        resource: {
          uri: `attachment://${encodeURIComponent(f.name)}`,
          mimeType: f.mimeType || 'text/plain',
          text: f.text || '',
        },
      });
    }
  }
  const combinedText = [entry.text || '', ...uploadedNotes].filter(Boolean).join('\n');
  if (combinedText) blocks.push({ type: 'text', text: combinedText });
  return { blocks, combinedText, attachCount };
}

async function fetchSessionQueue(sid) {
  if (!sid) return;
  const seq = (state.queueFetchSeq.get(sid) || 0) + 1;
  state.queueFetchSeq.set(sid, seq);
  try {
    const rows = await apiGet(`/api/queue?session_id=${encodeURIComponent(sid)}`);
    if (state.queueFetchSeq.get(sid) !== seq) return;
    if (Array.isArray(rows)) {
      state.promptQueues.set(sid, rows.map((r) => ({
        id: r.id,
        text: r.text || '',
        displayLabel: r.display_label || r.text || '',
        attachmentCount: Number(r.attachment_count || 0),
        images: [],
        files: [],
      })));
      if (state.sessionId === sid) renderPromptQueue();
    }
  } catch {}
}

async function enqueuePrompt(sid, entry) {
  if (!sid) return;
  const { blocks, combinedText, attachCount } = buildQueueBlocks(entry);
  const displayLabel = (entry.text || '').replace(/\s+/g, ' ').trim()
    || (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
  const optimisticId = `pending-${Date.now()}`;
  const q = getSessionQueue(sid);
  q.push({
    id: optimisticId,
    text: entry.text || '',
    displayLabel,
    attachmentCount: attachCount,
    images: (entry.images || []).slice(),
    files: (entry.files || []).slice(),
  });
  renderPromptQueue();
  try {
    await apiPost('/api/queue', {
      session_id: sid,
      agent_id: state.activeAgentId || '',
      cwd: state.cwd || '.',
      text: combinedText || entry.text || '',
      blocks,
      display_label: displayLabel,
      attachment_count: attachCount,
    });
    await fetchSessionQueue(sid);
  } catch {
    // Keep optimistic item visible on transient error; user can retry or Send now.
  }
}

async function removeQueuedPrompt(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx >= 0) q.splice(idx, 1);
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    try {
      await fetch(withToken(`${basePrefix}/api/queue/${encodeURIComponent(id)}`), {
        method: 'DELETE',
        headers: authHeaders(),
      });
    } catch {}
  }
}

async function editQueuedPrompt(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx < 0) return;
  const [item] = q.splice(idx, 1);
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    try {
      await fetch(withToken(`${basePrefix}/api/queue/${encodeURIComponent(id)}`), {
        method: 'DELETE',
        headers: authHeaders(),
      });
    } catch {}
  }
  if (state.sessionId !== sid) {
    const prevDraft = state.drafts.get(sid) || { text: '', images: [], files: [] };
    state.drafts.set(sid, {
      text: prevDraft.text.trim() ? `${item.text}\n${prevDraft.text}` : item.text,
      images: prevDraft.images.concat(item.images || []),
      files: prevDraft.files.concat(item.files || []),
    });
    return;
  }
  const inp = $('rs-prompt-input');
  if (inp) {
    inp.value = inp.value.trim() ? `${item.text}\n${inp.value}` : item.text;
    inp.focus();
    const end = inp.value.length;
    try { inp.setSelectionRange(end, end); } catch {}
  }
  if (item.images && item.images.length) {
    state.pendingImages = state.pendingImages.concat(item.images);
  }
  if (item.files && item.files.length) {
    state.pendingFiles = state.pendingFiles.concat(item.files);
  }
  renderPendingAttachments();
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
}

async function sendQueuedPromptNow(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  const item = idx >= 0 ? q.splice(idx, 1)[0] : null;
  if (state.sessionId === sid) {
    state.isPinnedToBottom = true;
    state.autoScrollingUntil = Date.now() + 450;
    state.unseenUpdates = 0;
    updateJumpLatestBtn();
  }
  renderPromptQueue();
  if (state.sessionId === sid) {
    const tl = $('rs-timeline');
    if (tl) tl.scrollTop = tl.scrollHeight;
  }
  if (!String(id).startsWith('pending-')) {
    try {
      await apiPost(`/api/queue/${encodeURIComponent(id)}/send-now`, {});
      return;
    } catch (err) {
      // Only fall back to local dispatch if item is no longer queued (404) or network failed on active session.
      const status = String((err && err.message) || '');
      if (status !== '404' && state.sessionId !== sid) {
        fetchSessionQueue(sid);
        return;
      }
      if (state.sessionId !== sid) return;
    }
  }
  if (item && state.sessionId === sid) {
    dispatchPrompt({
      text: item.text,
      images: item.images || [],
      files: item.files || [],
      interrupt: true,
    });
  }
}

// Host drains the SQLite queue automatically; clients just sync UI state.
function drainPromptQueue(sid) {
  if (sid) fetchSessionQueue(sid);
}

function renderPromptQueue() {
  const tray = $('rs-queue-tray');
  if (!tray) return;
  const q = getSessionQueue(state.sessionId);
  if (!q.length) {
    tray.hidden = true;
    tray.innerHTML = '';
    return;
  }
  tray.hidden = false;
  tray.innerHTML = '';

  const hdr = document.createElement('div');
  hdr.className = 'rs-queue-hdr';
  hdr.innerHTML = `<span class="rs-queue-title">Queued (${q.length})</span><span class="rs-muted" style="font-size:0.72rem;">Host sends when turn ends · ↑ to edit</span>`;
  tray.appendChild(hdr);

  for (const item of q) {
    const row = document.createElement('div');
    row.className = 'rs-queue-row';
    const attachCount = Number(item.attachmentCount || 0)
      || ((item.images ? item.images.length : 0) + (item.files ? item.files.length : 0));
    const preview = (item.displayLabel || item.text || '').replace(/\s+/g, ' ').trim()
      || (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
    const badge = attachCount && item.text
      ? `<span class="rs-queue-attach">+${attachCount}</span>`
      : '';
    row.innerHTML = `
      <span class="rs-queue-preview" title="${escapeHtml(item.text || preview)}">${escapeHtml(preview)}</span>
      ${badge}
      <div class="rs-queue-actions">
        <button type="button" class="rs-mini-icon-btn rs-q-send" aria-label="Interrupt and send now" title="Interrupt current turn and send now">${lucideSvg('zap', 14)}</button>
        <button type="button" class="rs-mini-icon-btn rs-q-edit" aria-label="Edit queued prompt" title="Move back to composer (↑ when empty)">${lucideSvg('pencil', 13)}</button>
        <button type="button" class="rs-mini-icon-btn rs-q-del" aria-label="Remove queued prompt" title="Remove">${lucideSvg('x', 14)}</button>
      </div>
    `;
    const sid = state.sessionId;
    row.querySelector('.rs-q-send').onclick = () => sendQueuedPromptNow(sid, item.id);
    row.querySelector('.rs-q-edit').onclick = () => editQueuedPrompt(sid, item.id);
    row.querySelector('.rs-q-del').onclick = () => removeQueuedPrompt(sid, item.id);
    tray.appendChild(row);
  }
}

const composerHistoryNav = { sessionId: null, idx: -1, savedDraft: '' };

function resetComposerHistoryNav() {
  composerHistoryNav.sessionId = null;
  composerHistoryNav.idx = -1;
  composerHistoryNav.savedDraft = '';
}

function getSessionPromptHistory() {
  return (state.items || [])
    .filter((it) => it && it.type === 'user' && typeof it.body === 'string' && it.body.trim())
    .map((it) => it.body);
}

function isCursorOnFirstLine(input) {
  const pos = input.selectionStart ?? 0;
  return input.selectionEnd === pos && !input.value.slice(0, pos).includes('\n');
}

function isCursorOnLastLine(input) {
  const pos = input.selectionStart ?? input.value.length;
  return input.selectionEnd === pos && !input.value.slice(pos).includes('\n');
}

function setComposerTextAtEnd(input, text) {
  input.value = text;
  const end = text.length;
  try { input.setSelectionRange(end, end); } catch {}
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
}

function handleComposerArrowKey(ev, input) {
  if (!input || ev.isComposing || ev.ctrlKey || ev.metaKey || ev.altKey || ev.shiftKey) return false;
  if (composerHistoryNav.sessionId !== state.sessionId) resetComposerHistoryNav();

  if (ev.key === 'ArrowUp' && isCursorOnFirstLine(input)) {
    const q = getSessionQueue(state.sessionId);
    if (composerHistoryNav.idx === -1 && !input.value.trim() && q.length > 0) {
      ev.preventDefault();
      editQueuedPrompt(state.sessionId, q[q.length - 1].id);
      return true;
    }
    const history = getSessionPromptHistory();
    if (!history.length) return false;
    ev.preventDefault();
    if (composerHistoryNav.idx === -1) {
      composerHistoryNav.sessionId = state.sessionId;
      composerHistoryNav.savedDraft = input.value;
      composerHistoryNav.idx = history.length - 1;
    } else if (composerHistoryNav.idx > 0) {
      composerHistoryNav.idx -= 1;
    }
    setComposerTextAtEnd(input, history[composerHistoryNav.idx]);
    return true;
  }

  if (ev.key === 'ArrowDown' && composerHistoryNav.idx !== -1 && isCursorOnLastLine(input)) {
    ev.preventDefault();
    const history = getSessionPromptHistory();
    composerHistoryNav.idx += 1;
    if (composerHistoryNav.idx >= history.length) {
      const draft = composerHistoryNav.savedDraft;
      resetComposerHistoryNav();
      setComposerTextAtEnd(input, draft);
    } else {
      setComposerTextAtEnd(input, history[composerHistoryNav.idx]);
    }
    return true;
  }

  if (ev.key === 'Escape' && composerHistoryNav.idx !== -1) {
    ev.preventDefault();
    const draft = composerHistoryNav.savedDraft;
    resetComposerHistoryNav();
    setComposerTextAtEnd(input, draft);
    return true;
  }

  return false;
}
