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

let optimisticQueueSeq = 0;

function mergeServerQueueWithLocalPending(sid, serverItems) {
  const existing = (sid && state.promptQueues && state.promptQueues.get(sid)) || [];
  const pendingLocal = existing.filter((it) => it && String(it.id).startsWith('pending-') && !it._cancelled && !it._persisted);
  return serverItems.concat(pendingLocal);
}

async function fetchSessionQueue(sid) {
  if (!sid) return;
  const seq = (state.queueFetchSeq.get(sid) || 0) + 1;
  state.queueFetchSeq.set(sid, seq);
  try {
    const rows = await apiGet(`/api/queue?session_id=${encodeURIComponent(sid)}`);
    if (state.queueFetchSeq.get(sid) !== seq) return;
    if (Array.isArray(rows)) {
      const serverItems = rows.map((r) => ({
        id: r.id,
        text: r.text || '',
        displayLabel: r.display_label || r.text || '',
        attachmentCount: Number(r.attachment_count || 0),
        images: [],
        files: [],
      }));
      state.promptQueues.set(sid, mergeServerQueueWithLocalPending(sid, serverItems));
      if (state.sessionId === sid) renderPromptQueue();
    }
  } catch {}
}

async function enqueuePrompt(sid, entry) {
  if (!sid || (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer())) return;
  const { blocks, combinedText, attachCount } = buildQueueBlocks(entry);
  const displayLabel = (entry.text || '').replace(/\s+/g, ' ').trim()
    || (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
  const optimisticId = `pending-${Date.now()}-${++optimisticQueueSeq}`;
  const q = getSessionQueue(sid);
  const optimisticItem = {
    id: optimisticId,
    text: entry.text || '',
    displayLabel,
    attachmentCount: attachCount,
    images: (entry.images || []).slice(),
    files: (entry.files || []).slice(),
    _enqueueing: true,
    _cancelled: false,
    _persisted: false,
  };
  q.push(optimisticItem);
  renderPromptQueue();
  try {
    const created = await apiPost('/api/queue', {
      session_id: sid,
      agent_id: state.activeAgentId || '',
      cwd: state.cwd || '.',
      text: combinedText || entry.text || '',
      blocks,
      display_label: displayLabel,
      attachment_count: attachCount,
    });
    optimisticItem._enqueueing = false;
    optimisticItem._persisted = true;
    const curQ = getSessionQueue(sid);
    const optIdx = curQ.indexOf(optimisticItem);
    if (optIdx >= 0) curQ.splice(optIdx, 1);
    if (optimisticItem._cancelled && created && created.id) {
      await fetch(`${basePrefix}/api/queue/${encodeURIComponent(created.id)}`, {
        method: 'DELETE',
        headers: authHeaders(),
      }).catch(() => {});
    } else if (optimisticItem._sendNowRequested && created && created.id) {
      await apiPost(`/api/queue/${encodeURIComponent(created.id)}/send-now`, {}).catch(() => {});
    }
    await fetchSessionQueue(sid);
  } catch {
    optimisticItem._enqueueing = false;
    // Keep optimistic item visible on transient error; user can retry or Send now.
  }
}

async function removeQueuedPrompt(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx >= 0) {
    q[idx]._cancelled = true;
    q.splice(idx, 1);
  }
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    try {
      await fetch(`${basePrefix}/api/queue/${encodeURIComponent(id)}`, {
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
  item._cancelled = true;
  renderPromptQueue();
  if (!String(id).startsWith('pending-')) {
    try {
      const res = await fetch(`${basePrefix}/api/queue/${encodeURIComponent(id)}`, {
        method: 'DELETE',
        headers: authHeaders(),
      });
      if (res && res.status === 404) {
        fetchSessionQueue(sid);
        if (typeof syncActiveTurns === 'function') syncActiveTurns();
        return;
      }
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
  if (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer()) return;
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
      if (state.sessionId === sid) {
        setSessionActiveTurn(sid, 'Steering…', state.activeAgentId);
        setLiveActivity('Steering…');
      }
      return;
    } catch (err) {
      // A 404 usually means the host drain_loop already popped & started dispatching this item;
      // never cancel and double-send it locally!
      fetchSessionQueue(sid);
      syncActiveTurns();
      return;
    }
  }
  if (item && item._enqueueing) {
    item._sendNowRequested = true;
    if (state.sessionId === sid) {
      setSessionActiveTurn(sid, 'Steering…', state.activeAgentId);
      setLiveActivity('Steering…');
    }
    return;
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

function dedupeSteeredUserBubble(list, body) {
  if (!Array.isArray(list)) return false;
  const trimmed = String(body || '').trim();
  const tailStart = Math.max(0, list.length - 4);
  for (let i = list.length - 1; i >= tailStart; i--) {
    const it = list[i];
    if (it && it.type === 'user' && (it._steered || String(it.body || '').trim() === trimmed)) {
      it._steered = false;
      return true;
    }
  }
  return false;
}

function handleQueuedDispatchedAction(params) {
  const targetSid = params.sessionId;
  const body = params.text || params.displayLabel || '';
  if (targetSid) setSessionActiveTurn(targetSid, 'Thinking…', state.activeAgentId);
  if (targetSid && targetSid === state.sessionId) {
    const targetItems = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
    if (state.isReplaying) {
      state.replayPlanSteps = null;
    } else {
      state.planSteps = [];
      state.planVisibleOverride = null;
      renderPlanBar();
      setLiveActivity('Thinking…');
    }
    if (body && !dedupeSteeredUserBubble(targetItems, body)) {
      targetItems.push({ type: 'user', body });
      if (!state.isReplaying && state.isPinnedToBottom) {
        state.autoScrollingUntil = Math.max(state.autoScrollingUntil, Date.now() + 300);
      }
      scheduleRenderTimeline();
    }
    if (typeof fetchSessionQueue === 'function') fetchSessionQueue(targetSid);
  } else if (targetSid) {
    state.promptQueues.delete(targetSid);
    const bgCache = state.sessionCache.get(targetSid);
    if (bgCache) {
      bgCache.planSteps = [];
      if (body && !dedupeSteeredUserBubble(bgCache.items, body)) {
        bgCache.items.push({ type: 'user', body });
      }
    }
  }
}

function handleSteerFailedAction(params) {
  const sid = params.sessionId;
  const errMsg = String(params.error || 'Prompt could not be delivered.');
  if (sid && typeof clearSessionActiveTurn === 'function') clearSessionActiveTurn(sid);
  if (sid && sid === state.sessionId) {
    setLiveActivity(null);
    showTransientNotice(`Interrupt prompt failed: ${errMsg}`, 5500);
    state.items.push({ type: 'agent', thought: '', body: `Error sending prompt: ${errMsg}` });
    scheduleRenderTimeline();
  }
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
    const sendNowBtn = row.querySelector('.rs-q-send');
    sendNowBtn.disabled = typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer();
    sendNowBtn.onclick = () => sendQueuedPromptNow(sid, item.id);
    row.querySelector('.rs-q-edit').onclick = () => editQueuedPrompt(sid, item.id);
    row.querySelector('.rs-q-del').onclick = () => removeQueuedPrompt(sid, item.id);
    tray.appendChild(row);
  }
}

const composerHistoryNav = { sessionId: null, idx: -1, savedDraft: '', lastRecalledPos: -1 };

function resetComposerHistoryNav() {
  composerHistoryNav.sessionId = null;
  composerHistoryNav.idx = -1;
  composerHistoryNav.savedDraft = '';
  composerHistoryNav.lastRecalledPos = -1;
}

function getSessionPromptHistory() {
  return (state.items || [])
    .filter((it) => it && it.type === 'user' && typeof it.body === 'string' && it.body.trim())
    .map((it) => it.body);
}

let composerWrapMirror = null;

function composerCharRangeBounds(text, idx) {
  let start = Math.max(0, Math.min(text.length - 1, idx));
  const code = text.charCodeAt(start);
  if (code >= 0xdc00 && code <= 0xdfff && start > 0) {
    const prev = text.charCodeAt(start - 1);
    if (prev >= 0xd800 && prev <= 0xdbff) start -= 1;
  }
  const lead = text.charCodeAt(start);
  const end = (lead >= 0xd800 && lead <= 0xdbff && start + 1 < text.length) ? start + 2 : start + 1;
  return [start, end];
}

function measureComposerCharTop(range, textNode, text, idx) {
  const [start, end] = composerCharRangeBounds(text, idx);
  range.setStart(textNode, start);
  range.setEnd(textNode, end);
  const rects = range.getClientRects ? range.getClientRects() : null;
  if (rects && rects.length) return rects[0].top;
  if (range.getBoundingClientRect) {
    const r = range.getBoundingClientRect();
    if (r && (r.height > 0 || r.width > 0)) return r.top;
  }
  return null;
}

function measureComposerCaretEdge(input, pos, edge) {
  if (typeof document === 'undefined' || typeof window === 'undefined'
    || !window.getComputedStyle || typeof document.createRange !== 'function') {
    return null;
  }
  const text = input.value;
  const width = input.clientWidth;
  if (!text || !width || width <= 0) return null;
  if (!composerWrapMirror) {
    composerWrapMirror = document.createElement('div');
    composerWrapMirror.setAttribute('aria-hidden', 'true');
    composerWrapMirror.style.cssText = 'position:fixed;top:-9999px;left:-9999px;visibility:hidden;pointer-events:none;white-space:pre-wrap;word-wrap:break-word;overflow-wrap:break-word;box-sizing:border-box;overflow:hidden;';
    document.body.appendChild(composerWrapMirror);
  }
  const cs = window.getComputedStyle(input);
  const mirror = composerWrapMirror;
  mirror.style.width = `${width}px`;
  for (const prop of ['font', 'fontFamily', 'fontSize', 'fontWeight', 'letterSpacing', 'lineHeight', 'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft']) {
    mirror.style[prop] = cs[prop];
  }
  mirror.style.tabSize = cs.tabSize || '';
  mirror.textContent = '';
  const textNode = document.createTextNode(text);
  mirror.appendChild(textNode);
  const range = document.createRange();
  const caretIdx = (pos < text.length && text[pos] !== '\n') ? pos : Math.max(0, pos - 1);
  let caretTop = measureComposerCharTop(range, textNode, text, caretIdx);
  if (caretTop === null && caretIdx > 0) caretTop = measureComposerCharTop(range, textNode, text, caretIdx - 1);
  const edgeIdx = edge === 'first' ? 0 : text.length - 1;
  const edgeTop = measureComposerCharTop(range, textNode, text, edgeIdx);
  mirror.textContent = '';
  if (caretTop === null || edgeTop === null) return null;
  return Math.abs(caretTop - edgeTop) <= 2;
}

function isCursorOnFirstLine(input) {
  const pos = input.selectionStart ?? 0;
  if (input.selectionEnd !== pos) return false;
  if (pos === 0) return true;
  if (input.value.slice(0, pos).includes('\n')) return false;
  const visual = measureComposerCaretEdge(input, pos, 'first');
  return visual === null ? true : visual;
}

function isCursorOnLastLine(input) {
  const pos = input.selectionStart ?? input.value.length;
  if (input.selectionEnd !== pos) return false;
  if (pos === input.value.length) return true;
  if (input.value.slice(pos).includes('\n')) return false;
  const visual = measureComposerCaretEdge(input, pos, 'last');
  return visual === null ? true : visual;
}

function setComposerTextAtEnd(input, text) {
  input.value = text;
  const end = text.length;
  try { input.setSelectionRange(end, end); } catch {}
  composerHistoryNav.lastRecalledPos = composerHistoryNav.idx !== -1 ? end : -1;
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
}

function isUnmovedAfterHistoryRecall(input) {
  return composerHistoryNav.idx !== -1
    && composerHistoryNav.lastRecalledPos >= 0
    && input.selectionStart === composerHistoryNav.lastRecalledPos
    && input.selectionEnd === composerHistoryNav.lastRecalledPos;
}

function handleComposerArrowKey(ev, input) {
  if (!input || ev.isComposing || ev.ctrlKey || ev.metaKey || ev.altKey || ev.shiftKey) return false;
  if (composerHistoryNav.sessionId !== state.sessionId) resetComposerHistoryNav();

  if (ev.key === 'ArrowUp' && (isUnmovedAfterHistoryRecall(input) || isCursorOnFirstLine(input))) {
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

  if (ev.key === 'ArrowDown' && composerHistoryNav.idx !== -1 && (isUnmovedAfterHistoryRecall(input) || isCursorOnLastLine(input))) {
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
