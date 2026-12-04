let queueItemSeq = 1;

function getSessionQueue(sid) {
  if (!sid) return [];
  if (!state.promptQueues.has(sid)) state.promptQueues.set(sid, []);
  return state.promptQueues.get(sid);
}

function enqueuePrompt(sid, entry) {
  const q = getSessionQueue(sid);
  q.push({
    id: `q-${queueItemSeq++}`,
    text: entry.text || '',
    images: (entry.images || []).slice(),
    files: (entry.files || []).slice(),
  });
  renderPromptQueue();
}

function removeQueuedPrompt(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx >= 0) q.splice(idx, 1);
  renderPromptQueue();
}

function editQueuedPrompt(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx < 0) return;
  const [item] = q.splice(idx, 1);
  const inp = $('rs-prompt-input');
  if (inp) {
    inp.value = inp.value.trim() ? `${item.text}\n${inp.value}` : item.text;
    inp.focus();
  }
  if (item.images && item.images.length) {
    state.pendingImages = state.pendingImages.concat(item.images);
  }
  if (item.files && item.files.length) {
    state.pendingFiles = state.pendingFiles.concat(item.files);
  }
  renderPendingAttachments();
  renderPromptQueue();
}

function sendQueuedPromptNow(sid, id) {
  const q = getSessionQueue(sid);
  const idx = q.findIndex((item) => item.id === id);
  if (idx < 0) return;
  const [item] = q.splice(idx, 1);
  renderPromptQueue();
  dispatchPrompt({
    text: item.text,
    images: item.images,
    files: item.files,
    interrupt: true,
  });
}

function drainPromptQueue(sid) {
  if (!sid || state.sessionId !== sid || state.isGenerating) return;
  const q = getSessionQueue(sid);
  if (!q.length) return;
  const next = q.shift();
  renderPromptQueue();
  setTimeout(() => {
    if (state.sessionId === sid && !state.isGenerating) {
      dispatchPrompt({
        text: next.text,
        images: next.images,
        files: next.files,
        interrupt: false,
      });
    } else if (next) {
      getSessionQueue(sid).unshift(next);
      renderPromptQueue();
    }
  }, 80);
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
  hdr.innerHTML = `<span class="rs-queue-title">Queued (${q.length})</span><span class="rs-muted" style="font-size:0.72rem;">Sends automatically when the current turn finishes</span>`;
  tray.appendChild(hdr);

  for (const item of q) {
    const row = document.createElement('div');
    row.className = 'rs-queue-row';
    const attachCount = (item.images ? item.images.length : 0) + (item.files ? item.files.length : 0);
    const preview = (item.text || '').replace(/\s+/g, ' ').trim()
      || (attachCount === 1 ? '[1 attachment]' : `[${attachCount} attachments]`);
    const badge = attachCount && item.text
      ? `<span class="rs-queue-attach">+${attachCount}</span>`
      : '';
    row.innerHTML = `
      <span class="rs-queue-preview" title="${escapeHtml(item.text || preview)}">${escapeHtml(preview)}</span>
      ${badge}
      <div class="rs-queue-actions">
        <button type="button" class="outline secondary rs-mini-btn rs-q-send" title="Interrupt current turn and send immediately">Send now</button>
        <button type="button" class="outline secondary rs-mini-btn rs-q-edit" title="Move back to composer">Edit</button>
        <button type="button" class="outline secondary rs-mini-btn rs-q-del" aria-label="Remove queued prompt" title="Remove">×</button>
      </div>
    `;
    const sid = state.sessionId;
    row.querySelector('.rs-q-send').onclick = () => sendQueuedPromptNow(sid, item.id);
    row.querySelector('.rs-q-edit').onclick = () => editQueuedPrompt(sid, item.id);
    row.querySelector('.rs-q-del').onclick = () => removeQueuedPrompt(sid, item.id);
    tray.appendChild(row);
  }
}
