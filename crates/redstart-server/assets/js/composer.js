async function ensureSessionConnectedForSend() {
  $('rs-continue-banner').hidden = true;
  if (state.ws && state.ws.readyState === WebSocket.OPEN && state.sessionId) {
    persistClientState({ active_agent_id: state.activeAgentId, active_session_id: state.sessionId, active_cwd: state.cwd });
    return true;
  }
  const targetAgent = state.activeAgentId;
  const targetSessionId = state.sessionId;
  const targetCwd = state.cwd;
  const savedText = ($('rs-prompt-input') && $('rs-prompt-input').value) || '';
  const savedImages = state.pendingImages.slice();
  const savedFiles = state.pendingFiles.slice();
  return new Promise((resolve) => {
    rejectPendingRpcs('Reconnecting');
    if (state.ws) { try { state.ws.close(); } catch {} }
    const ws = new WebSocket(wsUrlForAgent(targetAgent));
    state.ws = ws;
    ws.onmessage = (ev) => {
      if (state.ws !== ws) return;
      handleWsMessage(ev.data);
    };
    ws.onclose = () => {
      if (state.ws !== ws) return;
      rejectPendingRpcs('Disconnected');
      setLiveActivity(null);
      $('rs-conn-status').textContent = 'Paused';
      $('rs-continue-msg').textContent = 'Redstart is paused or active on another device.';
      $('rs-continue-banner').hidden = false;
    };
    ws.onerror = () => resolve(false);
    ws.onopen = async () => {
      if (state.ws !== ws) { resolve(false); return; }
      $('rs-continue-banner').hidden = true;
      try {
        const init = await rpcCall('initialize', { protocolVersion: 1, clientCapabilities: { terminal: true }, clientInfo: { name: 'redstart-web', version: '0.1.0' } });
        if (state.ws !== ws) { resolve(false); return; }
        const info = init.agentInfo || {};
        $('rs-conn-status').textContent = `${info.name || 'ACP'} ${info.version || ''}`.trim();
        await refreshSessions();
        if (state.ws !== ws) { resolve(false); return; }
        const preferred = (targetSessionId && state.sessions.find((s) => s.sessionId === targetSessionId))
          || state.sessions.find((s) => !(state.meta[s.sessionId] || {}).archived);
        if (preferred) {
          await selectSession(preferred, true);
        } else {
          await startNewSession(targetCwd);
        }
        if ($('rs-prompt-input')) $('rs-prompt-input').value = savedText;
        state.pendingImages = savedImages;
        state.pendingFiles = savedFiles;
        renderPendingAttachments();
        resolve(Boolean(state.sessionId));
      } catch {
        resolve(false);
      }
    };
  });
}

$('rs-composer-form').onsubmit = async (e) => {
  e.preventDefault();
  const input = $('rs-prompt-input');
  const text = input.value.trim();
  if (!text && !state.pendingImages.length && !state.pendingFiles.length) return;
  const images = state.pendingImages.slice();
  const files = state.pendingFiles.slice();
  const activeTurn = state.sessionId && (state.isGenerating || state.activeTurns.has(state.sessionId));
  const blurOnMobile = () => {
    if (window.matchMedia && window.matchMedia('(max-width: 768px)').matches) input.blur();
  };
  if (activeTurn && prefs.busySendMode !== 'interrupt') {
    enqueuePrompt(state.sessionId, { text, images, files });
    input.value = '';
    blurOnMobile();
    state.pendingImages = [];
    state.pendingFiles = [];
    state.drafts.delete(state.sessionId);
    renderPendingAttachments();
    if (typeof renderSlashPopup === 'function') renderSlashPopup();
    return;
  }
  input.value = '';
  blurOnMobile();
  state.pendingImages = [];
  state.pendingFiles = [];
  state.drafts.delete(state.sessionId);
  renderPendingAttachments();
  await dispatchPrompt({ text, images, files, interrupt: Boolean(activeTurn) });
};

async function dispatchPrompt({ text, images = [], files = [], interrupt = false }) {
  const input = $('rs-prompt-input');
  const ready = await ensureSessionConnectedForSend();
  if (!ready || !state.sessionId) return;
  if (interrupt && (state.isGenerating || state.activeTurns.has(state.sessionId)) && state.ws) {
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
  }
  const blocks = images.map((img) => ({ type: 'image', mimeType: img.mimeType, data: img.data }));
  const fileLabels = [];
  const uploadedNotes = [];
  for (const f of files) {
    if (f.uploading || f.error) continue;
    fileLabels.push(f.name);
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
  const combinedText = [text, ...uploadedNotes].filter(Boolean).join('\n');
  if (combinedText) blocks.push({ type: 'text', text: combinedText });
  const displayFallback = fileLabels.length
    ? `[Attached ${fileLabels.join(', ')}]`
    : (images.length === 1 ? '[Image attached]' : `[${images.length} images attached]`);
  const displayText = text
    ? (fileLabels.length ? `${text}\n[Attached: ${fileLabels.join(', ')}]` : text)
    : displayFallback;
  const pendingImagesSnapshot = images.slice();
  const pendingFilesSnapshot = files.slice();
  const optimisticUserItem = { type: 'user', body: displayText };
  state.planSteps = [];
  state.planVisibleOverride = null;
  renderPlanBar();
  state.items.push(optimisticUserItem);
  state.isPinnedToBottom = true;
  state.unseenUpdates = 0;
  updateJumpLatestBtn();
  const isTransientPromptBusyError = (rawMsg) => {
    const low = String(rawMsg || '').toLowerCase();
    return low.includes('being cancelled')
      || low.includes('being canceled')
      || low.includes('wait for it to finish')
      || low.includes('already running')
      || low.includes('prompt in progress')
      || low.includes('session is busy');
  };
  const promptSessionId = state.sessionId;
  const rawUserText = text;
  const savedPendingImages = pendingImagesSnapshot;
  const savedPendingFiles = pendingFilesSnapshot;
  upsertLocalSession(promptSessionId, { cwd: state.cwd }, true);
  state.localPromptSessions.add(promptSessionId);
  setSessionActiveTurn(promptSessionId, 'Thinking…', state.activeAgentId);
  setLiveActivity('Thinking…');
  renderTimeline();
  saveSessionCache();
  let switchedAway = false;
  const retryDelaysMs = [350, 500, 750, 1000, 1300, 1600, 2000, 2500];
  try {
    if ('Notification' in window && Notification.permission === 'default') {
      Notification.requestPermission().catch(() => {});
    }
    let attempt = 0;
    let reloadedMissingSession = false;
    let promptRes = null;
    while (true) {
      try {
        promptRes = await rpcCall('session/prompt', { sessionId: promptSessionId, prompt: blocks });
        break;
      } catch (err) {
        const msg = String((err && err.message) || '');
        if (!reloadedMissingSession && msg.toLowerCase().includes('session not found') && state.ws && state.ws.readyState === WebSocket.OPEN) {
          reloadedMissingSession = true;
          const prevReplaying = state.isReplaying;
          const prevBuf = state.replayBuffer;
          state.isReplaying = true;
          state.replayBuffer = [];
          try {
            await rpcCall('session/load', { sessionId: promptSessionId, cwd: state.cwd, mcpServers: DEFAULT_MCP });
          } finally {
            state.isReplaying = prevReplaying;
            state.replayBuffer = prevBuf;
          }
          continue;
        }
        if (isTransientPromptBusyError(msg) && attempt < retryDelaysMs.length && state.ws && state.ws.readyState === WebSocket.OPEN) {
          const waitMs = retryDelaysMs[attempt++];
          setSessionActiveTurn(promptSessionId, 'Waiting for previous turn…', state.activeAgentId);
          if (state.sessionId === promptSessionId) setLiveActivity('Waiting for previous turn…');
          await new Promise((resolve) => setTimeout(resolve, waitMs));
          if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
            throw new Error('Connection switched');
          }
          setSessionActiveTurn(promptSessionId, 'Thinking…', state.activeAgentId);
          if (state.sessionId === promptSessionId) setLiveActivity('Thinking…');
          continue;
        }
        throw err;
      }
    }
    if (state.sessionId === promptSessionId && state.planSteps && state.planSteps.length && typeof finalizePlanSteps === 'function') {
      state.planSteps = finalizePlanSteps(state.planSteps, promptRes && promptRes.stopReason);
    }
    notifyBrowserAttention('Redstart · Waiting for response', 'Agent finished its turn.', promptSessionId);
  } catch (err) {
    const msg = String((err && err.message) || '');
    if (msg === 'Connection switched' || msg === 'Disconnected') {
      switchedAway = true;
    } else if (isTransientPromptBusyError(msg)) {
      if (state.sessionId === promptSessionId) {
        const optIdx = state.items.lastIndexOf(optimisticUserItem);
        if (optIdx >= 0) {
          state.items.splice(optIdx, 1);
          renderTimeline();
        }
        if (!input.value.trim() && rawUserText) input.value = rawUserText;
        if (!state.pendingImages.length && savedPendingImages.length) state.pendingImages = savedPendingImages;
        if (!state.pendingFiles.length && savedPendingFiles.length) state.pendingFiles = savedPendingFiles;
        renderPendingAttachments();
        const pill = $('rs-activity-pill');
        if (pill) {
          pill.textContent = 'Previous turn is still wrapping up — try sending again in a moment.';
          pill.hidden = false;
          setTimeout(() => { if (!state.isGenerating) pill.hidden = true; }, 4500);
        }
      }
    } else if (state.sessionId === promptSessionId) {
      state.items.push({ type: 'agent', thought: '', body: `Error: ${msg}` });
      renderTimeline();
    }
  } finally {
    state.localPromptSessions.delete(promptSessionId);
    if (!switchedAway) {
      clearSessionActiveTurn(promptSessionId);
    } else {
      syncActiveTurns();
    }
    if (state.sessionId === promptSessionId) {
      ttsFlush();
      if (!switchedAway) {
        setLiveActivity(null);
        drainPromptQueue(promptSessionId);
      }
    }
    refreshSessions();
    refreshInspector();
  }
}


let promptShiftHeld = false;
applyPrefsUI();
promptInputEl.addEventListener('input', () => {
  renderSlashPopup();
  syncComposerActionButton();
});
promptInputEl.addEventListener('click', renderSlashPopup);
promptInputEl.addEventListener('keydown', (e) => {
  if (e.key === 'Shift') promptShiftHeld = true;
  const popup = $('rs-slash-popup');
  if (popup && !popup.hidden && slashMatches.length) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      slashSelectedIdx = (slashSelectedIdx + 1) % slashMatches.length;
      renderSlashPopup();
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      slashSelectedIdx = (slashSelectedIdx - 1 + slashMatches.length) % slashMatches.length;
      renderSlashPopup();
      return;
    }
    if (e.key === 'Tab' || ((e.key === 'Enter' || e.keyCode === 13) && !e.shiftKey && !e.isComposing)) {
      e.preventDefault();
      acceptSlashMatch(slashSelectedIdx);
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      hideAutocompletePopup(popup);
      return;
    }
  }
  const isEnter = (e.key === 'Enter' || e.keyCode === 13) && !e.isComposing;
  if (isEnter && ((prefs.enterToSend && !e.shiftKey) || (!prefs.enterToSend && (e.ctrlKey || e.metaKey)))) {
    e.preventDefault();
    $('rs-slash-popup').hidden = true;
    $('rs-composer-form').requestSubmit();
  }
});
promptInputEl.addEventListener('keyup', (e) => {
  if (e.key === 'Shift') promptShiftHeld = false;
});
promptInputEl.addEventListener('blur', () => { promptShiftHeld = false; });
promptInputEl.addEventListener('beforeinput', (e) => {
  if (prefs.enterToSend && e.inputType === 'insertLineBreak' && !promptShiftHeld && !e.isComposing) {
    e.preventDefault();
    const popup = $('rs-slash-popup');
    if (popup && !popup.hidden && slashMatches.length) {
      acceptSlashMatch(slashSelectedIdx);
      return;
    }
    $('rs-slash-popup').hidden = true;
    $('rs-composer-form').requestSubmit();
  }
});

$('rs-stop-btn').onclick = () => {
  ttsStop();
  if (pttState.active) stopPtt(true);
  if (state.ws && state.sessionId) {
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: state.sessionId } }));
    setLiveActivity(null);
  }
};

function renderPendingAttachments() {
  const row = $('rs-pending-row');
  row.innerHTML = '';
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (!state.pendingImages.length && !state.pendingFiles.length) {
    row.hidden = true;
    return;
  }
  row.hidden = false;
  row.style.cssText = 'display:flex;flex-wrap:wrap;gap:0.4rem;align-items:center;';
  state.pendingImages.forEach((img, idx) => {
    const chip = document.createElement('div');
    chip.style.cssText = 'display:inline-flex;align-items:center;gap:0.4rem;padding:0.2rem 0.45rem 0.2rem 0.25rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
    chip.innerHTML = `<img src="data:${escapeHtml(img.mimeType)};base64,${img.data}" alt="" style="width:24px;height:24px;object-fit:cover;border-radius:0.3rem;"><span class="rs-mono" style="max-width:150px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(img.name)}</span>`;
    const rm = document.createElement('button');
    rm.type = 'button';
    rm.className = 'rs-mini-icon-btn';
    rm.title = 'Remove attachment';
    rm.setAttribute('aria-label', 'Remove attachment');
    rm.innerHTML = lucideSvg('x', 13);
    rm.onclick = () => {
      state.pendingImages.splice(idx, 1);
      renderPendingAttachments();
    };
    chip.appendChild(rm);
    row.appendChild(chip);
  });
  state.pendingFiles.forEach((f, idx) => {
    const chip = document.createElement('div');
    chip.style.cssText = 'display:inline-flex;align-items:center;gap:0.4rem;padding:0.22rem 0.45rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
    if (f.error) chip.style.borderColor = '#f87171';
    const sizeLabel = f.size >= 1024 * 1024
      ? `${(f.size / (1024 * 1024)).toFixed(1)} MB`
      : `${Math.max(1, Math.round((f.size || 0) / 1024))} KB`;
    const metaText = f.error ? f.error : (f.uploading ? 'Uploading…' : sizeLabel);
    const metaColor = f.error ? 'color:#f87171;' : '';
    chip.innerHTML = `${lucideSvg('file', 14)}<span class="rs-mono" style="max-width:160px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${escapeHtml(f.name)}">${escapeHtml(f.name)}</span><span class="rs-muted" style="font-size:0.68rem;${metaColor}">${escapeHtml(metaText)}</span>`;
    const rm = document.createElement('button');
    rm.type = 'button';
    rm.className = 'rs-mini-icon-btn';
    rm.title = 'Remove attachment';
    rm.setAttribute('aria-label', 'Remove attachment');
    rm.innerHTML = lucideSvg('x', 13);
    rm.onclick = () => {
      state.pendingFiles.splice(idx, 1);
      renderPendingAttachments();
    };
    chip.appendChild(rm);
    row.appendChild(chip);
  });
}

function isLikelyTextFile(file) {
  const mime = (file.type || '').toLowerCase();
  if (mime.startsWith('text/') || mime === 'application/json' || mime === 'application/xml' || mime === 'application/javascript') {
    return true;
  }
  const ext = (file.name || '').split('.').pop().toLowerCase();
  return ['txt', 'md', 'markdown', 'rs', 'kt', 'kts', 'java', 'ts', 'tsx', 'js', 'jsx', 'py', 'go', 'c', 'h', 'cpp', 'hpp', 'cs', 'json', 'toml', 'yaml', 'yml', 'xml', 'html', 'css', 'sh', 'bash', 'sql', 'csv', 'log', 'diff', 'patch'].includes(ext);
}

async function uploadBinaryAttachment(file, entry) {
  try {
    const qs = new URLSearchParams({ filename: file.name || 'upload.bin' });
    const res = await fetch(`${basePrefix}/api/uploads?${qs.toString()}`, {
      method: 'POST',
      headers: {
        ...authHeaders(),
        'Content-Type': file.type || 'application/octet-stream',
      },
      body: file,
    });
    if (!res.ok) {
      const msg = await res.text().catch(() => '');
      throw new Error(msg || `HTTP ${res.status}`);
    }
    const data = await res.json();
    entry.kind = 'uploaded';
    entry.serverPath = data.path;
    entry.mimeType = data.mime_type || file.type || 'application/octet-stream';
    entry.uploading = false;
    renderPendingAttachments();
  } catch (err) {
    entry.uploading = false;
    entry.error = `Upload failed (${err.message || 'error'})`;
    renderPendingAttachments();
  }
}

function attachBrowserFiles(fileList) {
  if (!fileList || !fileList.length) return;
  const files = Array.from(fileList);
  for (const file of files) {
    const mime = (file.type || '').toLowerCase();
    const name = file.name || 'attachment';
    if (mime.startsWith('image/') && file.size <= 10 * 1024 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        const b64 = String(reader.result || '').split(',')[1] || '';
        if (b64) {
          state.pendingImages.push({ mimeType: mime || 'image/png', data: b64, name });
          renderPendingAttachments();
        }
      };
      reader.readAsDataURL(file);
    } else if (mime.startsWith('audio/') && file.size <= 8 * 1024 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        const b64 = String(reader.result || '').split(',')[1] || '';
        if (b64) {
          state.pendingFiles.push({ kind: 'audio', mimeType: mime, data: b64, name, size: file.size });
          renderPendingAttachments();
        }
      };
      reader.readAsDataURL(file);
    } else if (isLikelyTextFile(file) && file.size <= 256 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        const text = String(reader.result || '');
        state.pendingFiles.push({ kind: 'text', mimeType: mime || 'text/plain', text, name, size: file.size });
        renderPendingAttachments();
      };
      reader.readAsText(file);
    } else if (file.size <= 50 * 1024 * 1024) {
      const entry = { kind: 'uploaded', mimeType: mime || 'application/octet-stream', name, size: file.size, uploading: true, serverPath: '' };
      state.pendingFiles.push(entry);
      renderPendingAttachments();
      uploadBinaryAttachment(file, entry);
    } else {
      state.pendingFiles.push({ kind: 'error', name, size: file.size, error: 'Too large (>50 MB)' });
      renderPendingAttachments();
    }
  }
}

$('rs-image-input').onchange = (e) => {
  attachBrowserFiles(e.target.files);
  e.target.value = '';
};

$('rs-prompt-input').addEventListener('paste', (e) => {
  const files = e.clipboardData && e.clipboardData.files;
  if (files && files.length) {
    e.preventDefault();
    attachBrowserFiles(files);
  }
});

// Window-wide drag-and-drop file attachment overlay.
let dragDepth = 0;
const dropOverlay = $('rs-drop-overlay');
const hasFilesTransfer = (ev) => {
  const dt = ev.dataTransfer;
  if (!dt || !dt.types) return false;
  return Array.from(dt.types).includes('Files');
};
window.addEventListener('dragenter', (ev) => {
  if (!hasFilesTransfer(ev)) return;
  ev.preventDefault();
  dragDepth += 1;
  if (dropOverlay) dropOverlay.hidden = false;
});
window.addEventListener('dragover', (ev) => {
  if (!hasFilesTransfer(ev)) return;
  ev.preventDefault();
  if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'copy';
});
window.addEventListener('dragleave', (ev) => {
  if (dragDepth <= 0) return;
  dragDepth = Math.max(0, dragDepth - 1);
  if (dragDepth === 0 && dropOverlay) dropOverlay.hidden = true;
});
window.addEventListener('drop', (ev) => {
  dragDepth = 0;
  if (dropOverlay) dropOverlay.hidden = true;
  if (!hasFilesTransfer(ev)) return;
  ev.preventDefault();
  attachBrowserFiles(ev.dataTransfer.files);
  const inp = $('rs-prompt-input');
  if (inp) inp.focus();
});
