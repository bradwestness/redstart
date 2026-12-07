const pairDialog = $('rs-pair-dialog');
const urlParams = new URLSearchParams(window.location.search);
const initialTab = urlParams.get('tab');
if (initialTab && ['changes', 'files', 'history', 'host'].includes(initialTab)) {
  state.inspectorTab = initialTab;
  $('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((c) => {
    c.classList.toggle('active', c.dataset.tab === initialTab);
  });
}
const markPairSeen = () => {
  try { localStorage.setItem('rs_pair_onboarded', '1'); } catch {}
};
$('rs-continue-btn').onclick = () => {
  if (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer()) {
    window.location.reload();
    return;
  }
  $('rs-continue-banner').hidden = true;
  boot();
};
document.addEventListener('visibilitychange', async () => {
  if (document.visibilityState !== 'visible') return;
  if (typeof isHardIncompatibleServer === 'function' && isHardIncompatibleServer()) {
    $('rs-continue-banner').hidden = true;
    return;
  }
  if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
    $('rs-continue-msg').textContent = 'Redstart was paused while in the background.';
    $('rs-continue-banner').hidden = false;
    return;
  }
  try {
    const latest = await apiGet('/api/state');
    if (latest && latest.active_session_id && latest.active_session_id !== state.sessionId) {
      $('rs-continue-msg').textContent = 'Another device switched sessions.';
      $('rs-continue-banner').hidden = false;
    }
    syncActiveTurns();
  } catch {}
});
$('rs-new-session-btn').onclick = openNewSessionDialog;
$('rs-new-session-close').onclick = () => $('rs-new-session-dialog').close();
$('rs-new-session-cancel').onclick = () => $('rs-new-session-dialog').close();
$('rs-dir-home-btn').onclick = () => {
  $('rs-new-cwd-input').value = '~';
  loadDirSuggestions('~');
};
let dirInputTimer = null;
$('rs-new-cwd-input').addEventListener('input', (ev) => {
  clearTimeout(dirInputTimer);
  dirInputTimer = setTimeout(() => loadDirSuggestions(ev.target.value), 120);
});
$('rs-new-cwd-input').addEventListener('keydown', (ev) => {
  if (ev.key === 'Tab' && state.dirListing && state.dirListing.entries && state.dirListing.entries.length) {
    ev.preventDefault();
    const top = state.dirListing.entries[0];
    $('rs-new-cwd-input').value = top.path;
    loadDirSuggestions(top.path);
  }
});
$('rs-new-session-form').onsubmit = async (ev) => {
  ev.preventDefault();
  const dir = $('rs-new-cwd-input').value.trim();
  $('rs-new-session-dialog').close();
  shell.classList.remove('show-mobile-sidebar');
  await startNewSession(dir || state.cwd);
};
const openPairDialog = () => {
  shell.classList.remove('show-mobile-sidebar');
  const img = $('rs-pair-qr-img');
  if (img) loadAuthImageInto(img, '/pair.svg');
  pairDialog.showModal();
};
if ($('rs-side-pair-btn')) $('rs-side-pair-btn').onclick = openPairDialog;
$('rs-pair-close').onclick = () => pairDialog.close();
$('rs-pair-done').onclick = () => pairDialog.close();
pairDialog.addEventListener('close', () => {
  markPairSeen();
  if (typeof revokeAuthImageBlob === 'function') revokeAuthImageBlob($('rs-pair-qr-img'));
});
const aboutDialog = $('rs-about-dialog');
const openAboutDialog = () => {
  shell.classList.remove('show-mobile-sidebar');
  if (aboutDialog && !aboutDialog.open) aboutDialog.showModal();
};
if ($('rs-about-btn')) $('rs-about-btn').onclick = openAboutDialog;
if ($('rs-brand-about-btn')) $('rs-brand-about-btn').onclick = openAboutDialog;
if ($('rs-about-close')) $('rs-about-close').onclick = () => aboutDialog.close();
if ($('rs-about-done')) $('rs-about-done').onclick = () => aboutDialog.close();
if (aboutDialog) {
  aboutDialog.addEventListener('click', (ev) => {
    if (ev.target === aboutDialog) aboutDialog.close();
  });
}
const toggleWorkspacePanel = () => {
  if (window.innerWidth <= 1024) {
    shell.classList.remove('show-mobile-sidebar');
    shell.classList.toggle('show-mobile-inspector');
  } else {
    shell.classList.toggle('hide-inspector');
  }
  syncWorkspaceToggleIcon();
};
if ($('rs-topbar-cwd')) $('rs-topbar-cwd').onclick = toggleWorkspacePanel;
updateTopbarCwd();
const viewerDialog = $('rs-viewer-dialog');
$('rs-viewer-close').onclick = closeViewerDialog;
viewerDialog.addEventListener('click', (ev) => {
  if (ev.target === viewerDialog) closeViewerDialog();
});
viewerDialog.addEventListener('close', () => {
  if (typeof cleanupViewerBody === 'function') cleanupViewerBody();
  else revokeViewerBlobUrls($('rs-viewer-body'));
});
try {
  if (!localStorage.getItem('rs_pair_onboarded') && urlParams.get('nopair') !== '1') {
    openPairDialog();
  }
} catch {}
function syncWorkspaceToggleIcon() {
  const btn = $('rs-ws-toggle-btn');
  if (!btn) return;
  const isOpen = window.innerWidth <= 1024
    ? shell.classList.contains('show-mobile-inspector')
    : !shell.classList.contains('hide-inspector');
  btn.innerHTML = lucideSvg(isOpen ? 'panelRightClose' : 'panelRightOpen', 18);
  btn.title = isOpen ? 'Hide workspace panel' : 'Show workspace panel';
  btn.setAttribute('aria-label', btn.title);
  if (typeof syncHostLivePolling === 'function') syncHostLivePolling();
}
$('rs-ws-refresh-btn').onclick = refreshInspector;
$('rs-ws-toggle-btn').onclick = toggleWorkspacePanel;
$('rs-menu-btn').onclick = () => {
  shell.classList.remove('show-mobile-inspector');
  shell.classList.toggle('show-mobile-sidebar');
  syncWorkspaceToggleIcon();
};
$('rs-drawer-backdrop').onclick = () => {
  shell.classList.remove('show-mobile-sidebar', 'show-mobile-inspector');
  syncWorkspaceToggleIcon();
};
window.addEventListener('resize', syncWorkspaceToggleIcon);
syncWorkspaceToggleIcon();

(function initInspectorResizer() {
  const resizer = $('rs-inspector-resizer');
  if (!resizer) return;
  const DEFAULT_WIDTH = 340;
  const MIN_WIDTH = 260;
  const MAX_WIDTH_ABS = 680;
  const SIDEBAR_WIDTH = 280;
  const MIN_CHAT_WIDTH = 420;
  const STORAGE_KEY = 'rs_inspector_width';

  let preferredWidth = DEFAULT_WIDTH;
  try {
    const saved = Number(localStorage.getItem(STORAGE_KEY));
    if (Number.isFinite(saved) && saved >= MIN_WIDTH && saved <= MAX_WIDTH_ABS) {
      preferredWidth = Math.round(saved);
    }
  } catch {}

  const computeBounds = () => {
    const vw = window.innerWidth || 1280;
    const maxW = Math.max(
      MIN_WIDTH,
      Math.min(MAX_WIDTH_ABS, Math.floor(vw * 0.5), vw - SIDEBAR_WIDTH - MIN_CHAT_WIDTH),
    );
    return { min: MIN_WIDTH, max: maxW };
  };

  const applyWidth = (rawPx, persist = false) => {
    const { min, max } = computeBounds();
    const clamped = Math.max(min, Math.min(max, Math.round(rawPx)));
    shell.style.setProperty('--rs-inspector-width', `${clamped}px`);
    resizer.setAttribute('aria-valuemin', String(min));
    resizer.setAttribute('aria-valuemax', String(max));
    resizer.setAttribute('aria-valuenow', String(clamped));
    if (persist) {
      preferredWidth = clamped;
      try { localStorage.setItem(STORAGE_KEY, String(clamped)); } catch {}
    }
    return clamped;
  };

  applyWidth(preferredWidth, false);
  window.addEventListener('resize', () => {
    if (window.innerWidth > 1024) applyWidth(preferredWidth, false);
  });

  let activePointerId = null;
  let lastWidth = preferredWidth;

  const stopDrag = (commit) => {
    if (activePointerId === null) return;
    try { resizer.releasePointerCapture(activePointerId); } catch {}
    activePointerId = null;
    shell.classList.remove('is-resizing');
    resizer.classList.remove('is-dragging');
    if (commit) applyWidth(lastWidth, true);
  };

  resizer.addEventListener('pointerdown', (ev) => {
    if (window.innerWidth <= 1024 || ev.button !== 0) return;
    ev.preventDefault();
    activePointerId = ev.pointerId;
    resizer.setPointerCapture(ev.pointerId);
    shell.classList.add('is-resizing');
    resizer.classList.add('is-dragging');
    lastWidth = applyWidth(window.innerWidth - ev.clientX, false);
  });

  resizer.addEventListener('pointermove', (ev) => {
    if (ev.pointerId !== activePointerId) return;
    lastWidth = applyWidth(window.innerWidth - ev.clientX, false);
  });

  resizer.addEventListener('pointerup', (ev) => {
    if (ev.pointerId === activePointerId) stopDrag(true);
  });
  resizer.addEventListener('pointercancel', (ev) => {
    if (ev.pointerId === activePointerId) stopDrag(false);
  });

  resizer.addEventListener('dblclick', () => {
    if (window.innerWidth <= 1024) return;
    applyWidth(DEFAULT_WIDTH, true);
  });

  resizer.addEventListener('keydown', (ev) => {
    if (window.innerWidth <= 1024) return;
    const step = ev.shiftKey ? 40 : 20;
    const current = Number(resizer.getAttribute('aria-valuenow')) || preferredWidth;
    if (ev.key === 'ArrowLeft') {
      ev.preventDefault();
      applyWidth(current + step, true);
    } else if (ev.key === 'ArrowRight') {
      ev.preventDefault();
      applyWidth(current - step, true);
    } else if (ev.key === 'Home' || ev.key === 'Enter') {
      ev.preventDefault();
      applyWidth(DEFAULT_WIDTH, true);
    }
  });
})();
const themeMq = window.matchMedia('(prefers-color-scheme: light)');
function getStoredThemePref() {
  try {
    const v = localStorage.getItem('rs_theme_pref');
    if (v === 'system' || v === 'light' || v === 'dark') return v;
  } catch {}
  return 'system';
}
function applyThemePref(pref) {
  const mode = (pref === 'light' || pref === 'dark') ? pref : 'system';
  const effective = mode === 'system' ? (themeMq.matches ? 'light' : 'dark') : mode;
  document.documentElement.setAttribute('data-theme', effective);
  const chips = $('rs-theme-chips');
  if (chips) {
    chips.querySelectorAll('button[data-theme-pref]').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.themePref === mode);
    });
  }
  if (typeof refreshAllSvgCardsForTheme === 'function') refreshAllSvgCardsForTheme();
  if (typeof refreshHostPanelForTheme === 'function') refreshHostPanelForTheme();
}
const themeChipsEl = $('rs-theme-chips');
if (themeChipsEl) {
  themeChipsEl.querySelectorAll('button[data-theme-pref]').forEach((btn) => {
    btn.onclick = () => {
      const next = btn.dataset.themePref || 'system';
      try { localStorage.setItem('rs_theme_pref', next); } catch {}
      applyThemePref(next);
    };
  });
}
if (themeMq.addEventListener) {
  themeMq.addEventListener('change', () => {
    if (getStoredThemePref() === 'system') applyThemePref('system');
  });
}
applyThemePref(getStoredThemePref());
function exportCurrentTranscript() {
  const lines = [`# ${$('rs-session-title').textContent}\n`];
  for (const i of state.items) {
    if (i.type === 'user') lines.push(`## You\n\n${i.body}\n`);
    else if (i.type === 'agent' && i.body) lines.push(`## Agent\n\n${i.body}\n`);
  }
  const blob = new Blob([lines.join('\n')], { type: 'text/markdown' });
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = 'redstart-transcript.md';
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}
if ($('rs-export-btn')) $('rs-export-btn').onclick = exportCurrentTranscript;

$('rs-filter-chips').querySelectorAll('.rs-chip').forEach((btn) => {
  btn.onclick = () => setSessionFilter(btn.dataset.filter);
});

$('rs-inspector-tabs').querySelectorAll('.rs-chip').forEach((btn) => {
  btn.onclick = () => switchInspectorTab(btn.dataset.tab);
});

let searchTimer = null;
$('rs-search-input').oninput = (e) => {
  state.searchQuery = e.target.value;
  clearTimeout(searchTimer);
  if (state.searchQuery.trim().length < 2) {
    state.searchSnippets = {};
    renderSessions();
    return;
  }
  searchTimer = setTimeout(async () => {
    const q = state.searchQuery;
    try {
      const hits = await apiGet(`/api/search?q=${encodeURIComponent(q)}`);
      if (state.searchQuery !== q) return;
      state.searchSnippets = {};
      for (const h of hits) state.searchSnippets[h.session_id] = h.snippet;
    } catch {}
    if (state.searchQuery === q) renderSessions();
  }, 150);
};

const timelineEl = $('rs-timeline');
if (timelineEl) {
  timelineEl.addEventListener('scroll', () => {
    if (Date.now() < state.autoScrollingUntil) return;
    const dist = timelineEl.scrollHeight - timelineEl.scrollTop - timelineEl.clientHeight;
    const nearBottom = dist <= 48;
    if (nearBottom !== state.isPinnedToBottom) {
      state.isPinnedToBottom = nearBottom;
      if (nearBottom) state.unseenUpdates = 0;
      updateJumpLatestBtn();
    }
  }, { passive: true });
}
const jumpLatestBtn = $('rs-jump-latest-btn');
if (jumpLatestBtn) {
  jumpLatestBtn.onclick = () => {
    state.isPinnedToBottom = true;
    state.autoScrollingUntil = Date.now() + 650;
    state.unseenUpdates = 0;
    updateJumpLatestBtn();
    if (timelineEl) timelineEl.scrollTo({ top: timelineEl.scrollHeight, behavior: 'smooth' });
  };
}

document.body.addEventListener('click', (ev) => {
  const link = ev.target && ev.target.closest ? ev.target.closest('a.rs-file-link[data-file-href]') : null;
  if (!link) return;
  ev.preventDefault();
  const href = link.dataset.fileHref || '';
  if (typeof resolveWorkspaceFileHref !== 'function') return;
  const resolved = resolveWorkspaceFileHref(href, state.cwd);
  if (!resolved) return;
  if (resolved.isArtifact || !resolved.isRelative) {
    if (typeof downloadWorkspaceFile === 'function') downloadWorkspaceFile(resolved.path);
  } else if (typeof previewFile === 'function') {
    previewFile(resolved.path);
  }
});

function formatBridgeBytes(n) {
  if (!Number.isFinite(n) || n < 1024) return `${Math.max(0, Math.round(n || 0))} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

function showPhoneBridgeToast({ icon, title, preview, actionLabel, onAction }) {
  const prev = document.getElementById('rs-phone-bridge-toast');
  if (prev) prev.remove();
  const card = document.createElement('div');
  card.id = 'rs-phone-bridge-toast';
  card.setAttribute('role', 'status');
  card.style.cssText = 'position:fixed;right:1rem;bottom:5.25rem;z-index:950;max-width:min(24rem,calc(100vw - 2rem));background:var(--rs-surface,#181c24);border:1px solid var(--rs-border,#2d3340);border-radius:0.75rem;padding:0.7rem 0.85rem;box-shadow:0 12px 32px rgba(0,0,0,0.45);display:flex;flex-direction:column;gap:0.45rem;font-size:0.84rem;';
  card.innerHTML = `<div style="display:flex;align-items:center;gap:0.45rem;"><span style="color:var(--rs-accent);display:inline-flex;">${lucideSvg(icon, 16)}</span><strong style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(title)}</strong><button type="button" class="rs-mini-icon-btn" data-dismiss aria-label="Dismiss">${lucideSvg('x', 14)}</button></div>`
    + (preview ? `<div class="rs-mono rs-muted" style="font-size:0.76rem;max-height:4.2rem;overflow:hidden;word-break:break-all;white-space:pre-wrap;">${escapeHtml(preview)}</div>` : '')
    + `<div style="display:flex;justify-content:flex-end;gap:0.45rem;"><button type="button" class="rs-chip active" data-run style="display:inline-flex;align-items:center;gap:0.3rem;">${lucideSvg(icon, 13)}<span>${escapeHtml(actionLabel)}</span></button></div>`;
  card.querySelector('[data-dismiss]').onclick = () => card.remove();
  card.querySelector('[data-run]').onclick = async () => {
    try { await onAction(); } finally { card.remove(); }
  };
  document.body.appendChild(card);
}

function handlePhoneBridgeAction(params) {
  if (!params || !params.action) return false;
  if (params.action === 'speak' && params.text) {
    if (params.interrupt && typeof ttsStop === 'function') ttsStop();
    if (typeof ttsSpeakChunk === 'function') ttsSpeakChunk(String(params.text));
    showTransientNotice(String(params.text).slice(0, 80), 4500);
    return true;
  }
  if (params.action === 'copy_clipboard' && params.text) {
    const text = String(params.text);
    const sensitive = Boolean(params.sensitive);
    showPhoneBridgeToast({
      icon: 'copy',
      title: params.label || 'Copy snippet',
      preview: sensitive ? '•••••••••••• (sensitive)' : text.slice(0, 180),
      actionLabel: 'Copy',
      onAction: async () => {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(text);
          showTransientNotice('Copied to clipboard');
        }
      },
    });
    return true;
  }
  if (params.action === 'receive_file' && params.path && params.cwd) {
    const filename = params.filename || String(params.path).split('/').pop() || 'download';
    const sizeLabel = formatBridgeBytes(Number(params.sizeBytes || 0));
    const dlUrl = `${basePrefix}/workspace/download?cwd=${encodeURIComponent(params.cwd)}&path=${encodeURIComponent(params.path)}`;
    showPhoneBridgeToast({
      icon: 'download',
      title: params.label || filename,
      preview: `${filename} · ${sizeLabel}`,
      actionLabel: 'Download',
      onAction: () => {
        const a = document.createElement('a');
        a.href = dlUrl;
        a.download = filename;
        document.body.appendChild(a);
        a.click();
        a.remove();
      },
    });
    return true;
  }
  if (params.action === 'open_url' && params.url && /^https?:\/\//i.test(String(params.url))) {
    const url = String(params.url);
    showPhoneBridgeToast({
      icon: 'eye',
      title: params.label || 'Open link',
      preview: url,
      actionLabel: 'Open',
      onAction: () => window.open(url, '_blank', 'noopener,noreferrer'),
    });
    return true;
  }
  return false;
}

boot();
