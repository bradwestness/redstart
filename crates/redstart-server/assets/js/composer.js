$('rs-composer-form').onsubmit = async (e) => {
  e.preventDefault();
  if (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer()) return;
  if (typeof resetComposerHistoryNav === 'function') resetComposerHistoryNav();
  const input = $('rs-prompt-input');
  const text = input.value.trim();
  if (state.pendingFiles.some((f) => f.uploading)) return;
  const readyFiles = state.pendingFiles.filter((f) => !f.error);
  if (!text && !state.pendingImages.length && !readyFiles.length) return;
  const images = state.pendingImages.slice();
  const files = readyFiles.slice();
  const blurOnMobile = () => {
    if (window.matchMedia && window.matchMedia('(max-width: 768px)').matches) input.blur();
  };
  if (!images.length && !files.length && typeof parseLocalSlashCommand === 'function' && parseLocalSlashCommand(text)) {
    input.value = '';
    blurOnMobile();
    state.drafts.delete(state.sessionId);
    if (typeof renderSlashPopup === 'function') renderSlashPopup();
    if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
    await executeLocalSlashCommand(text);
    return;
  }
  if (typeof trySubmitPendingElicitationFromComposer === 'function') {
    const elicitOutcome = trySubmitPendingElicitationFromComposer(text, images, files);
    if (elicitOutcome === 'submitted') {
      input.value = '';
      blurOnMobile();
      state.drafts.delete(state.sessionId);
      if (typeof renderSlashPopup === 'function') renderSlashPopup();
      if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
      return;
    }
    if (elicitOutcome === 'blocked') return;
  }
  const activeTurn = state.sessionId && (state.isGenerating || state.activeTurns.has(state.sessionId));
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

function restoreFailedComposerDraft(rawText, images, files, targetSid = null) {
  if (targetSid && state.sessionId !== targetSid) {
    const prev = state.drafts.get(targetSid) || { text: '', images: [], files: [] };
    state.drafts.set(targetSid, {
      text: prev.text && prev.text.trim() ? prev.text : (rawText || ''),
      images: prev.images && prev.images.length ? prev.images : images.slice(),
      files: prev.files && prev.files.length ? prev.files : files.slice(),
    });
    return;
  }
  const input = $('rs-prompt-input');
  if (input && !input.value.trim() && rawText) input.value = rawText;
  if (!state.pendingImages.length && images.length) state.pendingImages = images.slice();
  if (!state.pendingFiles.length && files.length) state.pendingFiles = files.slice();
  renderPendingAttachments();
}

const TRANSIENT_BUSY_RE = /being cancell?ed|wait for it to finish|already running|in progress|session is busy|active turn|concurrent/i;

function removeOptimisticPromptItem(sid, item, token) {
  const drop = (list) => {
    if (!Array.isArray(list)) return false;
    for (let i = list.length - 1; i >= 0; i -= 1) {
      if (list[i] === item || (token != null && list[i] && list[i]._dispatchToken === token)) {
        list.splice(i, 1);
        return true;
      }
    }
    return false;
  };
  let removedCur = false;
  if (state.sessionId === sid) {
    removedCur = drop(state.items);
    if (state.isReplaying) drop(state.replayBuffer);
  }
  const cached = sid && state.sessionCache && state.sessionCache.get(sid);
  if (cached) drop(cached.items);
  if (removedCur) renderTimeline();
}

async function dispatchPrompt({ text, images = [], files = [], interrupt = false }) {
  if (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer()) {
    restoreFailedComposerDraft(text, images, files, state.sessionId);
    return;
  }
  const originSid = state.sessionId;
  const ready = await ensureSessionConnectedForSend();
  if (!ready || !state.sessionId || (originSid && state.sessionId !== originSid)) {
    restoreFailedComposerDraft(text, images, files, originSid);
    return;
  }
  const isBusyNow = state.isGenerating || state.activeTurns.has(state.sessionId);
  if (isBusyNow && !interrupt && prefs.busySendMode !== 'interrupt') {
    enqueuePrompt(state.sessionId, { text, images, files });
    return;
  }
  const useSteerExt = Boolean(isBusyNow && (interrupt || prefs.busySendMode === 'interrupt'));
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
  if (!blocks.length) {
    restoreFailedComposerDraft(text, images, files);
    return;
  }
  const displayFallback = fileLabels.length
    ? `[Attached ${fileLabels.join(', ')}]`
    : (images.length === 1 ? '[Image attached]' : `[${images.length} images attached]`);
  const displayText = text
    ? (fileLabels.length ? `${text}\n[Attached: ${fileLabels.join(', ')}]` : text)
    : displayFallback;
  const dispatchToken = ++state.promptDispatchSeq;
  const promptSessionId = state.sessionId;
  const promptCwd = state.cwd;
  const savedPendingImages = images.slice();
  const savedPendingFiles = files.slice();
  const optimisticUserItem = { type: 'user', body: displayText, _steered: useSteerExt, _dispatchToken: dispatchToken };
  state.planSteps = [];
  state.planVisibleOverride = null;
  renderPlanBar();
  const optimisticTarget = (state.isReplaying && Array.isArray(state.replayBuffer)) ? state.replayBuffer : state.items;
  optimisticTarget.push(optimisticUserItem);
  state.isPinnedToBottom = true;
  state.autoScrollingUntil = Date.now() + 250;
  state.unseenUpdates = 0;
  updateJumpLatestBtn();
  upsertLocalSession(promptSessionId, { cwd: promptCwd }, true);
  state.localPromptSessions.set(promptSessionId, dispatchToken);
  if (typeof markSessionActiveStart === 'function') markSessionActiveStart(promptSessionId);
  setSessionActiveTurn(promptSessionId, 'Thinking…', state.activeAgentId);
  setLiveActivity('Thinking…');
  renderTimeline();
  saveSessionCache();
  let switchedAway = false;
  let transientBusy = false;
  try {
    if (prefs.browserNotifications && 'Notification' in window && Notification.permission === 'default') {
      Notification.requestPermission().then(() => {
        if (typeof applyPrefsUI === 'function') applyPrefsUI();
      }).catch(() => {});
    }
    const promptParams = useSteerExt
      ? { sessionId: promptSessionId, prompt: blocks, _meta: { redstart: { queueMode: 'steer', cwd: promptCwd } } }
      : { sessionId: promptSessionId, prompt: blocks };
    const promptRes = await rpcCall('session/prompt', promptParams);
    const asyncAccepted = promptRes && (promptRes.stopReason === 'queued' || promptRes.stopReason === 'steered');
    if (asyncAccepted) {
      switchedAway = true;
      // For queued/v1-steered prompts, remove the optimistic bubble if queued_dispatched hasn't
      // replaced it yet so the canonical chronological bubble appears once without duplication.
      if (promptRes.stopReason === 'queued') {
        removeOptimisticPromptItem(promptSessionId, optimisticUserItem, dispatchToken);
      }
      if (promptRes.stopReason === 'steered' && state.sessionId === promptSessionId) {
        setSessionActiveTurn(promptSessionId, 'Steering…', state.activeAgentId);
        setLiveActivity('Steering…');
      }
    }
    const isLatestDispatch = state.localPromptSessions.get(promptSessionId) === dispatchToken;
    if (!asyncAccepted && isLatestDispatch && state.sessionId === promptSessionId && state.planSteps && state.planSteps.length && typeof finalizePlanSteps === 'function') {
      state.planSteps = finalizePlanSteps(state.planSteps, promptRes && promptRes.stopReason);
    }
    if (!asyncAccepted && isLatestDispatch && typeof notifyTurnReady === 'function') {
      notifyTurnReady(promptSessionId, promptRes && promptRes.stopReason);
    }
  } catch (err) {
    const msg = String((err && err.message) || '');
    if (msg === 'Connection switched' || msg === 'Disconnected' || msg === 'Reconnecting') {
      switchedAway = true;
    } else if (TRANSIENT_BUSY_RE.test(msg)) {
      transientBusy = true;
      if (state.localPromptSessions.get(promptSessionId) === dispatchToken) {
        removeOptimisticPromptItem(promptSessionId, optimisticUserItem, dispatchToken);
        restoreFailedComposerDraft(text, savedPendingImages, savedPendingFiles, promptSessionId);
      }
    } else if (state.sessionId === promptSessionId && state.localPromptSessions.get(promptSessionId) === dispatchToken) {
      state.items.push({ type: 'agent', thought: '', body: `Error: ${msg}` });
      renderTimeline();
    }
  } finally {
    const isLatestDispatch = state.localPromptSessions.get(promptSessionId) === dispatchToken;
    if (isLatestDispatch) {
      if (transientBusy) {
        state.localPromptSessions.delete(promptSessionId);
        if (state.sessionId === promptSessionId) {
          setLiveActivity(null);
          showTransientNotice('Previous turn is still wrapping up — try sending again in a moment.', 4500);
        }
        syncActiveTurns();
      } else if (!switchedAway) {
        if (typeof cancelPendingInteractiveForSession === 'function') {
          cancelPendingInteractiveForSession(promptSessionId);
        }
        clearSessionActiveTurn(promptSessionId, dispatchToken);
        if (state.sessionId === promptSessionId) {
          ttsFlush();
          setLiveActivity(null);
          drainPromptQueue(promptSessionId);
        }
      } else {
        state.localPromptSessions.delete(promptSessionId);
        if (state.sessionId === promptSessionId) ttsFlush();
        syncActiveTurns();
      }
    }
    refreshSessions();
    refreshInspector();
  }
}


let promptShiftHeld = false;
applyPrefsUI();
promptInputEl.addEventListener('input', () => {
  if (typeof resetComposerHistoryNav === 'function') resetComposerHistoryNav();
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
  if (typeof handleComposerArrowKey === 'function' && handleComposerArrowKey(e, promptInputEl)) {
    return;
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
  if (state.ws && state.ws.readyState === WebSocket.OPEN && state.sessionId) {
    const sid = state.sessionId;
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: sid } }));
    if (typeof cancelPendingInteractiveForSession === 'function') cancelPendingInteractiveForSession(sid);
    if (typeof clearSessionActiveTurn === 'function') clearSessionActiveTurn(sid);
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
  const makeRemoveBtn = (onRemove) => {
    const rm = document.createElement('button');
    rm.type = 'button';
    rm.className = 'rs-mini-icon-btn';
    rm.title = 'Remove attachment';
    rm.setAttribute('aria-label', 'Remove attachment');
    rm.innerHTML = lucideSvg('x', 13);
    rm.onclick = onRemove;
    return rm;
  };
  state.pendingImages.forEach((img, idx) => {
    const chip = document.createElement('div');
    chip.style.cssText = 'display:inline-flex;align-items:center;gap:0.4rem;padding:0.2rem 0.45rem 0.2rem 0.25rem;border:1px solid var(--rs-border);border-radius:0.5rem;background:rgba(148,163,184,0.1);font-size:0.76rem;';
    chip.innerHTML = `<img src="data:${escapeHtml(img.mimeType)};base64,${img.data}" alt="" style="width:24px;height:24px;object-fit:cover;border-radius:0.3rem;"><span class="rs-mono" style="max-width:150px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(img.name)}</span>`;
    chip.appendChild(makeRemoveBtn(() => { state.pendingImages.splice(idx, 1); renderPendingAttachments(); }));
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
    chip.appendChild(makeRemoveBtn(() => { state.pendingFiles.splice(idx, 1); renderPendingAttachments(); }));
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
  const targetSid = state.sessionId;
  const pushAttachment = (pendingKey, draftKey, entry) => {
    if (state.sessionId === targetSid) {
      state[pendingKey].push(entry);
      renderPendingAttachments();
    } else if (targetSid) {
      const d = state.drafts.get(targetSid) || { text: '', images: [], files: [] };
      d[draftKey].push(entry);
      state.drafts.set(targetSid, d);
    }
  };
  const pushImage = (img) => pushAttachment('pendingImages', 'images', img);
  const pushFile = (entry) => pushAttachment('pendingFiles', 'files', entry);
  const files = Array.from(fileList);
  for (const file of files) {
    const mime = (file.type || '').toLowerCase();
    const name = file.name || 'attachment';
    if (mime.startsWith('image/') && file.size <= 10 * 1024 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        const b64 = String(reader.result || '').split(',')[1] || '';
        if (b64) pushImage({ mimeType: mime || 'image/png', data: b64, name });
      };
      reader.readAsDataURL(file);
    } else if (mime.startsWith('audio/') && file.size <= 8 * 1024 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        const b64 = String(reader.result || '').split(',')[1] || '';
        if (b64) pushFile({ kind: 'audio', mimeType: mime, data: b64, name, size: file.size });
      };
      reader.readAsDataURL(file);
    } else if (isLikelyTextFile(file) && file.size <= 256 * 1024) {
      const reader = new FileReader();
      reader.onload = () => {
        pushFile({ kind: 'text', mimeType: mime || 'text/plain', text: String(reader.result || ''), name, size: file.size });
      };
      reader.readAsText(file);
    } else if (file.size <= 50 * 1024 * 1024) {
      const entry = { kind: 'uploaded', mimeType: mime || 'application/octet-stream', name, size: file.size, uploading: true, serverPath: '' };
      pushFile(entry);
      uploadBinaryAttachment(file, entry);
    } else {
      pushFile({ kind: 'error', name, size: file.size, error: 'Too large (>50 MB)' });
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
