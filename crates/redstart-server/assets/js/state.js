const shell = document.querySelector('.rs-shell');
const basePrefix = (shell.dataset.basePrefix || '').replace(/\/$/, '');
const token = new URLSearchParams(window.location.search).get('token') || '';
const state = {
  cwd: shell.dataset.defaultCwd || '.',
  agents: [],
  activeAgentId: null,
  sessions: [],
  meta: {},
  searchSnippets: {},
  filter: 'recent',
  searchQuery: '',
  sessionId: null,
  configOptions: [],
  openConfigId: null,
  usage: null,
  replayUsage: null,
  usagePopoverOpen: false,
  agentTier: null,
  items: [],
  replayBuffer: null,
  replayPlanSteps: null,
  replayConfigOptions: null,
  sessionCache: new Map(),
  inspectorScroll: {},
  inspectorPanelSigs: {},
  planSteps: [],
  planExpanded: true,
  planVisibleOverride: null,
  isGenerating: false,
  activityLabel: null,
  pendingImages: [],
  pendingFiles: [],
  promptQueues: new Map(),
  drafts: new Map(),
  expandedDetails: new Set(),
  expandedTopLevelDetails: new Set(),
  isPinnedToBottom: true,
  autoScrollingUntil: 0,
  unseenUpdates: 0,
  inspectorTab: 'changes',
  gitStatus: null,
  wsFiles: [],
  wsFilesCwd: '',
  wsFileQuery: '',
  wsExpandedDirs: new Set(),
  gitHistory: null,
  historyPath: null,
  hostStats: null,
  slashCommands: [],
  dirListing: null,
  recentOrder: new Map(),
  activeTurns: new Map(),
  localPromptSessions: new Map(),
  promptDispatchSeq: 0,
  loadingSessions: new Map(),
  pendingPermissions: new Map(),
  pendingElicitations: new Map(),
  resolvedInteractiveIds: new Set(),
  authCaps: null,
  serverHandshake: null,
  compatBannerDismissedKey: null,
  serverUpdateBusy: false, serverUpdateAvailable: false,
  queueFetchSeq: new Map(),
  refreshSessionsSeq: 0,
  activeTurnsTimer: null,
  activeTurnsSeq: 0,
  lastActiveTurnsSig: '',
  wsLiveEventSeq: 0,
  openSessionPromise: null,
  reconnectSendPromise: null,
  ws: null,
  rpcId: Math.floor(Math.random() * 1_000_000_000) + 1,
  pendingRpc: new Map(),
  isReplaying: false,
  renderRaf: null,
  loadSeq: 0,
  savedState: { active_agent_id: null, active_session_id: null, active_cwd: null, last_sessions_by_agent: {} },
};

function getTabSessionForAgent(agentId) {
  try {
    return sessionStorage.getItem(`rs_tab_session:${agentId || 'default'}`) || null;
  } catch {
    return null;
  }
}

function pickPreferredSession(agentId) {
  const tabSession = getTabSessionForAgent(agentId);
  const savedForAgent = tabSession
    || (agentId && state.savedState.last_sessions_by_agent
      ? state.savedState.last_sessions_by_agent[agentId]
      : state.savedState.active_session_id);
  if (savedForAgent) {
    const found = state.sessions.find((s) => s.sessionId === savedForAgent);
    if (found) return found;
  }
  const unarchived = state.sessions
    .filter((s) => !(state.meta[s.sessionId] || {}).archived)
    .sort((a, b) => (typeof sessionRecencyScore === 'function' ? sessionRecencyScore(b) - sessionRecencyScore(a) : 0));
  return unarchived[0] || null;
}

function persistClientState(patch) {
  if (patch && patch.active_session_id) {
    try {
      const k = `rs_tab_session:${patch.active_agent_id || state.activeAgentId || 'default'}`;
      sessionStorage.setItem(k, patch.active_session_id);
    } catch {}
  }
  state.savedState = {
    ...state.savedState,
    ...patch,
    last_sessions_by_agent: {
      ...(state.savedState.last_sessions_by_agent || {}),
      ...(patch.active_agent_id && patch.active_session_id ? { [patch.active_agent_id]: patch.active_session_id } : {}),
    },
  };
  apiPost('/api/state', patch).catch(() => {});
}

function scheduleRenderTimeline() {
  if (state.isReplaying || state.renderRaf != null) return;
  state.renderRaf = requestAnimationFrame(() => {
    state.renderRaf = null;
    renderTimeline();
  });
}

const $ = (id) => document.getElementById(id);
const authHeaders = () => token ? { 'Authorization': `Bearer ${token}` } : {};
const withToken = (url) => {
  if (!token) return url;
  return url + (url.includes('?') ? '&' : '?') + 'token=' + encodeURIComponent(token);
};

// Forward ?token= bearer auth on every HTMX partial request automatically.
document.body.addEventListener('htmx:configRequest', (ev) => {
  if (token) {
    ev.detail.headers['Authorization'] = `Bearer ${token}`;
  }
});

async function apiGet(path) {
  const res = await fetch(basePrefix + path, { headers: authHeaders() });
  if (!res.ok) throw new Error(`${res.status}`);
  return res.json();
}
async function apiPost(path, body) {
  const res = await fetch(basePrefix + path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`${res.status}`);
  const txt = await res.text();
  return txt ? JSON.parse(txt) : null;
}
function revokeAuthImageBlob(imgEl) {
  if (!imgEl) return;
  imgEl._rsBlobSeq = (imgEl._rsBlobSeq || 0) + 1;
  if (imgEl.dataset && imgEl.dataset.blobUrl) {
    try { URL.revokeObjectURL(imgEl.dataset.blobUrl); } catch {}
    delete imgEl.dataset.blobUrl;
    imgEl.removeAttribute('src');
  }
}

async function loadAuthImageInto(imgEl, path) {
  if (!imgEl) return;
  const seq = (imgEl._rsBlobSeq = (imgEl._rsBlobSeq || 0) + 1);
  try {
    const res = await fetch(basePrefix + path, { headers: authHeaders() });
    if (!res.ok || !imgEl.isConnected || imgEl._rsBlobSeq !== seq) return;
    const blob = await res.blob();
    if (!imgEl.isConnected || imgEl._rsBlobSeq !== seq) return;
    const objUrl = URL.createObjectURL(blob);
    if (imgEl.dataset.blobUrl) {
      try { URL.revokeObjectURL(imgEl.dataset.blobUrl); } catch {}
    }
    imgEl.dataset.blobUrl = objUrl;
    imgEl.src = objUrl;
  } catch {}
}

function wsUrlForAgent(agentId) {
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  const wsBase = (basePrefix === '/acp' || basePrefix.endsWith('/acp')) ? basePrefix : `${basePrefix}/acp`;
  const path = agentId ? `${wsBase}/${encodeURIComponent(agentId)}` : wsBase;
  return withToken(`${proto}//${window.location.host}${path}`);
}

function rejectPendingRpcs(reason) {
  for (const [, pending] of state.pendingRpc.entries()) {
    pending.reject(new Error(reason));
  }
  state.pendingRpc.clear();
}

function canonicalAgentBrand(agentId) {
  const raw = String(agentId || '').trim().toLowerCase();
  return ['qwen', 'claude', 'codex', 'gemini', 'opencode', 'goose'].find((b) => raw.includes(b)) || 'agy';
}

function applyAgentAccentTheme(agentId) {
  document.documentElement.setAttribute('data-agent', canonicalAgentBrand(agentId));
}

function rpcCall(method, params) {
  return new Promise((resolve, reject) => {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) return reject(new Error('Not connected'));
    const id = state.rpcId++;
    const sessionId = (params && typeof params === 'object' && params.sessionId) ? params.sessionId : null;
    state.pendingRpc.set(id, { resolve, reject, sessionId });
    state.ws.send(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
  });
}

function formatRpcErrorMessage(err) {
  if (!err || typeof err !== 'object') return String(err || 'RPC error');
  const d = (typeof err.data === 'string' ? err.data : (err.data && typeof err.data.details === 'string' ? err.data.details : '')).trim();
  const m = (err.message || '').trim();
  if (d && (!m || /^(internal error|server error|invalid params)$/i.test(m))) return d;
  return m || d || JSON.stringify(err);
}

function isConfigOptionAvailable(opt) {
  if (!opt || typeof opt !== 'object') return false;
  if (!opt._meta || typeof opt._meta !== 'object') return true;
  return !Object.values(opt._meta).some((v) => v && typeof v === 'object' && v.available === false);
}

function normalizeConfigOption(opt) {
  if (!isConfigOptionAvailable(opt)) return null;
  const id = opt.id || opt.configId;
  if (!id) return null;
  if (typeof opt.currentValue === 'boolean' && (!Array.isArray(opt.options) || !opt.options.length)) {
    return { ...opt, id, currentValue: String(opt.currentValue), options: [{ value: 'false', name: 'Off' }, { value: 'true', name: 'On' }] };
  }
  return opt.id ? opt : { ...opt, id };
}

function showTransientNotice(msg, ms = 3500) {
  const pill = $('rs-activity-pill');
  if (!pill || !msg) return;
  clearTimeout(pill._rsNoticeTimer);
  if (pill.dataset) pill.dataset.rsNotice = '1';
  pill.textContent = msg;
  pill.hidden = false;
  pill._rsNoticeTimer = setTimeout(() => {
    if (pill.dataset) delete pill.dataset.rsNotice;
    if (!state.isGenerating) {
      pill.hidden = true;
      pill.textContent = '';
    }
  }, ms);
}

function applyCurrentModeUpdate(modeId) {
  const clean = String(modeId || '').trim();
  if (!clean) return;
  const list = state.isReplaying && Array.isArray(state.replayConfigOptions) ? state.replayConfigOptions : state.configOptions;
  let changed = false;
  for (const o of list || []) {
    if (o && (o.id === 'mode' || o.category === 'mode')) { o.currentValue = clean; changed = true; }
  }
  if (changed && !state.isReplaying && typeof renderConfigOptions === 'function') renderConfigOptions();
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' }[c]));
}

const LUCIDE = {
  chevronRight: '<path d="m9 18 6-6-6-6"/>',
  chevronDown: '<path d="m6 9 6 6 6-6"/>',
  folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  folderOpen: '<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>',
  file: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
  chevronsUpDown: '<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>',
  chevronsDownUp: '<path d="m7 20 5-5 5 5"/><path d="m7 4 5 5 5-5"/>',
  panelRightOpen: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m10 15-3-3 3-3"/>',
  panelRightClose: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/>',
  checkCircle: '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>',
  alertCircle: '<circle cx="12" cy="12" r="10"/><line x1="12" x2="12" y1="8" y2="12"/><line x1="12" x2="12.01" y1="16" y2="16"/>',
  copy: '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
  check: '<path d="M20 6 9 17l-5-5"/>',
  x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
  pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
  archive: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>',
  archiveRestore: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h2"/><path d="M20 8v11a2 2 0 0 1-2 2h-2"/><path d="m9 15 3-3 3 3"/><path d="M12 12v9"/>',
  volume2: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>',
  volumeX: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>',
  mic: '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>',
  send: '<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/><path d="M6 12h16"/>',
  square: '<rect width="14" height="14" x="5" y="5" rx="2"/>',
  arrowDown: '<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>',
  arrowUp: '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
  circle: '<circle cx="12" cy="12" r="10"/>',
  minus: '<path d="M5 12h14"/>',
  gauge: '<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>',
  download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/>',
  info: '<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>',
  lightbulb: '<path d="M15 14c.2-1 .7-1.7 1.5-2.5 1-.9 1.5-2.2 1.5-3.5A6 6 0 0 0 6 8c0 1 .2 2.2 1.5 3.5.7.7 1.3 1.5 1.5 2.5"/><path d="M9 18h6"/><path d="M10 22h4"/>',
  alertTriangle: '<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
  flame: '<path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z"/>',
  zap: '<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>',
  pencil: '<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>',
  imageDown: '<path d="M10.3 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v10l-3.1-3.1a2 2 0 0 0-2.814.014L6 21"/><path d="m14 19 3 3v-5.5"/><path d="m17 22 3-3"/><circle cx="9" cy="9" r="2"/>',
  code: '<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>',
  image: '<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>',
  music: '<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>',
  film: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18"/><path d="M3 7.5h4"/><path d="M3 12h18"/><path d="M3 16.5h4"/><path d="M17 3v18"/><path d="M17 7.5h4"/><path d="M17 16.5h4"/>',
  history: '<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>',
  eye: '<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>',
  fileCode: '<path d="M10 12.5 8 15l2 2.5"/><path d="m14 12.5 2 2.5-2 2.5"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/>',
  messageSquarePlus: '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/><path d="M12 7v6"/><path d="M9 10h6"/>',
  externalLink: '<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>',
  minimize2: '<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" x2="21" y1="10" y2="3"/><line x1="3" x2="10" y1="21" y2="14"/>',
  bot: '<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>',
  keyRound: '<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>',
  helpCircle: '<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>',
  shieldCheck: '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>',
  logOut: '<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" x2="9" y1="12" y2="12"/>',
};
const CONCISE_MODE_SYSTEM_PROMPT = 'Keep responses concise, direct, and easy to skim or hear read aloud on mobile. Lead with the answer or action taken, avoid filler, and keep code snippets focused.';
function lucideSvg(name, size = 15) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="display:inline-block;vertical-align:middle;flex-shrink:0;">${LUCIDE[name] || ''}</svg>`;
}

function snapshotPendingInteractiveIds(sid) {
  const perms = (sid && state.pendingPermissions && state.pendingPermissions.get(sid)) || [];
  const elicits = (sid && state.pendingElicitations && state.pendingElicitations.get(sid)) || [];
  return {
    perms: new Set(perms.map((p) => p.requestId)),
    elicits: new Set(elicits.map((e) => e.requestId)),
  };
}

function unresolvedInteractiveKeys(items) {
  const keys = new Set();
  for (const it of (Array.isArray(items) ? items : [])) {
    if (!it || it.resolved) continue;
    if (it.type === 'permission' && it.requestId != null) keys.add(`p:${it.requestId}`);
    else if (it.type === 'elicitation' && it.requestId != null) keys.add(`e:${it.requestId}`);
    else if (it.type === 'auth_required') keys.add(`a:${it.id || ''}`);
  }
  return keys;
}

function hasDroppedUnresolvedInteractive(current, next) {
  const curKeys = unresolvedInteractiveKeys(current);
  if (!curKeys.size) return false;
  const nxtKeys = unresolvedInteractiveKeys(next);
  for (const k of curKeys) {
    if (!nxtKeys.has(k)) return true;
  }
  return false;
}

function filterResolvedInteractiveItems(items, sid) {
  if (!Array.isArray(items) || !items.length) return [];
  if (!sid) return items.slice();
  return items.filter((it) => !(it && !it.resolved && (
    (it.type === 'permission' && isInteractiveResolved(sid, 'p', it.requestId))
    || (it.type === 'elicitation' && (
      isInteractiveResolved(sid, 'e', it.requestId)
      || (it.elicitationId && isInteractiveResolved(sid, 'eid', it.elicitationId))
    ))
  )));
}

function filterPrunedInteractiveItems(items, pruned, sid = null) {
  let out = Array.isArray(items) ? items.slice() : [];
  if (pruned && (pruned.perms.size || pruned.elicits.size)) {
    out = out.filter((it) => !(it && !it.resolved && (
      (it.type === 'permission' && pruned.perms.has(it.requestId))
      || (it.type === 'elicitation' && pruned.elicits.has(it.requestId))
    )));
  }
  return sid ? filterResolvedInteractiveItems(out, sid) : out;
}

function markInteractiveItemsResolvedForSession(sid, matcher, resolvedLabel, onMatch = null) {
  const markList = (list) => {
    if (!Array.isArray(list)) return false;
    let changed = false;
    for (const it of list) {
      if (!it || it.resolved) continue;
      if (sid && it.sessionId && it.sessionId !== sid) continue;
      if (matcher(it)) {
        if (onMatch) onMatch(it);
        it.resolved = resolvedLabel;
        changed = true;
      }
    }
    return changed;
  };
  let changed = false;
  if (!sid || sid === state.sessionId) {
    const itemsChanged = markList(state.items);
    const replayChanged = Boolean(state.isReplaying && markList(state.replayBuffer));
    changed = itemsChanged || replayChanged;
  }
  const bg = sid && state.sessionCache && state.sessionCache.get(sid);
  if (bg) markList(bg.items);
  return changed;
}

function resumeWaitingActivityIfIdle(sid) {
  const targetSid = sid || state.sessionId;
  if (!targetSid) return;
  const hasPending = Boolean(
    (state.pendingPermissions && (state.pendingPermissions.get(targetSid) || []).length)
    || (state.pendingElicitations && (state.pendingElicitations.get(targetSid) || []).length),
  );
  if (hasPending) return;
  const active = state.activeTurns && state.activeTurns.get(targetSid);
  if (active && active.label === 'Waiting for input…' && typeof setSessionActiveTurn === 'function') {
    setSessionActiveTurn(targetSid, 'Working…', active.agent_id || state.activeAgentId);
  }
  if (targetSid === state.sessionId && state.activityLabel === 'Waiting for input…' && typeof setLiveActivity === 'function') {
    setLiveActivity('Working…');
  }
}

function markInteractiveResolved(sid, kind, id) {
  if (!sid || id == null || !state.resolvedInteractiveIds) return;
  const key = `${sid}:${kind}:${String(id)}`;
  state.resolvedInteractiveIds.delete(key);
  state.resolvedInteractiveIds.add(key);
  while (state.resolvedInteractiveIds.size > 512) {
    const oldest = state.resolvedInteractiveIds.values().next().value;
    state.resolvedInteractiveIds.delete(oldest);
  }
}

function isInteractiveResolved(sid, kind, id) {
  if (!sid || id == null || !state.resolvedInteractiveIds) return false;
  return state.resolvedInteractiveIds.has(`${sid}:${kind}:${String(id)}`);
}

function unmarkInteractiveResolved(sid, kind, id) {
  if (!sid || id == null || !state.resolvedInteractiveIds) return;
  state.resolvedInteractiveIds.delete(`${sid}:${kind}:${String(id)}`);
}

function cancelPendingInteractiveForSession(sid) {
  if (!sid) return false;
  let changed = false;
  const markList = (list) => {
    if (!Array.isArray(list)) return;
    for (const it of list) {
      if (!it || it.resolved) continue;
      if (it.type === 'permission' && (!it.sessionId || it.sessionId === sid)) {
        it.resolved = 'Cancelled';
        markInteractiveResolved(sid, 'p', it.requestId);
        changed = true;
      } else if (it.type === 'elicitation' && (!it.sessionId || it.sessionId === sid)) {
        it.resolved = 'Cancelled';
        markInteractiveResolved(sid, 'e', it.requestId);
        if (it.elicitationId) markInteractiveResolved(sid, 'eid', it.elicitationId);
        changed = true;
      }
    }
  };
  const perms = state.pendingPermissions && state.pendingPermissions.get(sid);
  if (Array.isArray(perms) && perms.length) {
    for (const p of perms) {
      if (p) markInteractiveResolved(sid, 'p', p.requestId);
    }
    state.pendingPermissions.delete(sid);
    changed = true;
  }
  const elicits = state.pendingElicitations && state.pendingElicitations.get(sid);
  if (Array.isArray(elicits) && elicits.length) {
    for (const e of elicits) {
      if (!e) continue;
      markInteractiveResolved(sid, 'e', e.requestId);
      if (e.elicitationId) markInteractiveResolved(sid, 'eid', e.elicitationId);
    }
    state.pendingElicitations.delete(sid);
    changed = true;
  }
  if (sid === state.sessionId) {
    markList(state.items);
    if (state.isReplaying) markList(state.replayBuffer);
  }
  const bg = state.sessionCache && state.sessionCache.get(sid);
  if (bg) markList(bg.items);
  if (typeof clearSessionNeedsInput === 'function') clearSessionNeedsInput(sid);
  if (changed && sid === state.sessionId) {
    state.wsLiveEventSeq = (state.wsLiveEventSeq || 0) + 1;
    if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
    if (typeof syncTabStatus === 'function') syncTabStatus();
    if (!state.isReplaying && typeof renderTimeline === 'function') renderTimeline();
  }
  return changed;
}
