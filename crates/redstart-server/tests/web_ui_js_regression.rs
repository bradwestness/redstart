use std::path::PathBuf;
use std::process::Command;

use redstart_server::web::render_web_ui;

fn js_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/js")
}

fn run_node_test(script: &str) {
    let dir = js_dir();
    let preamble = r"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const assert = require('assert');
const dir = process.env.RS_JS_DIR;
function loadMods(ctx, files) {
  for (const f of files) vm.runInContext(fs.readFileSync(path.join(dir, f), 'utf8'), ctx);
  return (expr) => vm.runInContext(expr, ctx);
}
function stubEl() {
  return {
    hidden: false, textContent: '', value: '', title: '', dataset: {}, style: {},
    classList: { toggle: () => {}, remove: () => {}, add: () => {}, contains: () => false },
    setAttribute: () => {}, removeAttribute: () => {}, querySelectorAll: () => [], addEventListener: () => {}, focus: () => {},
  };
}
";
    let full = format!("{preamble}\n{script}");
    let output = Command::new("node")
        .env("RS_JS_DIR", &dir)
        .arg("-e")
        .arg(full)
        .output()
        .expect("node must be available to run Web UI JS regression tests");
    assert!(
        output.status.success(),
        "Node regression test failed.\nSTDOUT:\n{}\nSTDERR:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn rendered_web_ui_includes_hx_sync_on_inspector_panels() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    assert!(
        html.contains(
            r#"id="rs-inspector-panel-changes" data-panel="changes" hx-sync="this:replace""#
        ),
        "changes panel should enforce hx-sync=this:replace"
    );
    assert!(
        html.contains(
            r#"id="rs-inspector-panel-history" data-panel="history" hx-sync="this:replace""#
        ),
        "history panel should enforce hx-sync=this:replace"
    );
    assert!(
        html.contains(r#"id="rs-inspector-panel-host" data-panel="host" hx-sync="this:replace""#),
        "host panel should enforce hx-sync=this:replace"
    );
}

#[test]
fn js_markdown_infinite_loop_and_svg_card_transition() {
    run_node_test(
        r#"
const ctx = vm.createContext({
  escapeHtml: (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' }[c])),
  lucideSvg: () => '<svg></svg>',
  safeEncodeURIComponent: encodeURIComponent,
  renderSvgCardHtml: (kind, src, closed) => `<div class="rs-code-card rs-svg-card" data-svg-kind="${kind}" data-svg-complete="${closed ? 1 : 0}"></div>`,
  patchSvgCardInPlace: () => true,
});
loadMods(ctx, ['markdown_extras.js', 'markdown.js']);

// EC-01: bare list prefixes must never hang renderMarkdown()
for (const sample of ['- ', '* ', '+ ', '1. ', '  - ', 'Intro\n- ', '1. \nNext']) {
  const out = vm.runInContext(`renderMarkdown(${JSON.stringify(sample)})`, ctx, { timeout: 500 });
  assert.strictEqual(typeof out, 'string');
  assert.ok(out.length > 0, `expected non-empty HTML for ${JSON.stringify(sample)}`);
}

// EC-02: transitioning rs-code-card -> rs-code-card.rs-svg-card must replace node & hydrate SVG
let hydrated = 0;
let replacedWith = null;
function makeEl(classes, html) {
  const set = new Set(classes);
  return {
    tagName: 'DIV',
    classList: { contains: (c) => set.has(c), add: (c) => set.add(c), remove: (c) => set.delete(c) },
    innerHTML: html,
    outerHTML: `<div class="${classes.join(' ')}">${html}</div>`,
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener: () => {},
    replaceWith: (n) => { replacedWith = n; },
  };
}
const curCode = makeEl(['rs-code-card'], '<pre><code>graph TD</code></pre>');
const nextSvg = makeEl(['rs-code-card', 'rs-svg-card'], '<div class="rs-svg-stage"></div>');
ctx.hydrateSvgCards = () => { hydrated += 1; };
ctx.document = {
  createElement: () => ({ set innerHTML(_) {}, content: { children: [nextSvg] } }),
};
const body = { children: [curCode], appendChild: () => {} };
ctx.patchMarkdownBlocksInPlace(body, '```mermaid\ngraph TD\nA-->B\n```', false, false);
assert.strictEqual(replacedWith, nextSvg, 'code card must be replaced with svg card');
assert.strictEqual(hydrated, 1, 'hydrated SVG card should run after replacement');
"#,
    );
}

const AUTH_AND_MEDIA_JS: &str = r"
(async () => {
  const createdUrls = [];
  const revokedUrls = [];
  let fetchUrls = [];
  const pagehideHandlers = [];
  let nextBlobId = 1;

  const ctx = vm.createContext({
    console,
    URL: {
      createObjectURL: () => { const u = `blob:test/${nextBlobId++}`; createdUrls.push(u); return u; },
      revokeObjectURL: (u) => { revokedUrls.push(u); },
    },
    URLSearchParams,
    document: {
      querySelector: () => ({ dataset: { basePrefix: '/acp/', defaultCwd: '/repo' } }),
      querySelectorAll: () => [],
      getElementById: () => null,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      createElement: () => stubEl(),
    },
    window: {
      location: { protocol: 'https:', host: 'box.ts.net', search: '?token=sec' },
      addEventListener: (ev, fn) => { if (ev === 'pagehide') pagehideHandlers.push(fn); },
    },
    fetch: async (url) => {
      fetchUrls.push(url);
      await new Promise((r) => setTimeout(r, 10));
      return { ok: true, blob: async () => ({ size: 12 * 1024 * 1024 }) };
    },
  });
  const evalIn = loadMods(ctx, ['state.js', 'tool_media.js']);

  // SEC-01: never double /acp in wsUrlForAgent
  assert.strictEqual(ctx.wsUrlForAgent('agy'), 'wss://box.ts.net/acp/agy?token=sec');
  assert.strictEqual(ctx.wsUrlForAgent(null), 'wss://box.ts.net/acp?token=sec');

  // mem-auth-image-objecturl-leak: detached img must not allocate ObjectURL
  const detachedImg = { isConnected: true, dataset: {}, removeAttribute: () => {} };
  const pDetached = ctx.loadAuthImageInto(detachedImg, '/workspace/raw?cwd=/repo&path=a.png');
  detachedImg.isConnected = false;
  await pDetached;
  assert.strictEqual(createdUrls.length, 0, 'detached img must not leak an ObjectURL');

  // SEC-02 / EC-03 / mem-tool-media-blob-cache-leak: basePrefix + concurrent dedupe + byte cap + pagehide
  fetchUrls = [];
  const [u1, u2] = await Promise.all([
    ctx.fetchToolMediaBlobUrl('/repo/a.png', [['/repo', 'a.png']]),
    ctx.fetchToolMediaBlobUrl('/repo/a.png', [['/repo', 'a.png']]),
  ]);
  assert.strictEqual(u1, u2, 'concurrent fetches must share one blob URL');
  assert.strictEqual(fetchUrls.length, 1, 'concurrent fetches must deduplicate network call');
  assert.ok(fetchUrls[0].startsWith('/acp/workspace/raw?'), `expected /acp prefix, got ${fetchUrls[0]}`);
  assert.strictEqual(createdUrls.length, 1);

  await ctx.fetchToolMediaBlobUrl('/repo/b.png', [['/repo', 'b.png']]);
  await ctx.fetchToolMediaBlobUrl('/repo/c.png', [['/repo', 'c.png']]);
  assert.ok(revokedUrls.includes(u1), 'oldest unused blob should be evicted under 32 MB budget');

  assert.ok(pagehideHandlers.length >= 1);
  pagehideHandlers.forEach((fn) => fn());
  assert.strictEqual(evalIn('toolMediaBlobCache.size'), 0);
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_auth_urls_blob_leaks_and_tool_media_cache() {
    run_node_test(AUTH_AND_MEDIA_JS);
}

const REPLAY_WS_AND_QUEUE_JS: &str = r"
(async () => {
  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams,
    WebSocket: { OPEN: 1, CLOSED: 3 },
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' } }),
      getElementById: () => stubEl(),
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
    },
    window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '?token=tok123' } },
  });
  const evalIn = loadMods(ctx, ['state.js', 'snapshot_merge.js', 'plan.js', 'queue.js', 'elicitation.js', 'ws_messages.js']);
  const state = evalIn('state');

  // WS-01: streaming overlap & pre-tool agent bubble dedupe
  const mergedText = ctx.appendLiveDeltaItems(
    [{ type: 'agent', thought: '', body: 'Hello world! How ' }],
    [{ type: 'agent', thought: '', body: '! How are you?', _chunks: ['! How ', 'are you?'] }],
  );
  assert.strictEqual(mergedText.length, 1);
  assert.strictEqual(mergedText[0].body, 'Hello world! How are you?');

  const mergedPreTool = ctx.appendLiveDeltaItems(
    [
      { type: 'agent', thought: '', body: 'Hello world! How ' },
      { type: 'tool', toolCallId: 't1', title: 'Read', status: 'completed', detail: '' },
    ],
    [
      { type: 'agent', thought: '', body: '! How ', _chunks: ['! How '] },
      { type: 'tool', toolCallId: 't1', title: 'Read', status: 'completed', detail: '' },
      { type: 'agent', thought: '', body: 'Done.' },
    ],
  );
  assert.strictEqual(mergedPreTool.length, 3);
  assert.strictEqual(mergedPreTool[0].body, 'Hello world! How ');
  assert.strictEqual(mergedPreTool[2].body, 'Done.');

  // WS-06: divider stays anchored & stale truncated snapshot is rejected
  const curItems = [
    { type: 'user', body: 'Q1' },
    { type: 'agent', thought: '', body: 'A1' },
    { type: 'divider', label: 'Context compacted' },
    { type: 'user', body: 'Q2' },
    { type: 'agent', thought: '', body: 'Long live streamed answer' },
  ];
  const eph = ctx.extractAnchoredEphemerals(curItems);
  const staleSnap = [
    { type: 'user', body: 'Q1' },
    { type: 'agent', thought: '', body: 'A1' },
    { type: 'user', body: 'Q2' },
    { type: 'agent', thought: '', body: 'Long' },
  ];
  const reinserted = ctx.reinsertAnchoredDividers(staleSnap, eph.dividers);
  assert.strictEqual(reinserted[2].type, 'divider', 'divider must remain anchored at index 2');
  assert.strictEqual(ctx.shouldApplySilentSnapshotItems(curItems, reinserted), false, 'truncated snapshot must be rejected');

  // WS-03: pending RPC for session A must not overwrite session B usage; broadcast for A must not finish B
  const appliedUsages = [];
  const finishedSessions = [];
  const realSyncActiveTurns = ctx.syncActiveTurns;
  ctx.applyUsageFromResult = (r) => appliedUsages.push(r);
  ctx.finishTurnForSession = (sid) => finishedSessions.push(sid);
  ctx.syncActiveTurns = () => {};
  ctx.refreshSessions = () => {};
  ctx.refreshInspector = () => {};
  state.sessionId = 'sess-B';
  state.pendingRpc.set(77, { resolve: () => {}, reject: () => {}, sessionId: 'sess-A' });
  ctx.handleWsMessage(JSON.stringify({ jsonrpc: '2.0', id: 77, result: { usage: { used: 999 } } }));
  assert.strictEqual(appliedUsages.length, 0, 'stale session-A RPC must not apply usage to session-B');

  state.activeTurns.clear();
  state.activeTurns.set('sess-A', { session_id: 'sess-A', label: 'Working…' });
  ctx.handleWsMessage(JSON.stringify({ jsonrpc: '2.0', id: 88, result: { stopReason: 'end_turn', usage: { used: 500 } } }));
  assert.strictEqual(appliedUsages.length, 0, 'unrelated broadcast must not overwrite idle session-B usage');
  assert.strictEqual(finishedSessions.length, 0, 'unrelated broadcast must not finish idle session-B');

  // WS-04 + timer-active-turns-poll-after-ws-close: stale poll discarded & closed ws stops polling
  let resolveSlowPoll;
  state.ws = { readyState: 1 };
  ctx.apiGet = () => new Promise((r) => { resolveSlowPoll = r; });
  ctx.renderSessions = () => {};
  ctx.setLiveActivity = () => {};
  ctx.updateAgentChipActivity = () => {};
  ctx.syncTabStatus = () => {};
  ctx.syncActiveTurns = realSyncActiveTurns;
  const pSlow = ctx.syncActiveTurns();
  ctx.setSessionActiveTurn('sess-B', 'Running…', 'agy');
  resolveSlowPoll([]);
  await pSlow;
  assert.ok(state.activeTurns.has('sess-B'), 'stale syncActiveTurns must not clobber newer active turn');
  state.ws.readyState = 3;
  ctx.scheduleActiveTurnsPoll();
  assert.strictEqual(state.activeTurnsTimer, null, 'closed WS must not schedule poll timer');

  // WS-05 + EC-04: editQueuedPrompt cancels pending item & awaits DELETE without ?token=
  const events = [];
  let resolvePost;
  state.sessionId = 'sess-B';
  ctx.renderPromptQueue = () => {};
  ctx.renderPendingAttachments = () => {};
  ctx.syncComposerActionButton = () => {};
  ctx.apiPost = () => new Promise((r) => { resolvePost = r; });
  ctx.fetch = async (url, opts) => {
    events.push({ type: opts.method, url });
    assert.ok(!url.includes('token='), `DELETE URL must not contain ?token=: ${url}`);
    return { ok: true, status: 200 };
  };
  ctx.apiGet = async (p) => { events.push({ type: 'GET', url: p }); return []; };
  const enqP = ctx.enqueuePrompt('sess-B', { text: 'Fix tests' });
  const pendingId = state.promptQueues.get('sess-B')[0].id;
  await ctx.editQueuedPrompt('sess-B', pendingId);
  resolvePost({ id: 'srv-42' });
  await enqP;
  assert.deepStrictEqual(events.map((e) => e.type), ['DELETE', 'GET'], 'DELETE must be awaited before GET /api/queue');

  state.promptQueues.set('sess-B', [{ id: 'pending-99', text: 'Second', _cancelled: false, _persisted: false }]);
  ctx.applyPushQueueUpdate('sess-B', [{ id: 'srv-1', text: 'First' }]);
  assert.strictEqual(state.promptQueues.get('sess-B').length, 2, 'push update must preserve pending local item');
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_replay_overlap_dividers_ws_races_and_queue() {
    run_node_test(REPLAY_WS_AND_QUEUE_JS);
}

const INTERACTIVE_INSPECTOR_VOICE_JS: &str = r"
(async () => {
  const notices = [];
  const mediaLoads = [];
  const winListeners = {};
  const bodyListeners = {};
  let wsConstructed = 0;
  let ttsCancelled = 0;
  let trackStopped = 0;
  let recorderStartArg = null;
  let lastRecorder = null;

  class MockWs {
    constructor() { wsConstructed += 1; this.readyState = 0; }
    close() { this.readyState = 3; }
    send() {}
  }
  MockWs.OPEN = 1;
  MockWs.CLOSED = 3;

  const panels = {};
  const inspectorBody = {
    querySelector: () => null,
    appendChild: (p) => { panels[p.id] = p; },
    addEventListener: (ev, fn) => { (bodyListeners[ev] = bodyListeners[ev] || []).push(fn); },
  };
  const makeNode = (tag) => ({
    ...stubEl(), tagName: tag.toUpperCase(), className: '', children: [], listeners: {}, open: false,
    appendChild(c) { this.children.push(c); return c; },
    querySelector(sel) {
      if (sel === ':scope > summary') return this.children.find((c) => c.tagName === 'SUMMARY') || null;
      if (sel === ':scope > .rs-tool-body') return this.children.find((c) => c.className === 'rs-tool-body') || null;
      if (sel === ':scope > .rs-tool-media-slot') return this.children.find((c) => c.className === 'rs-tool-media-slot') || null;
      return null;
    },
    remove() { this._removed = true; },
    addEventListener(ev, fn) { (this.listeners[ev] = this.listeners[ev] || []).push(fn); },
  });

  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams,
    WebSocket: MockWs,
    navigator: {
      language: 'en-US',
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [{ onended: null, stop: () => { trackStopped += 1; } }] }) },
    },
    MediaRecorder: class {
      constructor() { this.state = 'recording'; this.mimeType = 'audio/webm'; lastRecorder = this; }
      start(ms) { recorderStartArg = ms; }
      stop() { this.state = 'inactive'; if (this.onstop) this.onstop(); }
    },
    SpeechSynthesisUtterance: class {},
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/orig' }, classList: { remove: () => {} } }),
      getElementById: (id) => (id === 'rs-inspector-body' ? inspectorBody : (panels[id] || stubEl())),
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: makeNode,
    },
    window: {
      location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
      speechSynthesis: { getVoices: () => [], cancel: () => { ttsCancelled += 1; } },
      htmx: { trigger: () => {}, ajax: () => Promise.resolve() },
      addEventListener: (ev, fn) => { (winListeners[ev] = winListeners[ev] || []).push(fn); },
    },
    bindHostPanelEvents: () => {}, requestHostPanel: () => {}, syncHostLivePolling: () => {},
    saveCurrentDraft: () => {}, saveSessionCache: () => {}, renderPlanBar: () => {},
    updateJumpLatestBtn: () => {}, restoreDraft: () => {}, renderConfigOptions: () => {},
    renderTimeline: () => {}, refreshSessions: async () => {}, upsertLocalSession: () => {},
    normalizeSession: (s) => s, highlightLine: (s) => s, highlightDiffHtml: (s) => s,
    renderPendingAttachments: () => {}, renderSlashPopup: () => {}, syncComposerActionButton: () => {},
    Blob: class { constructor(parts) { this.size = parts.reduce((a, p) => a + p.size, 0); } },
    FileReader: class { readAsDataURL() {} },
  });
  const evalIn = loadMods(ctx, ['state.js', 'tool_groups.js', 'timeline.js', 'tool_media.js', 'tools.js', 'snapshot_merge.js', 'history.js', 'inspector.js', 'ws.js', 'voice.js']);
  const state = evalIn('state');
  const prefs = evalIn('prefs');
  const pttState = evalIn('pttState');

  // EC-05: ask_question signature & grouping react to live elicitation
  let liveElicit = null;
  ctx.getActivePendingElicitation = () => liveElicit;
  const qTool = { type: 'tool', toolCallId: 'q1', title: 'ask_question', status: 'in_progress', rawObj: { questions: [{ question: 'Pick?', options: ['A'] }] } };
  const [, sigBefore] = ctx.timelineItemKeyAndSig(qTool, 1, 0);
  assert.strictEqual(ctx.isUnansweredAskQuestionWebTool(qTool, 1, 0), true);
  liveElicit = { type: 'elicitation', requestId: 5, resolved: null };
  const [, sigAfter] = ctx.timelineItemKeyAndSig(qTool, 1, 0);
  assert.notStrictEqual(sigBefore, sigAfter);
  assert.strictEqual(ctx.isUnansweredAskQuestionWebTool(qTool, 1, 0), false);

  // EC-07: patchToolDetailsNode cleans .rs-tool-body and loads media when mediaTarget appears later
  ctx.loadToolMediaPreview = (_slot, target) => mediaLoads.push(target.fileName);
  const details = makeNode('details');
  ctx.patchToolDetailsNode(details, { toolCallId: 'img1', title: 'Read file', kind: 'read', status: 'in_progress', detail: '' }, 0, null, false, true);
  const initialBody = details.querySelector(':scope > .rs-tool-body');
  details.open = true;
  (details.listeners.toggle || []).forEach((fn) => fn());
  ctx.patchToolDetailsNode(details, { toolCallId: 'img1', title: 'Read shot.png', kind: 'read', status: 'completed', detail: 'Showing binary file of type image/png' }, 0, null, false, true);
  assert.strictEqual(initialBody._removed, true);
  assert.deepStrictEqual(mediaLoads, ['shot.png']);

  // EC-06: startNewSession keeps state.cwd intact on rpcCall rejection
  ctx.showTransientNotice = (m) => notices.push(m);
  state.cwd = '/orig';
  state.ws = { readyState: MockWs.OPEN };
  ctx.rpcCall = async () => { throw new Error('Directory does not exist'); };
  assert.strictEqual(await ctx.startNewSession('/bad/path'), null);
  assert.strictEqual(state.cwd, '/orig');
  assert.ok(notices.some((n) => n.includes('Directory does not exist')));

  // WS-07 / EC-08: stale /workspace/files ignored after cwd switch + historyPath cleared + htmx:beforeSwap rejects stale XHR
  let resolveSlowFiles;
  state.cwd = '/repo-a';
  state.historyPath = 'src/old.rs';
  ctx.apiGet = (u) => u.includes('repo-a') ? new Promise((r) => { resolveSlowFiles = r; }) : Promise.resolve({ files: ['b.rs'] });
  const pA = ctx.refreshInspector();
  state.cwd = '/repo-b';
  await ctx.refreshInspector();
  assert.strictEqual(state.historyPath, null);
  assert.deepStrictEqual(state.wsFiles, ['b.rs']);
  resolveSlowFiles({ files: ['stale-a.rs'] });
  await pA;
  assert.deepStrictEqual(state.wsFiles, ['b.rs']);

  let prevented = false;
  const swapEv = { detail: { target: { id: 'rs-inspector-panel-changes' }, xhr: { _rsPanelSeq: 1 }, shouldSwap: true }, preventDefault: () => { prevented = true; } };
  (bodyListeners['htmx:beforeSwap'] || []).forEach((fn) => fn(swapEv));
  assert.strictEqual(swapEv.detail.shouldSwap, false);
  assert.strictEqual(prevented, true);

  // WS-02 + WS-08: ensureSessionConnectedForSend awaits openSessionPromise & coalesces concurrent reconnects
  let resolveOpen;
  state.ws = { readyState: MockWs.OPEN, close: () => {} };
  state.sessionId = 's1';
  state.isReplaying = true;
  state.openSessionPromise = new Promise((r) => { resolveOpen = r; });
  const pWait = ctx.ensureSessionConnectedForSend();
  let settledEarly = false;
  pWait.then(() => { settledEarly = true; });
  await Promise.resolve();
  assert.strictEqual(settledEarly, false);
  state.isReplaying = false;
  resolveOpen();
  assert.strictEqual(await pWait, true);

  state.ws = { readyState: MockWs.CLOSED, close: () => {} };
  state.isReplaying = true;
  const r1 = ctx.ensureSessionConnectedForSend();
  const r2 = ctx.ensureSessionConnectedForSend();
  assert.strictEqual(wsConstructed, 1);
  assert.strictEqual(state.isReplaying, false);
  state.ws.onclose();
  assert.deepStrictEqual(await Promise.all([r1, r2]), [false, false]);

  // mem-voice-media-recorder-tts-cleanup: timeslice, onerror cleanup, pagehide teardown
  prefs.pttRawAudio = true;
  ctx.startPtt();
  await new Promise((r) => setTimeout(r, 10));
  assert.strictEqual(recorderStartArg, 1000);
  lastRecorder.onerror();
  assert.strictEqual(pttState.active, false);
  assert.ok(trackStopped >= 1);
  (winListeners.pagehide || []).forEach((fn) => fn());
  assert.ok(ttsCancelled >= 1);
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_ask_question_tool_media_upgrade_new_session_inspector_ws_and_voice() {
    run_node_test(INTERACTIVE_INSPECTOR_VOICE_JS);
}

const ROUND2_SESSION_AND_INTERACTIVE_JS: &str = r"
let __round2Done = false;
process.on('exit', (code) => { if (code === 0 && !__round2Done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, stubEl());
    return els.get(id);
  };
  let renderTimelineCalls = 0;
  let refreshInspectorCalls = 0;
  const sentFrames = [];
  const notices = [];
  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, URL,
    WebSocket: { OPEN: 1, CLOSED: 3 },
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' }, classList: { remove: () => {} } }),
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' } },
    pttState: { active: false },
    stopPtt: () => {},
    ttsStop: () => {},
    ttsFlush: () => {},
    updateTopbarCwd: () => {},
    setLiveActivity: (lbl) => { ctx.state.isGenerating = Boolean(lbl); },
    renderTimeline: () => { renderTimelineCalls += 1; },
    scheduleRenderTimeline: () => { renderTimelineCalls += 1; },
    refreshInspector: () => { refreshInspectorCalls += 1; },
    renderPendingAttachments: () => {},
    renderSlashPopup: () => {},
    syncComposerActionButton: () => {},
    syncTabStatus: () => {},
    clearSessionNeedsInput: () => {},
    notifyBrowserAttention: () => {},
    showTransientNotice: (m) => notices.push(m),
    applyPrefsUI: () => {},
    prefs: { busySendMode: 'queue' },
    promptInputEl: stubEl(),
    enqueuePrompt: () => {},
    drainPromptQueue: () => {},
  });
  const evalIn = loadMods(ctx, [
    'state.js', 'snapshot_merge.js', 'plan.js', 'sessions.js',
    'elicitation.js', 'phase3.js', 'history.js', 'ws.js',
  ]);
  const state = evalIn('state');
  ctx.state = state;
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.restoreDraft = () => {};
  ctx.saveCurrentDraft = () => {};
  ctx.saveSessionCache = () => {};
  ctx.updateAgentChipActivity = () => {};

  // WS2-01 / mem-replay-buffer-stuck-on-new-session-failure / EC2-01:
  // 1) Failed startNewSession() during in-flight selectSession() must NOT strand isReplaying/replayBuffer.
  let resolveOpen;
  state.ws = { readyState: 1, send: (f) => sentFrames.push(JSON.parse(f)), close: () => {} };
  ctx.apiPost = (path) => {
    if (path.includes('/open')) return new Promise((r) => { resolveOpen = r; });
    return Promise.resolve(null);
  };
  ctx.rpcCall = async () => { throw new Error('Bad cwd'); };
  const openP = ctx.selectSession({ sessionId: 'S1', cwd: '/repo', title: 'One' }, false);
  assert.strictEqual(state.isReplaying, true);
  assert.strictEqual(await ctx.startNewSession('/bad/dir'), null);
  resolveOpen({ items: [{ kind: 'user', body: 'hi' }] });
  await openP;
  assert.strictEqual(state.isReplaying, false, 'S1 open must still clear isReplaying');
  assert.strictEqual(state.replayBuffer, null, 'S1 open must clear replayBuffer');
  assert.strictEqual(state.items.length, 1);

  // 2) Failed startNewSession() with no session loaded clears Loading… shimmer/title.
  state.sessionId = null;
  state.isReplaying = true;
  getEl('rs-session-title').textContent = 'Loading…';
  renderTimelineCalls = 0;
  ctx.rpcCall = async () => ({});
  assert.strictEqual(await ctx.startNewSession('/repo'), null);
  assert.strictEqual(state.isReplaying, false);
  assert.notStrictEqual(getEl('rs-session-title').textContent, 'Loading…');
  assert.ok(renderTimelineCalls >= 1);

  // 3) Switching sessions during startNewSession()'s refreshSessions() must prevent clobbering.
  let resolveRefresh;
  ctx.rpcCall = async () => ({ sessionId: 'S-new' });
  ctx.apiGet = () => new Promise((r) => { resolveRefresh = r; });
  renderTimelineCalls = 0;
  refreshInspectorCalls = 0;
  const newP = ctx.startNewSession('/repo');
  await new Promise((r) => setTimeout(r, 0));
  state.loadSeq += 1; // simulate user switching to S2 while refreshSessions() is in flight
  resolveRefresh({ sessions: [] });
  assert.strictEqual(await newP, 'S-new');
  assert.strictEqual(renderTimelineCalls, 0, 'stale startNewSession must not renderTimeline over newer session');
  assert.strictEqual(refreshInspectorCalls, 0, 'stale startNewSession must not refreshInspector over newer session');

  // WS2-02: Stale /snapshot must NOT resurrect answered elicitation or permission cards.
  state.sessionId = 'S1';
  state.isReplaying = false;
  state.items = [];
  const elicitItem = ctx.parseElicitationRequestFrame({
    id: 99, method: 'elicitation/create',
    params: { sessionId: 'S1', mode: 'form', message: 'Pick one', elicitationId: 'el-99', requestedSchema: { properties: { x: { type: 'string' } } } },
  }, 'S1');
  ctx.trackPendingElicitation('S1', elicitItem);
  state.items.push(elicitItem);
  let resolveSnap;
  ctx.apiGet = () => new Promise((r) => { resolveSnap = r; });
  const snapP = ctx.refreshCurrentSessionSnapshotSilently();
  ctx.respondElicitation(elicitItem, 'accept', { x: 'ok' });
  assert.strictEqual(ctx.getActivePendingElicitation(), null);
  resolveSnap({
    items: [{ kind: 'user', body: 'hi' }],
    pending_elicitations: [{
      id: 99, method: 'elicitation/create',
      params: { sessionId: 'S1', mode: 'form', message: 'Pick one', elicitationId: 'el-99', requestedSchema: { properties: { x: { type: 'string' } } } },
    }],
    pending_permissions: [],
  });
  await snapP;
  assert.strictEqual(ctx.getActivePendingElicitation(), null, 'answered elicitation must stay resolved');
  assert.strictEqual(state.pendingElicitations.get('S1'), undefined);

  // Double-click respondPermission guard + stale snapshot suppression
  sentFrames.length = 0;
  const permItem = { type: 'permission', sessionId: 'S1', requestId: 77, title: 'Run tool', options: [{ optionId: 'allow', name: 'Allow' }], questions: [] };
  state.pendingPermissions.set('S1', [permItem]);
  ctx.respondPermission(permItem, permItem.options[0]);
  ctx.respondPermission(permItem, permItem.options[0]);
  assert.strictEqual(sentFrames.length, 1, 'respondPermission must ignore already-resolved item');
  ctx.hydratePendingInteractiveFromSnapshot('S1', {
    pending_permissions: [{ id: 77, params: { toolCall: { title: 'Run tool' }, options: [] } }],
    pending_elicitations: [],
  });
  assert.strictEqual(state.pendingPermissions.get('S1'), undefined, 'resolved permission must not be resurrected');

  // Cross-device _redstart_interactive_resolved + elicitation/complete suppression
  ctx.handleInteractiveResolvedUpdate('S1', { requestId: 88, kind: 'permission' });
  ctx.handleElicitationMessage({ method: 'elicitation/complete', params: { sessionId: 'S1', elicitationId: 'el-101' } });
  ctx.hydratePendingInteractiveFromSnapshot('S1', {
    pending_permissions: [{ id: 88, params: { toolCall: { title: 'Remote' }, options: [] } }],
    pending_elicitations: [{ id: 101, method: 'elicitation/create', params: { sessionId: 'S1', elicitationId: 'el-101', message: 'Done' } }],
  });
  assert.strictEqual(state.pendingPermissions.get('S1'), undefined);
  assert.strictEqual(state.pendingElicitations.get('S1'), undefined);
  if (state.activeTurnsTimer) { clearTimeout(state.activeTurnsTimer); state.activeTurnsTimer = null; }
  __round2Done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_round2_new_session_and_interactive_resurrection_fixes() {
    run_node_test(ROUND2_SESSION_AND_INTERACTIVE_JS);
}

const ROUND2_DISPATCH_ACTIVE_TURNS_AND_OVERLAP_JS: &str = r"
let __round2Done = false;
process.on('exit', (code) => { if (code === 0 && !__round2Done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, stubEl());
    return els.get(id);
  };
  const queued = [];
  const rpcs = [];
  const selectedSessions = [];
  let wsConstructed = 0;
  let wsClosed = 0;
  class MockWs {
    constructor() { wsConstructed += 1; this.readyState = 1; }
    close() { wsClosed += 1; this.readyState = 3; }
    send() {}
  }
  MockWs.OPEN = 1;
  MockWs.CLOSED = 3;

  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, performance,
    WebSocket: MockWs,
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' }, classList: { remove: () => {} } }),
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' }, matchMedia: () => ({ matches: false }), addEventListener: () => {} },
    pttState: { active: false },
    stopPtt: () => {},
    ttsStop: () => {},
    ttsFlush: () => {},
    updateTopbarCwd: () => {},
    setLiveActivity: (lbl) => { ctx.state.isGenerating = Boolean(lbl); },
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
    refreshInspector: () => {},
    syncComposerActionButton: () => {},
    syncTabStatus: () => {},
    applyPrefsUI: () => {},
    renderSlashPopup: () => {},
    prefs: { busySendMode: 'queue', enterToSend: true, browserNotifications: false, voiceReplies: false, ttsRate: 1.0 },
    promptInputEl: stubEl(),
    enqueuePrompt: (sid, payload) => queued.push({ sid, payload }),
    drainPromptQueue: () => {},
  });
  const evalIn = loadMods(ctx, [
    'state.js', 'snapshot_merge.js', 'plan.js', 'sessions.js',
    'history.js', 'ws.js', 'composer.js',
  ]);
  const state = evalIn('state');
  const prefs = evalIn('prefs');
  ctx.state = state;
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.restoreDraft = () => {};
  ctx.saveCurrentDraft = () => {};
  ctx.saveSessionCache = () => {};
  ctx.updateAgentChipActivity = () => {};
  ctx.renderPendingAttachments = () => {};

  // WS2-03a: overlapping openSessionPromise uses while-loop and does NOT tear down healthy WS
  let resolveOpen1;
  let resolveOpen2;
  const open1 = new Promise((r) => { resolveOpen1 = r; });
  const open2 = new Promise((r) => { resolveOpen2 = r; });
  state.ws = new MockWs();
  state.sessionId = 'S1';
  state.isReplaying = true;
  state.openSessionPromise = open1;
  wsClosed = 0;
  const waitP = ctx.ensureSessionConnectedForSend();
  state.openSessionPromise = open2;
  resolveOpen1();
  await Promise.resolve();
  assert.strictEqual(wsClosed, 0, 'healthy WS must not be closed while second open is in flight');
  state.isReplaying = false;
  state.openSessionPromise = null;
  resolveOpen2();
  assert.strictEqual(await waitP, true);
  assert.strictEqual(wsClosed, 0);

  // WS2-03b: rapid concurrent dispatchPrompt() while opening queues Prompt 2 (queue mode) or steers (interrupt mode)
  let resolveOpen3;
  state.isReplaying = true;
  state.isGenerating = false;
  state.activeTurns.clear();
  state.openSessionPromise = new Promise((r) => { resolveOpen3 = r; });
  const rpcResolvers = [];
  ctx.rpcCall = (method, params) => {
    rpcs.push({ method, params });
    return new Promise((r) => { rpcResolvers.push(r); });
  };
  ctx.apiPost = () => Promise.resolve(null);
  ctx.apiGet = () => Promise.resolve({ sessions: [] });
  prefs.busySendMode = 'queue';
  const p1 = ctx.dispatchPrompt({ text: 'First' });
  const p2 = ctx.dispatchPrompt({ text: 'Second' });
  state.isReplaying = false;
  state.openSessionPromise = null;
  resolveOpen3();
  await p2;
  assert.strictEqual(rpcs.length, 1, 'only First prompt should send raw session/prompt');
  assert.strictEqual(queued.length, 1, 'Second prompt must delegate to enqueuePrompt');
  assert.strictEqual(queued[0].payload.text, 'Second');

  // Interrupt mode steers when session became busy during await
  prefs.busySendMode = 'interrupt';
  state.isReplaying = true;
  let resolveOpen4;
  state.openSessionPromise = new Promise((r) => { resolveOpen4 = r; });
  const p3 = ctx.dispatchPrompt({ text: 'Steer me' });
  state.isReplaying = false;
  state.openSessionPromise = null;
  resolveOpen4();
  await new Promise((r) => setTimeout(r, 0));
  assert.strictEqual(rpcs.length, 2);
  assert.strictEqual(rpcs[1].params._meta.redstart.queueMode, 'steer');
  rpcResolvers.forEach((r) => r({ stopReason: 'end_turn' }));
  await p1;
  await p3;

  // WS2-03c: ensureSessionConnectedForSend() aborts instead of hijacking if user switched sessions mid-reconnect
  state.ws = { readyState: MockWs.CLOSED, close: () => {} };
  state.sessionId = 'S1';
  state.activeAgentId = 'agy';
  let resolveRefresh2;
  ctx.rpcCall = async () => ({ agentInfo: { name: 'ACP' } });
  ctx.refreshSessions = () => new Promise((r) => { resolveRefresh2 = r; });
  ctx.selectSession = async (m) => { selectedSessions.push(m.sessionId); };
  wsConstructed = 0;
  const reconP = ctx.ensureSessionConnectedForSend();
  assert.strictEqual(wsConstructed, 1);
  const newWs = state.ws;
  newWs.onopen();
  await new Promise((r) => setTimeout(r, 0));
  state.sessions = [{ sessionId: 'S1' }, { sessionId: 'S2' }];
  state.sessionId = 'S2'; // user switched to S2 while reconnect was awaiting refreshSessions()
  resolveRefresh2();
  assert.strictEqual(await reconP, false, 'reconnect must abort when session changed');
  assert.deepStrictEqual(selectedSessions, [], 'reconnect must not hijack back to S1');

  // WS2-04 / EC2-02: setSessionActiveTurn no-op must not bump activeTurnsSeq or reset timer;
  // parallel refreshSessions must not abort syncActiveTurns; stale silent snapshot must not resurrect turn.
  state.ws = new MockWs();
  state.sessionId = 'S1';
  state.activeTurns.clear();
  state.localPromptSessions.clear();
  ctx.setSessionActiveTurn('S1', 'Responding…', 'agy');
  const seqAfterFirst = state.activeTurnsSeq;
  const timerAfterFirst = state.activeTurnsTimer;
  assert.ok(timerAfterFirst != null, 'poll timer should be armed');
  let resolveTurns;
  ctx.apiGet = (u) => u.includes('/api/active-turns')
    ? new Promise((r) => { resolveTurns = r; })
    : Promise.resolve({ sessions: [], active_turns: [{ session_id: 'S1', label: 'Responding…', agent_id: 'agy' }] });
  const syncP = ctx.syncActiveTurns();
  ctx.setSessionActiveTurn('S1', 'Responding…', 'agy'); // identical streaming chunk update
  assert.strictEqual(state.activeTurnsSeq, seqAfterFirst + 1, 'unchanged setSessionActiveTurn must not bump activeTurnsSeq');
  assert.strictEqual(state.activeTurnsTimer, timerAfterFirst, 'unchanged setSessionActiveTurn must not reset poll timer');
  ctx.applySessionCatalog({ sessions: [], active_turns: [{ session_id: 'S2', label: 'BG…', agent_id: 'agy' }] }, 'agy', state.activeTurnsSeq);
  assert.strictEqual(state.activeTurnsSeq, seqAfterFirst + 1, 'applySessionCatalog must not bump activeTurnsSeq');
  resolveTurns([{ session_id: 'S1', label: 'Responding…', agent_id: 'agy' }, { session_id: 'S3', label: 'Fresh', agent_id: 'agy' }]);
  await syncP;
  assert.ok(state.activeTurns.has('S3'), 'syncActiveTurns must NOT be starved by streaming chunks or catalog refresh');
  await new Promise((r) => setTimeout(r, 0));

  // Stale silent snapshot must not resurrect finished turn, and fresh idle snapshot clears stale activeTurns entry
  let resolveStaleSnap;
  ctx.apiGet = () => new Promise((r) => { resolveStaleSnap = r; });
  const silentP = ctx.refreshCurrentSessionSnapshotSilently();
  ctx.clearSessionActiveTurn('S1');
  resolveStaleSnap({ items: [], active_turn: { label: 'Stale…', agent_id: 'agy' } });
  await silentP;
  assert.strictEqual(state.activeTurns.has('S1'), false, 'stale silent snapshot must not resurrect finished turn');

  ctx.setSessionActiveTurn('S1', 'Remote…', 'agy');
  ctx.apiGet = async () => ({ items: [], active_turn: null });
  await ctx.refreshCurrentSessionSnapshotSilently();
  assert.strictEqual(state.activeTurns.has('S1'), false, 'idle silent snapshot must clear activeTurns for S1');

  // Failed syncActiveTurns must re-arm poll timer when active turns exist
  ctx.setSessionActiveTurn('S1', 'Working…', 'agy');
  clearTimeout(state.activeTurnsTimer);
  state.activeTurnsTimer = null;
  ctx.apiGet = async () => { throw new Error('network'); };
  await ctx.syncActiveTurns();
  assert.ok(state.activeTurnsTimer != null, 'failed syncActiveTurns must re-arm poll timer');
  clearTimeout(state.activeTurnsTimer);
  state.activeTurnsTimer = null;

  // mem-merge-overlap-quadratic-and-corruption / EC2-03:
  assert.strictEqual(ctx.mergeStreamingTextOverlap('The book', 'keeper', ['keeper']), 'The bookkeeper');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('First paragraph.\n', '\nSecond paragraph.', ['\nSecond paragraph.']), 'First paragraph.\n\nSecond paragraph.');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('First paragraph.\n', '\nSecond paragraph.', ['\n', 'Second paragraph.']), 'First paragraph.\n\nSecond paragraph.');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('``', '`rust\n', ['`rust\n']), '```rust\n');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('100', '0', ['0']), '1000');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('100', '00', ['00']), '10000');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('abcd', 'bcde', ['bcde']), 'abcdbcde');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('abcd', 'bcde', ['bcd', 'e']), 'abcde');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('xxxxababa', 'abababy', ['aba', 'baby']), 'xxxxababababy');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('The book', 'keeper'), 'The bookkeeper');
  assert.strictEqual(ctx.mergeStreamingTextOverlap('Hello world! How ', '! How are you?'), 'Hello world! How are you?');

  const bigBase = 'x'.repeat(30000);
  const bigDelta = 'y'.repeat(15000);
  const t0 = performance.now();
  assert.strictEqual(ctx.mergeStreamingTextOverlap(bigBase, bigDelta, [bigDelta]).length, 45000);
  assert.strictEqual(ctx.mergeStreamingTextOverlap(bigBase, bigDelta).length, 45000);
  assert.ok(performance.now() - t0 < 200, 'mergeStreamingTextOverlap must run in O(N) without stalling');
  __round2Done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_round2_dispatch_active_turns_and_overlap_fixes() {
    run_node_test(ROUND2_DISPATCH_ACTIVE_TURNS_AND_OVERLAP_JS);
}

const ROUND3_INTERACTIVE_JS: &str = r"
let __round3Done = false;
process.on('exit', (code) => { if (code === 0 && !__round3Done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, stubEl());
    return els.get(id);
  };
  const sentFrames = [];
  const notices = [];
  const clearedNeedsInput = [];
  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, URL,
    WebSocket: { OPEN: 1, CLOSED: 3 },
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' }, classList: { remove: () => {} } }),
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' }, matchMedia: () => ({ matches: false }), addEventListener: () => {} },
    pttState: { active: false },
    stopPtt: () => {},
    ttsStop: () => {},
    ttsFlush: () => {},
    updateTopbarCwd: () => {},
    setLiveActivity: (lbl) => { ctx.state.isGenerating = Boolean(lbl); ctx.state.activityLabel = lbl || null; },
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
    refreshInspector: () => {},
    syncComposerActionButton: () => {},
    syncTabStatus: () => {},
    applyPrefsUI: () => {},
    renderSlashPopup: () => {},
    notifyBrowserAttention: () => {},
    clearSessionNeedsInput: (sid) => clearedNeedsInput.push(sid),
    isAskQuestionTitle: () => false,
    parseAskQuestionTool: () => null,
    prefs: { busySendMode: 'queue', enterToSend: true, browserNotifications: false, voiceReplies: false, ttsRate: 1.0 },
    promptInputEl: getEl('rs-prompt-input'),
    enqueuePrompt: () => {},
    drainPromptQueue: () => {},
  });
  const evalIn = loadMods(ctx, [
    'state.js', 'snapshot_merge.js', 'plan.js', 'sessions.js',
    'elicitation.js', 'phase3.js', 'timeline.js', 'history.js',
    'ws_messages.js', 'composer.js',
  ]);
  const state = evalIn('state');
  ctx.state = state;
  ctx.setLiveActivity = (lbl) => { state.isGenerating = Boolean(lbl); state.activityLabel = lbl || null; };
  ctx.renderTimeline = () => {};
  ctx.scheduleRenderTimeline = () => {};
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.restoreDraft = () => {};
  ctx.saveCurrentDraft = () => {};
  ctx.saveSessionCache = () => {};
  ctx.updateAgentChipActivity = () => {};
  ctx.renderPendingAttachments = () => {};
  ctx.showTransientNotice = (msg) => notices.push(msg);

  state.ws = { readyState: 1, send: (raw) => sentFrames.push(JSON.parse(raw)) };
  state.sessionId = 'S1';
  state.activeAgentId = 'agy';

  // WS3-01: Reused JSON-RPC ID 1 after child restart must not be dropped or pruned
  ctx.handleElicitationMessage({
    id: 1, method: 'elicitation/create',
    params: { sessionId: 'S1', mode: 'form', message: 'First question', elicitationId: 'eid-1', requestedSchema: { properties: { ans: { type: 'string' } }, required: ['ans'] } },
  });
  assert.strictEqual(state.items.length, 1);
  assert.strictEqual(ctx.respondElicitation(state.items[0], 'accept', { ans: 'v1' }), true);
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'e', 1), true);
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'eid', 'eid-1'), true);

  // New live elicitation arrives with reused id: 1
  ctx.handleElicitationMessage({
    id: 1, method: 'elicitation/create',
    params: { sessionId: 'S1', mode: 'form', message: 'Second question', elicitationId: 'eid-2', requestedSchema: { properties: { ans: { type: 'string' } }, required: ['ans'] } },
  });
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'e', 1), false, 'live elicitation/create must unmark resolved id');
  assert.strictEqual(state.items.filter((i) => i.type === 'elicitation').length, 2, 'new live elicitation with reused id must be pushed');
  assert.strictEqual(state.items[1].resolved, null);
  const [k0] = ctx.timelineItemKeyAndSig(state.items[0], 0, -1);
  const [k1] = ctx.timelineItemKeyAndSig(state.items[1], 1, -1);
  assert.notStrictEqual(k0, k1, 'resolved and new unresolved cards with same requestId must have distinct timeline keys');

  // Snapshot hydration must preserve the newly live reused-id elicitation
  const prunedE = ctx.hydratePendingInteractiveFromSnapshot('S1', {
    pending_elicitations: [{
      id: 1, method: 'elicitation/create',
      params: { sessionId: 'S1', mode: 'form', message: 'Second question', elicitationId: 'eid-2', requestedSchema: { properties: { ans: { type: 'string' } }, required: ['ans'] } },
    }],
    pending_permissions: [],
  }, ctx.snapshotPendingInteractiveIds('S1'));
  assert.strictEqual(prunedE.elicits.size, 0, 'reused live elicitation id must not be pruned by snapshot');
  assert.strictEqual((state.pendingElicitations.get('S1') || []).length, 1);

  // Same for session/request_permission with reused id: 1
  ctx.handleWsMessage(JSON.stringify({
    id: 1, method: 'session/request_permission',
    params: { sessionId: 'S1', toolCall: { title: 'Run cmd 1' }, options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }] },
  }));
  const perm1 = state.items.find((i) => i.type === 'permission' && !i.resolved);
  assert.ok(perm1);
  assert.strictEqual(ctx.respondPermission(perm1, perm1.options[0]), true);
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'p', 1), true);
  ctx.handleWsMessage(JSON.stringify({
    id: 1, method: 'session/request_permission',
    params: { sessionId: 'S1', toolCall: { title: 'Run cmd 2' }, options: [{ optionId: 'allow', name: 'Allow', kind: 'allow_once' }] },
  }));
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'p', 1), false, 'live session/request_permission must unmark resolved id');
  assert.strictEqual(state.items.filter((i) => i.type === 'permission').length, 2);
  const prunedP = ctx.hydratePendingInteractiveFromSnapshot('S1', {
    pending_permissions: [{ id: 1, params: { toolCall: { title: 'Run cmd 2' }, options: [] } }],
    pending_elicitations: [],
  }, ctx.snapshotPendingInteractiveIds('S1'));
  assert.strictEqual(prunedP.perms.size, 0, 'reused live permission id must not be pruned');
  // appendLiveDeltaItems must not swallow unresolved reused-id item behind resolved one
  const mergedReused = ctx.appendLiveDeltaItems(
    [{ type: 'permission', requestId: 1, resolved: 'Allow' }, { type: 'elicitation', requestId: 1, resolved: 'Submitted' }],
    [{ type: 'permission', requestId: 1, resolved: null }, { type: 'elicitation', requestId: 1, resolved: null }],
  );
  assert.strictEqual(mergedReused.length, 4, 'appendLiveDeltaItems must keep new unresolved items sharing reused requestIds');

  // EC3-03: snapshot-vs-WS race must not push duplicate permission cards into state.items
  state.items = [];
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  state.resolvedInteractiveIds.clear();
  ctx.hydratePendingInteractiveFromSnapshot('S1', {
    pending_permissions: [{ id: 42, params: { toolCall: { title: 'Approve 42' }, options: [{ optionId: 'allow', name: 'Allow' }] } }],
    pending_elicitations: [],
  });
  state.items = ctx.attachPendingPermissions(state.items, 'S1');
  assert.strictEqual(state.items.length, 1);
  ctx.handleWsMessage(JSON.stringify({
    id: 42, method: 'session/request_permission',
    params: { sessionId: 'S1', toolCall: { title: 'Approve 42' }, options: [{ optionId: 'allow', name: 'Allow' }] },
  }));
  assert.strictEqual(state.items.filter((i) => i.type === 'permission' && i.requestId === 42).length, 1, 'WS broadcast after snapshot hydration must not duplicate permission card');

  // WS3-02: Clicking #rs-stop-btn cancels pending elicitations/permissions so next composer prompt is not wedged
  state.items = [];
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  state.resolvedInteractiveIds.clear();
  clearedNeedsInput.length = 0;
  sentFrames.length = 0;
  ctx.handleElicitationMessage({
    id: 55, method: 'elicitation/create',
    params: { sessionId: 'S1', mode: 'form', message: 'Need input', elicitationId: 'eid-55', requestedSchema: { properties: { choice: { type: 'string' } }, required: ['choice'] } },
  });
  assert.ok(ctx.getActivePendingElicitation(), 'elicitation should be active before Stop');
  getEl('rs-stop-btn').onclick();
  assert.ok(sentFrames.some((f) => f.method === 'session/cancel' && f.params.sessionId === 'S1'));
  assert.strictEqual(state.items[0].resolved, 'Cancelled', 'Stop must mark open elicitation Cancelled');
  assert.strictEqual(state.pendingElicitations.get('S1'), undefined, 'Stop must clear pendingElicitations');
  assert.ok(clearedNeedsInput.includes('S1'), 'Stop must clear needsInput state');
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'e', 55), true, 'Stop must record cancelled id as resolved');
  assert.strictEqual(ctx.trySubmitPendingElicitationFromComposer('brand new prompt', [], []), null, 'next composer submit must NOT be blocked or swallowed after Stop');

  // WS3-03 / EC3-02: Disconnected WS must not drop composer elicitation/permission reply or wipe draft
  state.items = [];
  state.pendingPermissions.clear();
  state.pendingElicitations.clear();
  state.resolvedInteractiveIds.clear();
  notices.length = 0;
  sentFrames.length = 0;
  ctx.handleElicitationMessage({
    id: 70, method: 'elicitation/create',
    params: { sessionId: 'S1', mode: 'form', message: 'Answer me', requestedSchema: { properties: { note: { type: 'string' } }, required: ['note'] } },
  });
  state.ws.readyState = 3; // CLOSED
  const input = getEl('rs-prompt-input');
  input.value = 'my important answer';
  state.drafts.set('S1', { text: 'my important answer', images: [], files: [] });
  await getEl('rs-composer-form').onsubmit({ preventDefault: () => {} });
  assert.strictEqual(input.value, 'my important answer', 'disconnected submit must preserve composer input');
  assert.ok(state.drafts.has('S1'), 'disconnected submit must preserve session draft');
  assert.strictEqual(state.items[0].resolved, null, 'disconnected submit must not resolve elicitation card');
  assert.strictEqual(sentFrames.length, 0, 'no frame sent while WS closed');
  assert.ok(notices.some((n) => n.toLowerCase().includes('disconnected')), 'disconnected submit must show notice');

  // Same for permission-with-questions while disconnected
  state.items = [];
  state.pendingElicitations.clear();
  state.ws.readyState = 1;
  ctx.handleWsMessage(JSON.stringify({
    id: 71, method: 'session/request_permission',
    params: { sessionId: 'S1', toolCall: { title: 'Ask', rawInput: { questions: [{ question: 'Pick?', options: [{ label: 'Yes' }] }] } }, options: [{ optionId: 'allow', name: 'Submit', kind: 'allow_once' }] },
  }));
  state.ws.readyState = 3;
  input.value = 'Yes';
  assert.strictEqual(ctx.trySubmitPendingElicitationFromComposer('Yes', [], []), 'blocked');
  assert.ok(!state.items[0].resolved);
  state.ws.readyState = 1;
  assert.strictEqual(ctx.trySubmitPendingElicitationFromComposer('Yes', [], []), 'submitted');
  assert.strictEqual(state.items[0].resolved, 'Yes');

  if (state.activeTurnsTimer) { clearTimeout(state.activeTurnsTimer); state.activeTurnsTimer = null; }
  __round3Done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_round3_interactive_reused_id_cancel_and_offline_fixes() {
    run_node_test(ROUND3_INTERACTIVE_JS);
}

const ROUND3_SESSION_CATALOG_AND_TTS_JS: &str = r"
let __round3Done = false;
process.on('exit', (code) => { if (code === 0 && !__round3Done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, stubEl());
    return els.get(id);
  };
  const spoken = [];
  const drained = [];
  let silentRefreshCalls = 0;
  let syncTurnsCalls = 0;

  function MockUtterance(text) { this.text = text; }
  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, performance,
    WebSocket: { OPEN: 1, CLOSED: 3 },
    SpeechSynthesisUtterance: MockUtterance,
    navigator: { language: 'en-US' },
    localStorage: { getItem: (k) => (k === 'rs_pref_voice_replies' ? '1' : null), setItem: () => {} },
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' }, classList: { remove: () => {} } }),
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: {
      location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
      speechSynthesis: { speak: (u) => spoken.push(u.text), cancel: () => {}, getVoices: () => [] },
      addEventListener: () => {},
    },
    updateTopbarCwd: () => {},
    setLiveActivity: (lbl) => { ctx.state.isGenerating = Boolean(lbl); ctx.state.activityLabel = lbl || null; },
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
    refreshInspector: () => {},
    syncComposerActionButton: () => {},
    syncTabStatus: () => {},
    renderSlashPopup: () => {},
    drainPromptQueue: (sid) => drained.push(sid),
  });
  const evalIn = loadMods(ctx, [
    'state.js', 'snapshot_merge.js', 'plan.js', 'sessions.js',
    'voice.js', 'history.js',
  ]);
  const state = evalIn('state');
  const ttsState = evalIn('ttsState');
  ctx.state = state;
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.restoreDraft = () => {};
  ctx.saveCurrentDraft = () => {};
  ctx.saveSessionCache = () => {};
  ctx.updateAgentChipActivity = () => {};
  ctx.renderPendingAttachments = () => {};
  ctx.refreshSessions = async () => {};
  ctx.syncActiveTurns = () => { syncTurnsCalls += 1; };

  state.ws = { readyState: 1, send: () => {} };
  state.activeAgentId = 'agy';

  // WS3-04 Race 1: selectSession() must NOT resurrect turn that finished mid-/open
  ctx.setSessionActiveTurn('S2', 'Working…', 'agy');
  let resolveOpen1;
  ctx.apiPost = (p) => p.includes('/open') ? new Promise((r) => { resolveOpen1 = r; }) : Promise.resolve(null);
  const selP1 = ctx.selectSession({ sessionId: 'S2', cwd: '/repo', title: 'S2' }, false);
  assert.strictEqual(state.isGenerating, true);
  ctx.finishTurnForSession('S2', 'end_turn');
  assert.strictEqual(state.activeTurns.has('S2'), false);
  assert.strictEqual(state.isGenerating, false);
  resolveOpen1({ items: [], active_turn: { label: 'Working…', agent_id: 'agy' } });
  await selP1;
  assert.strictEqual(state.activeTurns.has('S2'), false, 'stale /open active_turn must not resurrect finished turn');
  assert.strictEqual(state.isGenerating, false, 'isGenerating must stay false after turn finished mid-open');

  // WS3-04 Race 2: selectSession() must clear stale activeTurns when /open returns active_turn: null
  ctx.setSessionActiveTurn('S3', 'Stale…', 'agy');
  ctx.apiPost = async (p) => p.includes('/open') ? { items: [], active_turn: null } : null;
  await ctx.selectSession({ sessionId: 'S3', cwd: '/repo', title: 'S3' }, false);
  assert.strictEqual(state.activeTurns.has('S3'), false, 'authoritative idle /open must clear stale activeTurns');
  assert.strictEqual(state.isGenerating, false, 'authoritative idle /open must clear isGenerating');

  // EC3-01: applySessionCatalog() clearing finished active turn must clear isGenerating, refresh snapshot, drain queue, stop poll
  state.sessionId = 'S4';
  state.isReplaying = false;
  state.localPromptSessions.clear();
  ctx.setSessionActiveTurn('S4', 'Remote working…', 'agy');
  ctx.setLiveActivity('Remote working…');
  assert.ok(state.activeTurnsTimer != null, 'poll timer should be armed for active remote turn');
  const origSilent = ctx.refreshCurrentSessionSnapshotSilently;
  ctx.refreshCurrentSessionSnapshotSilently = () => { silentRefreshCalls += 1; };
  ctx.applySessionCatalog({ sessions: [{ session_id: 'S4' }], active_turns: [] }, 'agy', state.activeTurnsSeq);
  assert.strictEqual(state.activeTurns.has('S4'), false);
  assert.strictEqual(state.isGenerating, false, 'applySessionCatalog must clear isGenerating when current remote turn ends');
  assert.strictEqual(state.activeTurnsTimer, null, 'poll timer must stop once idle');
  assert.strictEqual(silentRefreshCalls, 1, 'applySessionCatalog should refresh snapshot when remote turn finishes');
  assert.deepStrictEqual(drained, ['S4'], 'applySessionCatalog should drain queued prompts when remote turn finishes');
  ctx.refreshCurrentSessionSnapshotSilently = origSilent;

  // EC3-01 safety net: scheduleActiveTurnsPoll polls when state.isGenerating is orphaned true
  state.activeTurns.clear();
  state.localPromptSessions.clear();
  state.isGenerating = true;
  ctx.scheduleActiveTurnsPoll();
  assert.ok(state.activeTurnsTimer != null, 'scheduleActiveTurnsPoll must poll while isGenerating is true');
  state.isGenerating = false;
  ctx.scheduleActiveTurnsPoll();
  assert.strictEqual(state.activeTurnsTimer, null);

  // mem-tts-feed-delta-cubic-regex-and-unbounded-buffer: linear time & bounded buffer on unpunctuated table
  spoken.length = 0;
  ttsState.buffer = '';
  ttsState.inCodeFence = false;
  ttsState.fenceCarry = '';
  const t0 = performance.now();
  let maxBufLen = 0;
  for (let i = 0; i < 500; i += 1) {
    ctx.ttsFeedDelta(`| row_${i} | val_${i} | status_ok_item |\n`);
    if (ttsState.buffer.length > maxBufLen) maxBufLen = ttsState.buffer.length;
  }
  const elapsedMs = performance.now() - t0;
  assert.ok(elapsedMs < 300, `ttsFeedDelta must run in linear time, took ${elapsedMs.toFixed(1)}ms`);
  assert.ok(maxBufLen <= 8192, `ttsState.buffer must stay bounded <= 8192, saw ${maxBufLen}`);
  assert.ok(spoken.length >= 1, 'oversized unpunctuated buffer should flush spoken chunks cleanly');

  // Verify normal sentence splitting still works accurately
  spoken.length = 0;
  ttsState.buffer = '';
  ctx.ttsFeedDelta('Hello world. How are you? ');
  ctx.ttsFeedDelta('A. Short prefix kept. ');
  assert.deepStrictEqual(spoken, ['Hello world.', 'How are you?', 'A. Short prefix kept.']);

  if (state.activeTurnsTimer) { clearTimeout(state.activeTurnsTimer); state.activeTurnsTimer = null; }
  __round3Done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_round3_select_session_catalog_and_tts_fixes() {
    run_node_test(ROUND3_SESSION_CATALOG_AND_TTS_JS);
}

const ROUND4_INTERACTIVE_AND_BUSY_JS: &str = r"
(async () => {
  const els = new Map();
  const makePill = () => ({
    hidden: true, textContent: '', innerHTML: '', dataset: {}, style: {},
    classList: { toggle: () => {}, remove: () => {}, add: () => {}, contains: () => false },
    setAttribute: () => {}, removeAttribute: () => {}, addEventListener: () => {},
    querySelector: () => null, querySelectorAll: () => [],
  });
  const getEl = (id) => {
    if (!els.has(id)) {
      const el = id === 'rs-activity-pill' ? makePill() : stubEl();
      el.querySelector = () => null;
      els.set(id, el);
    }
    return els.get(id);
  };
  const sentFrames = [];
  const drained = [];
  let syncActiveTurnsCalls = 0;
  let startedNewCwd = null;

  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URL, URLSearchParams,
    WebSocket: { OPEN: 1, CLOSED: 3 },
    document: {
      hidden: false,
      title: 'Redstart',
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' }, classList: { remove: () => {}, toggle: () => {} } }),
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: {
      location: { protocol: 'http:', host: '127.0.0.1:9123', search: '' },
      matchMedia: () => ({ matches: false }),
      addEventListener: () => {},
    },
    prefs: { busySendMode: 'queue', enterToSend: true, browserNotifications: false, voiceReplies: false, ttsRate: 1.0 },
    pttState: { active: false },
    stopPtt: () => {},
    promptInputEl: stubEl(),
    applyPrefsUI: () => {},
    updateTopbarCwd: () => {},
    renderSlashPopup: () => {},
    syncComposerActionButton: () => {},
    refreshInspector: () => {},
    ttsFlush: () => {},
    ttsStop: () => {},
    drainPromptQueue: (sid) => drained.push(sid),
    notifyTurnReady: () => {},
    ensureSessionConnectedForSend: async () => true,
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
  });
  const evalIn = loadMods(ctx, [
    'state.js', 'snapshot_merge.js', 'tab_status.js', 'timeline.js',
    'plan.js', 'sessions.js', 'elicitation.js', 'phase3.js', 'history.js',
    'commands.js', 'composer.js',
  ]);
  const state = evalIn('state');
  const tabStatusState = evalIn('tabStatusState');
  ctx.state = state;
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.renderPendingAttachments = () => {};
  ctx.refreshSessions = async () => {};
  ctx.renderTimeline = () => {};
  ctx.scheduleRenderTimeline = () => {};
  ctx.syncActiveTurns = () => { syncActiveTurnsCalls += 1; };
  ctx.startNewSession = async (cwd) => { startedNewCwd = cwd; return 'NEW'; };
  ctx.updateMeta = async () => {};

  state.ws = { readyState: 1, send: (raw) => sentFrames.push(JSON.parse(raw)) };
  state.activeAgentId = 'agy';
  state.cwd = '/repo';

  // --- WS4-01a: local dispatchPrompt ending (remote cancel/error) clears dead elicitation & unblocks composer ---
  state.sessionId = 'A';
  state.items = [];
  let resolvePrompt;
  ctx.rpcCall = (method) => {
    if (method === 'session/prompt') return new Promise((r) => { resolvePrompt = r; });
    return Promise.resolve({});
  };
  const promptPromise = ctx.dispatchPrompt({ text: 'Run task' });
  await new Promise((r) => setImmediate(r));
  ctx.handleElicitationMessage({
    method: 'elicitation/create',
    id: 41,
    params: { sessionId: 'A', elicitationId: 'el-41', message: 'Pick option', mode: 'form', requestedSchema: { type: 'object', properties: { opt: { type: 'string' } }, required: ['opt'] } },
  });
  assert.ok(ctx.getActivePendingElicitation(), 'elicitation should block composer while active');
  assert.strictEqual(ctx.computeTabStatus().status, 'attention');
  // Server emits turn_finished while localPromptSessions still owns A (early return in finishTurnForSession)
  ctx.finishTurnForSession('A', 'cancelled');
  // RPC completes with cancelled
  resolvePrompt({ stopReason: 'cancelled' });
  await promptPromise;
  assert.strictEqual(state.pendingElicitations.has('A'), false, 'dispatchPrompt finally must clear pendingElicitations');
  assert.strictEqual(ctx.getActivePendingElicitation(), null, 'dead elicitation must not hijack composer after turn ends');
  assert.strictEqual(state.items.find((i) => i.type === 'elicitation').resolved, 'Cancelled');
  assert.strictEqual(ctx.computeTabStatus().status, 'idle', 'tab status must leave attention state');

  // --- WS4-01b: finishTurnForSession clears background session pending interactive & cache ---
  state.sessionId = 'A';
  const bgPerm = { type: 'permission', sessionId: 'B', requestId: 52, title: 'Run?', options: [] };
  const bgElicit = { type: 'elicitation', sessionId: 'B', requestId: 53, elicitationId: 'el-53', message: 'Need input', mode: 'form', fields: [], resolved: null };
  state.pendingPermissions.set('B', [bgPerm]);
  state.pendingElicitations.set('B', [bgElicit]);
  state.sessionCache.set('B', { items: [{ ...bgPerm }, { ...bgElicit }], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  tabStatusState.needsInputSessions.add('B');
  ctx.setSessionActiveTurn('B', 'Waiting for input…', 'agy');
  ctx.finishTurnForSession('B', 'cancelled');
  assert.strictEqual(state.pendingPermissions.has('B'), false, 'bg finishTurnForSession must clear pendingPermissions');
  assert.strictEqual(state.pendingElicitations.has('B'), false, 'bg finishTurnForSession must clear pendingElicitations');
  assert.strictEqual(ctx.hasPendingInputForSession('B'), false, 'bg needsInputSessions must be cleared');
  assert.strictEqual(state.sessionCache.get('B').items[0].resolved, 'Cancelled');
  assert.strictEqual(state.sessionCache.get('B').items[1].resolved, 'Cancelled');

  // --- WS4-01c: /clear cancels pending interactive cards and active turns for oldSid ---
  sentFrames.length = 0;
  state.sessionId = 'C';
  state.items = [{ type: 'user', body: 'hi' }];
  ctx.handleElicitationMessage({
    method: 'elicitation/create',
    id: 61,
    params: { sessionId: 'C', elicitationId: 'el-61', message: 'Wait?', mode: 'form', requestedSchema: { type: 'object', properties: { x: { type: 'string' } } } },
  });
  await ctx.executeLocalSlashCommand('/clear');
  assert.ok(sentFrames.some((f) => f.method === 'session/cancel' && f.params.sessionId === 'C'), '/clear must send session/cancel');
  assert.strictEqual(state.pendingElicitations.has('C'), false, '/clear must clear pendingElicitations');
  assert.strictEqual(state.activeTurns.has('C'), false, '/clear must clear activeTurns');
  assert.strictEqual(ctx.hasPendingInputForSession('C'), false, '/clear must clear needsInputSessions');
  assert.strictEqual(startedNewCwd, '/repo');

  // --- WS4-02a: replay resolution marks BOTH state.items and replayBuffer, scopes by sessionId, clears Waiting for input ---
  state.resolvedInteractiveIds.clear();
  state.pendingElicitations.clear();
  state.pendingPermissions.clear();
  state.sessionCache.clear();
  const cachedElicit = { type: 'elicitation', sessionId: 'S1', requestId: 7, elicitationId: 'el-7', message: 'Q?', mode: 'form', fields: [], resolved: null };
  state.sessionCache.set('S1', { items: [cachedElicit], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.sessionCache.set('S2', { items: [{ type: 'elicitation', sessionId: 'S2', requestId: 7, elicitationId: 'el-7', message: 'Other Q?', mode: 'form', fields: [], resolved: null }], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.pendingElicitations.set('S1', [{ ...cachedElicit }]);
  state.pendingElicitations.set('S2', [{ type: 'elicitation', sessionId: 'S2', requestId: 7, elicitationId: 'el-7', message: 'Other Q?', mode: 'form', fields: [], resolved: null }]);
  let resolveOpen;
  ctx.apiPost = (p) => p.includes('/open') ? new Promise((r) => { resolveOpen = r; }) : Promise.resolve(null);
  ctx.setSessionActiveTurn('S1', 'Waiting for input…', 'agy');
  const openP = ctx.selectSession({ sessionId: 'S1', cwd: '/repo', title: 'S1' }, false);
  assert.strictEqual(state.isReplaying, true);
  // Live WS buffers a distinct copy of requestId 7 into state.replayBuffer while /open is in flight
  state.replayBuffer.push({ type: 'elicitation', sessionId: 'S1', requestId: 7, elicitationId: 'el-7', message: 'Q?', mode: 'form', fields: [], resolved: null });
  // Resolution for background session S2 with same requestId/elicitationId must NOT touch S1!
  ctx.handleInteractiveResolvedUpdate('S2', { kind: 'elicitation', requestId: 7, elicitationId: 'el-7' });
  assert.strictEqual(state.items[0].resolved, null, 'S2 resolution must not resolve S1 state.items');
  assert.strictEqual(state.replayBuffer[0].resolved, null, 'S2 resolution must not resolve S1 replayBuffer');
  assert.strictEqual(state.activityLabel, 'Waiting for input…', 'S2 resolution must not alter S1 activityLabel');
  assert.strictEqual(state.sessionCache.get('S2').items[0].resolved, 'Answered', 'S2 cache must be resolved');
  // Now S1 resolves on another device
  ctx.handleInteractiveResolvedUpdate('S1', { kind: 'elicitation', requestId: 7, elicitationId: 'el-7' });
  assert.strictEqual(state.items[0].resolved, 'Answered', 'S1 state.items must be resolved');
  assert.strictEqual(state.replayBuffer[0].resolved, 'Answered', 'S1 replayBuffer must NOT be skipped by short-circuit ||');
  assert.strictEqual(ctx.isInteractiveResolved('S1', 'eid', 'el-7'), true, 'elicitationId must be recorded in resolvedInteractiveIds');
  assert.strictEqual(state.activityLabel, 'Working…', 'activityLabel must leave Waiting for input… when answered remotely');
  assert.strictEqual(ctx.computeTabStatus().status, 'working', 'tab status must leave attention when answered remotely');
  // /open completes with a stale pending_elicitations snapshot
  resolveOpen({
    items: [{ kind: 'user', body: 'hi' }],
    pending_elicitations: [{ method: 'elicitation/create', id: 7, params: { sessionId: 'S1', elicitationId: 'el-7', message: 'Q?' } }],
    active_turn: { label: 'Working…', agent_id: 'agy' },
  });
  await openP;
  assert.strictEqual(ctx.getActivePendingElicitation(), null, 'answered elicitation must not resurrect after /open finishes');
  assert.strictEqual(state.items.some((i) => i.type === 'elicitation' && !i.resolved), false);

  // --- WS4-02a2: elicitation/complete during replay marks both state.items and replayBuffer, scopes by session ---
  state.resolvedInteractiveIds.clear();
  state.pendingElicitations.clear();
  const cachedE2 = { type: 'elicitation', sessionId: 'S1B', requestId: 17, elicitationId: 'el-17', message: 'URL auth', mode: 'url', fields: [], resolved: null };
  state.sessionCache.set('S1B', { items: [cachedE2], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.sessionCache.set('S2B', { items: [{ ...cachedE2, sessionId: 'S2B' }], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.pendingElicitations.set('S1B', [{ ...cachedE2 }]);
  state.pendingElicitations.set('S2B', [{ ...cachedE2, sessionId: 'S2B' }]);
  let resolveOpen2;
  ctx.apiPost = (p) => p.includes('/open') ? new Promise((r) => { resolveOpen2 = r; }) : Promise.resolve(null);
  ctx.setSessionActiveTurn('S1B', 'Waiting for input…', 'agy');
  const openP2 = ctx.selectSession({ sessionId: 'S1B', cwd: '/repo', title: 'S1B' }, false);
  state.replayBuffer.push({ ...cachedE2 });
  // Background session S2B elicitation/complete must NOT resolve S1B
  ctx.handleElicitationMessage({ method: 'elicitation/complete', params: { sessionId: 'S2B', elicitationId: 'el-17' } });
  assert.strictEqual(state.items[0].resolved, null, 'S2B elicitation/complete must not resolve S1B state.items');
  assert.strictEqual(state.replayBuffer[0].resolved, null, 'S2B elicitation/complete must not resolve S1B replayBuffer');
  assert.strictEqual(state.sessionCache.get('S2B').items[0].resolved, 'Completed');
  // S1B elicitation/complete marks both state.items and replayBuffer and clears Waiting for input
  ctx.handleElicitationMessage({ method: 'elicitation/complete', params: { sessionId: 'S1B', elicitationId: 'el-17' } });
  assert.strictEqual(state.items[0].resolved, 'Completed');
  assert.strictEqual(state.replayBuffer[0].resolved, 'Completed');
  assert.strictEqual(state.activityLabel, 'Working…');
  resolveOpen2({ items: [{ kind: 'user', body: 'hi' }], active_turn: { label: 'Working…', agent_id: 'agy' } });
  await openP2;
  assert.strictEqual(state.items.some((i) => i.type === 'elicitation' && !i.resolved), false);

  // --- WS4-02b: local respondPermission & respondElicitation during replay do not resurrect from replayBuffer ---
  state.resolvedInteractiveIds.clear();
  const cachedP = { type: 'permission', sessionId: 'S3', requestId: 9, title: 'Run tool', options: [{ optionId: 'ok', name: 'Allow', kind: 'allow_once' }], questions: [], resolved: null };
  state.sessionCache.set('S3', { items: [cachedP], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.pendingPermissions.set('S3', [{ ...cachedP }]);
  let resolveOpen3;
  ctx.apiPost = (p) => p.includes('/open') ? new Promise((r) => { resolveOpen3 = r; }) : Promise.resolve(null);
  const openP3 = ctx.selectSession({ sessionId: 'S3', cwd: '/repo', title: 'S3' }, false);
  state.replayBuffer.push({ ...cachedP });
  // User clicks Allow on cached card in state.items while /open is in flight
  assert.strictEqual(ctx.respondPermission(state.items[0], cachedP.options[0]), true);
  assert.strictEqual(state.replayBuffer[0].resolved, 'Allow', 'respondPermission must also resolve duplicate in replayBuffer');
  // Also simulate an extra unresolved duplicate sneaking into replayBuffer to verify history.js filterResolvedInteractiveItems
  state.replayBuffer.push({ ...cachedP, resolved: null });
  resolveOpen3({ items: [{ kind: 'user', body: 'go' }], pending_permissions: [{ id: 9, params: { toolCall: { title: 'Run tool' }, options: cachedP.options } }] });
  await openP3;
  assert.strictEqual(state.items.some((i) => i.type === 'permission' && !i.resolved), false, 'answered permission must never resurrect unresolved after /open');

  // Same local click during replay for respondElicitation
  state.resolvedInteractiveIds.clear();
  const cachedE3 = { type: 'elicitation', sessionId: 'S3E', requestId: 19, elicitationId: 'el-19', message: 'Confirm?', mode: 'form', fields: [], resolved: null };
  state.sessionCache.set('S3E', { items: [cachedE3], planSteps: [], configOptions: [], usage: null, scrollTop: 0, isPinnedToBottom: true, expandedDetails: [], expandedTopLevelDetails: [] });
  state.pendingElicitations.set('S3E', [{ ...cachedE3 }]);
  let resolveOpen3E;
  ctx.apiPost = (p) => p.includes('/open') ? new Promise((r) => { resolveOpen3E = r; }) : Promise.resolve(null);
  const openP3E = ctx.selectSession({ sessionId: 'S3E', cwd: '/repo', title: 'S3E' }, false);
  state.replayBuffer.push({ ...cachedE3 });
  assert.strictEqual(ctx.respondElicitation(state.items[0], 'accept', { ok: true }), true);
  assert.strictEqual(state.replayBuffer[0].resolved, 'Submitted', 'respondElicitation must also resolve duplicate in replayBuffer');
  state.replayBuffer.push({ ...cachedE3, resolved: null });
  resolveOpen3E({ items: [{ kind: 'user', body: 'go' }], pending_elicitations: [{ method: 'elicitation/create', id: 19, params: { sessionId: 'S3E', elicitationId: 'el-19', message: 'Confirm?' } }] });
  await openP3E;
  assert.strictEqual(state.items.some((i) => i.type === 'elicitation' && !i.resolved), false, 'answered elicitation must never resurrect unresolved after /open');

  // --- WS4-03a: transient busy error preserves notice, draft, activeTurns, and prior pending cards ---
  state.sessionId = 'S4';
  state.items = [{ type: 'user', body: 'older' }];
  state.sessionCache.delete('S4');
  state.drafts.clear();
  state.activeTurns.clear();
  state.localPromptSessions.clear();
  state.pendingPermissions.set('S4', [{ type: 'permission', sessionId: 'S4', requestId: 99, title: 'Prior turn perm', options: [] }]);
  drained.length = 0;
  syncActiveTurnsCalls = 0;
  getEl('rs-prompt-input').value = '';
  const pill = getEl('rs-activity-pill');
  ctx.rpcCall = async (method) => {
    if (method === 'session/prompt') throw new Error('Previous turn is still being cancelled');
    return {};
  };
  await ctx.dispatchPrompt({ text: 'follow up', images: [{ mimeType: 'image/png', data: 'AA==', name: 'a.png' }], files: [] });
  assert.strictEqual(state.items.length, 1, 'optimistic user item must be removed from state.items');
  assert.strictEqual(state.sessionCache.get('S4').items.length, 1, 'optimistic user item must be removed from sessionCache');
  assert.strictEqual(getEl('rs-prompt-input').value, 'follow up', 'composer draft text must be restored');
  assert.strictEqual(state.pendingImages.length, 1, 'composer draft images must be restored');
  assert.strictEqual(pill.hidden, false, 'transient busy notice must NOT be wiped by finally setLiveActivity(null)');
  assert.ok(pill.textContent.includes('Previous turn is still wrapping up'), `expected busy notice in pill, got: ${pill.textContent}`);
  assert.strictEqual(state.activeTurns.has('S4'), true, 'activeTurns must not be unconditionally cleared before syncActiveTurns reconciles');
  assert.strictEqual(state.localPromptSessions.has('S4'), false, 'localPromptSessions token must be released');
  assert.strictEqual(state.pendingPermissions.has('S4'), true, 'transientBusy must NOT cancel prior turn pending interactive cards');
  assert.strictEqual(drained.length, 0, 'transientBusy must NOT drain prompt queue');
  assert.ok(syncActiveTurnsCalls >= 1, 'transientBusy must reconcile via syncActiveTurns()');
  // Subsequent idle setLiveActivity(null) (e.g. from syncActiveTurns returning idle) must preserve active notice
  ctx.setLiveActivity(null);
  assert.strictEqual(pill.hidden, false, 'idle setLiveActivity(null) must preserve active transient notice');
  assert.ok(pill.textContent.includes('Previous turn is still wrapping up'));
  // Active label replaces the transient notice cleanly
  ctx.setLiveActivity('Working…');
  assert.strictEqual(pill.dataset.rsNotice, undefined);
  ctx.setLiveActivity(null);
  assert.strictEqual(pill.hidden, true);
  clearTimeout(pill._rsNoticeTimer);

  // --- WS4-03b: transient busy error after switching to another session restores draft to origin sessionCache/drafts ---
  state.sessionId = 'S5';
  state.items = [];
  state.pendingImages = [];
  state.pendingFiles = [];
  state.sessionCache.delete('S5');
  state.drafts.clear();
  getEl('rs-prompt-input').value = '';
  let rejectBusy;
  ctx.rpcCall = (method) => {
    if (method === 'session/prompt') return new Promise((_, rej) => { rejectBusy = rej; });
    return Promise.resolve({});
  };
  const p5 = ctx.dispatchPrompt({ text: 'saved draft for S5', images: [], files: [] });
  await new Promise((r) => setImmediate(r));
  // User switches to S6 while S5 RPC is in flight (S5 has cloned optimistic item in sessionCache)
  state.sessionId = 'S6';
  state.items = [{ type: 'user', body: 'S6 msg' }];
  ctx.setLiveActivity(null);
  getEl('rs-prompt-input').value = 'typing in S6';
  rejectBusy(new Error('Session is busy'));
  await p5;
  assert.strictEqual(state.sessionCache.get('S5').items.length, 0, 'cloned optimistic item must be removed from S5 sessionCache');
  assert.strictEqual(state.drafts.get('S5').text, 'saved draft for S5', 'draft must be saved for origin session S5');
  assert.strictEqual(getEl('rs-prompt-input').value, 'typing in S6', 'current session S6 composer must remain untouched');
  assert.strictEqual(pill.hidden, true, 'origin session busy notice must not clobber S6 pill');

  if (state.activeTurnsTimer) { clearTimeout(state.activeTurnsTimer); state.activeTurnsTimer = null; }
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_round4_interactive_lifecycle_replay_and_transient_busy_fixes() {
    run_node_test(ROUND4_INTERACTIVE_AND_BUSY_JS);
}

const SERVER_HANDSHAKE_JS: &str = r"
const els = new Map();
function getEl(id) {
  if (!els.has(id)) els.set(id, stubEl());
  return els.get(id);
}
const shellEl = stubEl();
shellEl.dataset = { basePrefix: '', defaultCwd: '/tmp', serverVersion: '0.1.0', apiVersion: '1' };
const ctx = vm.createContext({
  window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '', reload: () => {} } },
  document: {
    body: stubEl(),
    querySelector: (sel) => (sel === '.rs-shell' ? shellEl : null),
    getElementById: (id) => getEl(id),
  },
  URLSearchParams,
  sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
  WebSocket: { OPEN: 1 },
  setTimeout, clearTimeout, console,
});
const evalIn = loadMods(ctx, ['state.js', 'ws.js']);
const state = evalIn('state');
const banner = getEl('rs-compat-banner');
const msg = getEl('rs-compat-msg');
const dismiss = getEl('rs-compat-dismiss-btn');

// 1. Matching version/API keeps banner hidden and populates capabilities.
ctx.applyServerHandshakeFromInit({
  _meta: {
    redstart: {
      serverVersion: '0.1.0',
      apiVersion: 1,
      minClientApiVersion: 1,
      hostOs: 'linux',
      capabilities: ['version_handshake', 'prompt_queue'],
    },
  },
});
assert.strictEqual(banner.hidden, true);
assert.strictEqual(ctx.hasServerCapability('version_handshake'), true);
assert.strictEqual(ctx.hasServerCapability('self_update'), false);

// 2. Soft server version drift shows dismissible reload banner.
ctx.applyServerHandshakeFromInit({
  _meta: {
    redstart: {
      serverVersion: '0.2.0',
      apiVersion: 1,
      minClientApiVersion: 1,
      capabilities: ['version_handshake'],
    },
  },
});
assert.strictEqual(banner.hidden, false);
assert.strictEqual(dismiss.hidden, false);
assert.ok(msg.textContent.includes('0.2.0'));
dismiss.onclick();
assert.strictEqual(banner.hidden, true);

// 3. Hard minClientApiVersion mismatch shows non-dismissible reload banner even after prior dismiss.
ctx.applyServerHandshakeFromInit({
  _meta: {
    redstart: {
      serverVersion: '0.3.0',
      apiVersion: 3,
      minClientApiVersion: 2,
      capabilities: ['version_handshake'],
    },
  },
});
assert.strictEqual(banner.hidden, false);
assert.strictEqual(dismiss.hidden, true);
assert.strictEqual(state.serverHandshake.hardIncompatible, true);
assert.strictEqual(ctx.isHardIncompatibleServer(), true);
assert.ok(msg.textContent.includes('API v2'));

// 4. SEC-02: BiDi/control-char/oversized version, u32 overflow, unbounded caps, and hostOs allowlist.
const hugeCaps = Array.from({ length: 1000 }, (_, i) => (i === 0 ? ' prompt_queue ' : (i === 1 ? 'prompt_queue' : (i === 2 ? '\u202Espoof' : (i === 3 ? 'bad\ncap' : `cap_${i}`)))));
const parsedEvil = ctx.parseServerHandshakeFromInit({
  _meta: {
    redstart: {
      serverVersion: '\u202E2.0.0 — click Reload\nnow',
      apiVersion: 1e20,
      minClientApiVersion: 1e20,
      hostOs: 'Plan9',
      capabilities: hugeCaps,
    },
  },
});
assert.strictEqual(parsedEvil.serverVersion, null);
assert.strictEqual(parsedEvil.apiVersion, 0);
assert.strictEqual(parsedEvil.minClientApiVersion, 1);
assert.strictEqual(parsedEvil.legacyUnversioned, true);
assert.strictEqual(parsedEvil.hostOs, 'other');
assert.ok(parsedEvil.capabilities.length <= 64);
assert.strictEqual(parsedEvil.capabilities[0], 'prompt_queue');
assert.strictEqual(parsedEvil.capabilities.includes('\u202Espoof'), false);
assert.strictEqual(parsedEvil.capabilities.includes('bad\ncap'), false);
assert.strictEqual(parsedEvil.capabilities.filter((c) => c === 'prompt_queue').length, 1);
assert.strictEqual(ctx.parseServerHandshakeFromInit({ _meta: { redstart: { hostOs: 'FreeBSD' } } }).hostOs, 'freebsd');
";

const SERVER_HANDSHAKE_LOCKOUT_JS: &str = r"
let __done = false;
process.on('exit', (code) => { if (code === 0 && !__done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, stubEl());
    return els.get(id);
  };
  const shellEl = stubEl();
  shellEl.dataset = { basePrefix: '', defaultCwd: '/repo', serverVersion: '0.1.0', apiVersion: '1' };
  shellEl.style = { setProperty: () => {} };
  let wsClosed = 0;
  let refreshCount = 0;
  let apiPosts = 0;
  const initPayloads = [];
  class MockWs {
    constructor() { this.readyState = 1; }
    close() { wsClosed += 1; this.readyState = 3; if (this.onclose) this.onclose(); }
    send() {}
  }
  MockWs.OPEN = 1;
  MockWs.CLOSED = 3;
  const promptInput = getEl('rs-prompt-input');
  const sendBtn = getEl('rs-send-btn');

  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, performance,
    WebSocket: MockWs,
    document: {
      querySelector: () => shellEl,
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: () => {},
      createElement: () => stubEl(),
    },
    window: { location: { protocol: 'http:', host: '127.0.0.1:9123', search: '', reload: () => {} }, matchMedia: () => ({ matches: false }), addEventListener: () => {} },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    SpeechRecognitionCtor: null,
    hasMediaRecorder: false,
    hasSpeechSynthesis: false,
    lucideSvg: () => '<svg></svg>',
    escapeHtml: (s) => String(s),
    pttState: { active: false },
    stopPtt: () => {},
    ttsStop: () => {},
    ttsFlush: () => {},
    updateTopbarCwd: () => {},
    setLiveActivity: () => {},
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
    refreshInspector: () => {},
    syncTabStatus: () => {},
    renderSlashPopup: () => {},
    prefs: { busySendMode: 'queue', enterToSend: true, browserNotifications: false, voiceReplies: false, ttsRate: 1.0 },
    promptInputEl: promptInput,
  });
  const evalIn = loadMods(ctx, ['state.js', 'prefs.js', 'queue.js', 'ws.js', 'composer.js']);
  const state = evalIn('state');
  ctx.state = state;
  ctx.renderSessions = () => {};
  ctx.renderConfigOptions = () => {};
  ctx.renderPlanBar = () => {};
  ctx.updateJumpLatestBtn = () => {};
  ctx.restoreDraft = () => {};
  ctx.saveCurrentDraft = () => {};
  ctx.saveSessionCache = () => {};
  ctx.updateAgentChipActivity = () => {};
  ctx.renderPendingAttachments = () => {};
  ctx.refreshSessions = async () => { refreshCount += 1; };
  ctx.syncActiveTurns = async () => { refreshCount += 1; };
  ctx.selectSession = async () => { refreshCount += 1; };
  ctx.startNewSession = async () => { refreshCount += 1; return true; };
  ctx.apiPost = async () => { apiPosts += 1; return { id: 'q1' }; };

  // 1. ensureSessionConnectedForSend() sends handshake metadata and aborts on hard incompatibility.
  state.ws = { readyState: MockWs.CLOSED, close: () => {} };
  state.sessionId = 'S1';
  state.activeAgentId = 'agy';
  ctx.rpcCall = async (method, params) => {
    if (method === 'initialize') {
      initPayloads.push(params);
      return {
        agentInfo: { name: 'ACP', version: '2.0' },
        _meta: { redstart: { serverVersion: '0.2.0', apiVersion: 2, minClientApiVersion: 2, hostOs: 'linux', capabilities: ['version_handshake'] } },
      };
    }
    throw new Error(`unexpected RPC ${method}`);
  };
  const sendRecon = ctx.ensureSessionConnectedForSend();
  await state.ws.onopen();
  const ok = await sendRecon;
  assert.strictEqual(ok, false, 'hard-incompatible reconnect-on-send must return false');
  assert.strictEqual(initPayloads.length, 1);
  assert.strictEqual(initPayloads[0].clientInfo.version, '0.1.0');
  assert.strictEqual(initPayloads[0]._meta.redstart.clientApiVersion, 1);
  assert.strictEqual(initPayloads[0]._meta.redstart.minServerApiVersion, 1);
  assert.strictEqual(refreshCount, 0, 'hard-incompatible reconnect must not run session RPCs');
  assert.strictEqual(wsClosed, 1, 'hard-incompatible WS must close cleanly');
  assert.strictEqual(getEl('rs-compat-banner').hidden, false);
  assert.strictEqual(getEl('rs-compat-dismiss-btn').hidden, true);
  assert.strictEqual(getEl('rs-continue-banner').hidden, true);
  assert.strictEqual(sendBtn.disabled, true);

  // 2. Hard incompatibility blocks dispatchPrompt, enqueuePrompt, sendQueuedPromptNow, and restores draft.
  promptInput.value = '';
  await ctx.dispatchPrompt({ text: 'keep my draft' });
  assert.strictEqual(promptInput.value, 'keep my draft');
  state.promptQueues.set('S1', [{ id: 'srv-1', text: 'queued item' }]);
  await ctx.enqueuePrompt('S1', { text: 'new queued' });
  await ctx.sendQueuedPromptNow('S1', 'srv-1');
  assert.strictEqual(apiPosts, 0, 'queue POST/send-now must be blocked when hard-incompatible');
  assert.strictEqual(state.promptQueues.get('S1').length, 1);

  // 3. connectAgent() also aborts before session RPCs on hard incompatibility, and preserves
  //    state.serverHandshake during reconnect so early close keeps lockout & hides continue banner (R1-LSP-03).
  refreshCount = 0;
  await ctx.connectAgent('agy');
  assert.strictEqual(ctx.isHardIncompatibleServer(), true, 'connectAgent must preserve serverHandshake before initialize resolves');
  // Simulate WS closing before initialize resolves: continue banner must stay hidden.
  state.ws.close();
  assert.strictEqual(getEl('rs-continue-banner').hidden, true, 'early close during hard-incompat connectAgent must keep continue banner hidden');
  assert.strictEqual(getEl('rs-conn-status').textContent, 'Reload required');
  // Re-open via connectAgent and finish initialize.
  await ctx.connectAgent('agy');
  await state.ws.onopen();
  assert.strictEqual(refreshCount, 0, 'connectAgent must abort before session RPCs on hard incompatibility');
  assert.strictEqual(ctx.isHardIncompatibleServer(), true);
  assert.strictEqual(getEl('rs-continue-banner').hidden, true);
  __done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

const HANDSHAKE_HARDENING_ROUND1_JS: &str = r"
let __done = false;
process.on('exit', (code) => { if (code === 0 && !__done) { console.error('Test exited early!'); process.exit(1); } });
(async () => {
  const els = new Map();
  const getEl = (id) => {
    if (!els.has(id)) {
      const el = stubEl();
      el.children = [];
      el.appendChild = (c) => { el.children.push(c); };
      el.closest = () => null;
      els.set(id, el);
    }
    return els.get(id);
  };
  const shellEl = stubEl();
  shellEl.dataset = { basePrefix: '', defaultCwd: '/repo', serverVersion: '0.1.0', apiVersion: '1' };
  shellEl.style = { setProperty: () => {} };
  const docListeners = {};
  let reloadCount = 0;
  let bootCalls = 0;
  let persistCalls = 0;
  let wsOpens = 0;
  class MockWs {
    constructor() { wsOpens += 1; this.readyState = 3; }
    close() { this.readyState = 3; if (this.onclose) this.onclose(); }
    send() {}
  }
  MockWs.OPEN = 1;
  MockWs.CLOSED = 3;

  const ctx = vm.createContext({
    console, Date, setTimeout, clearTimeout, URLSearchParams, performance,
    WebSocket: MockWs,
    document: {
      visibilityState: 'visible',
      querySelector: () => shellEl,
      getElementById: getEl,
      body: { addEventListener: () => {} },
      documentElement: { setAttribute: () => {} },
      addEventListener: (ev, fn) => { (docListeners[ev] = docListeners[ev] || []).push(fn); },
      createElement: () => {
        const el = stubEl();
        el.children = [];
        el.appendChild = (c) => { el.children.push(c); };
        return el;
      },
    },
    window: {
      innerWidth: 1280,
      location: { protocol: 'http:', host: '127.0.0.1:9123', search: '?nopair=1', reload: () => { reloadCount += 1; } },
      matchMedia: () => ({ matches: false, addEventListener: () => {} }),
      addEventListener: () => {},
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    localStorage: { getItem: () => '1', setItem: () => {}, removeItem: () => {} },
    pttState: { active: false },
    stopPtt: () => {},
    ttsStop: () => {},
    updateTopbarCwd: () => {},
    setLiveActivity: () => {},
    renderTimeline: () => {},
    scheduleRenderTimeline: () => {},
    refreshInspector: () => {},
    syncTabStatus: () => {},
    renderSlashPopup: () => {},
    lucideSvg: () => '<svg></svg>',
    escapeHtml: (s) => String(s),
    openNewSessionDialog: () => {},
    closeViewerDialog: () => {},
    revokeViewerBlobUrls: () => {},
    persistClientState: () => { persistCalls += 1; },
    applyAgentAccentTheme: () => {},
    renderPlanBar: () => {},
    updateJumpLatestBtn: () => {},
    restoreDraft: () => {},
    saveCurrentDraft: () => {},
    saveSessionCache: () => {},
    renderConfigOptions: () => {},
    renderSessions: () => {},
    updateAgentChipActivity: () => {},
    syncComposerActionButton: () => {},
    renderPromptQueue: () => {},
  });
  const evalIn = loadMods(ctx, ['state.js', 'ws_messages.js', 'server_update.js', 'ws.js']);
  const state = evalIn('state');
  ctx.state = state;
  ctx.apiGet = async (url) => {
    if (url === '/agents') return { default: 'agy', agents: [{ id: 'agy', label: 'Agy' }, { id: 'qwen', label: 'Qwen' }] };
    return null;
  };
  ctx.persistClientState = () => { persistCalls += 1; };

  // 1. SEC-2: ws_messages.js must NOT resolve pending RPCs when msg.method is null, '', false, or 0.
  let resolved = 0;
  state.pendingRpc.set(42, { resolve: () => { resolved += 1; }, reject: () => {} });
  for (const bad of [null, '', false, 0]) {
    ctx.handleWsMessage(JSON.stringify({ jsonrpc: '2.0', id: 42, method: bad, result: { protocolVersion: 1 } }));
  }
  assert.strictEqual(resolved, 0, 'falsy non-undefined msg.method must not resolve pending RPC');
  assert.strictEqual(state.pendingRpc.has(42), true);
  ctx.handleWsMessage(JSON.stringify({ jsonrpc: '2.0', id: 42, result: { protocolVersion: 1 } }));
  assert.strictEqual(resolved, 1, 'valid response without method must resolve pending RPC');

  // 2. R1-LSP-03: agent chip clicks short-circuit during hard incompatibility (no persistClientState or new WS).
  await ctx.boot();
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.3.0', apiVersion: 2, minClientApiVersion: 2 } },
  });
  assert.strictEqual(ctx.isHardIncompatibleServer(), true);
  const opensBeforeChip = wsOpens;
  const chips = getEl('rs-agent-chips').children;
  assert.strictEqual(chips.length, 2);
  chips[1].onclick();
  assert.strictEqual(persistCalls, 0, 'agent chip click must not persist state when hard-incompatible');
  assert.strictEqual(wsOpens, opensBeforeChip, 'agent chip click must not reconnect when hard-incompatible');

  // 3. R1-LSP-04: visibilitychange keeps #rs-continue-banner hidden and #rs-continue-btn reloads page.
  const origBoot = ctx.boot;
  ctx.boot = () => { bootCalls += 1; };
  loadMods(ctx, ['ui.js']);
  bootCalls = 0;
  getEl('rs-continue-banner').hidden = true;
  state.ws = { readyState: MockWs.CLOSED };
  for (const fn of (docListeners.visibilitychange || [])) {
    await fn();
  }
  assert.strictEqual(getEl('rs-continue-banner').hidden, true, 'visibilitychange must keep continue banner hidden during hard incompatibility');
  getEl('rs-continue-btn').onclick();
  assert.strictEqual(reloadCount, 1, 'continue button must reload page during hard incompatibility');
  assert.strictEqual(bootCalls, 0, 'continue button must not call boot() during hard incompatibility');
  // 4. Self-update About box visibility tracks `self_update` capability strictly,
  // and the apply button stays hidden until a check confirms an eligible installable update.
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.2.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake'] } },
  });
  assert.strictEqual(getEl('rs-server-update-box').hidden, true, 'self-update box must stay hidden without self_update capability');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden without self_update capability');
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.2.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });
  assert.strictEqual(getEl('rs-server-update-box').hidden, false, 'self-update box must be shown when self_update capability is advertised');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden before an update check confirms an installable release');

  // 5. CONC-3 / REL-02 / XPLAT-01: checkForServerUpdate respects asset_available=false,
  // eligible=false, up-to-date, and installable states; triggerServerSelfUpdate polls /healthz.
  const scheduled = [];
  const origSetTimeout = ctx.setTimeout;
  ctx.setTimeout = (fn, ms) => { scheduled.push({ fn, ms }); return scheduled.length; };
  ctx.authHeaders = () => ({});
  ctx.fetch = async (url) => {
    if (url === '/api/server/update/check') {
      return { ok: true, status: 200, json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.3.0', update_available: true, asset_available: false }) };
    }
    throw new Error('unexpected fetch ' + url);
  };
  await ctx.checkForServerUpdate();
  assert.ok(getEl('rs-server-update-status').textContent.includes('no prebuilt binary'), 'must not advertise unavailable asset as installable');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden when asset_available=false');

  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.2.0', update_available: false, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.ok(getEl('rs-server-update-status').textContent.includes('Server is up to date'), 'up-to-date message must render');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden when server is up to date');

  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: false, current_version: '0.2.0', latest_version: '0.3.0', update_available: true, asset_available: true, reason: 'Managed by Homebrew.' }),
  });
  await ctx.checkForServerUpdate();
  assert.ok(getEl('rs-server-update-status').textContent.includes('Managed by Homebrew'), 'ineligible reason must render');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden when host is ineligible');

  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.3.0', update_available: true, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.ok(getEl('rs-server-update-status').textContent.includes('Update available: v0.3.0'), 'installable update message must render');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, false, 'apply button must become visible when an eligible installable update is available');

  // Re-checking when server is now up to date must hide the apply button again.
  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.2.0', update_available: false, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must hide again once server is up to date');

  // CONC-02 Path A1: in-flight checkForServerUpdate races with handshake upgrade (0.2.0 -> 0.3.0).
  let resolveStaleCheck;
  ctx.fetch = () => new Promise((r) => { resolveStaleCheck = r; });
  const staleCheckP = ctx.checkForServerUpdate();
  assert.strictEqual(state.serverUpdateBusy, true);
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.3.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });
  resolveStaleCheck({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.3.0', update_available: true, asset_available: true }),
  });
  await staleCheckP;
  assert.strictEqual(state.serverUpdateBusy, false);
  assert.strictEqual(state.serverUpdateAvailable, false, 'stale v0.2.0 check must not mark v0.3.0 as having an update');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must stay hidden after stale check resolves on v0.3.0');
  assert.strictEqual(getEl('rs-server-update-status').textContent, 'In-place updates are enabled on this host.');

  // CONC-02 Path A2: in-flight checkForServerUpdate races with self_update capability removal.
  let resolveDisabledCheck;
  ctx.fetch = () => new Promise((r) => { resolveDisabledCheck = r; });
  const disabledCheckP = ctx.checkForServerUpdate();
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.3.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake'] } },
  });
  assert.strictEqual(getEl('rs-server-update-box').hidden, true);
  resolveDisabledCheck({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.3.0', latest_version: '0.4.0', update_available: true, asset_available: true }),
  });
  await disabledCheckP;
  assert.strictEqual(state.serverUpdateAvailable, false, 'stale check must not poison serverUpdateAvailable when self_update was removed');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true);
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.3.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 're-enabling self_update must keep apply button hidden until re-checked');

  // CONC-02 Path B: in-flight triggerServerSelfUpdate POST fails (502 and network error) after WS reconnect upgrades to 0.4.0.
  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.3.0', latest_version: '0.4.0', update_available: true, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, false);
  let resolveFailedPost;
  ctx.fetch = () => new Promise((r) => { resolveFailedPost = r; });
  const failedPostP = ctx.triggerServerSelfUpdate();
  assert.strictEqual(state.serverUpdateBusy, true);
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.4.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });
  assert.strictEqual(state.serverUpdateAvailable, false, 'handshake version change must clear serverUpdateAvailable even while busy');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'apply button must hide immediately when handshake upgrades mid-POST');
  resolveFailedPost({ ok: false, status: 502, json: async () => ({ error: 'Bad Gateway' }) });
  await failedPostP;
  assert.strictEqual(state.serverUpdateBusy, false);
  assert.strictEqual(state.serverUpdateAvailable, false);
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true);
  assert.strictEqual(getEl('rs-server-update-status').textContent, 'In-place updates are enabled on this host.');

  // Same-version transient POST error keeps apply button visible so user can retry; network error after upgrade hides it.
  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.4.0', latest_version: '0.5.0', update_available: true, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, false);
  ctx.fetch = async () => ({ ok: false, status: 500, json: async () => ({ error: 'Transient error' }) });
  await ctx.triggerServerSelfUpdate();
  assert.strictEqual(state.serverUpdateAvailable, true, 'same-version transient POST error should keep apply button available for retry');
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, false);
  assert.strictEqual(getEl('rs-server-update-status').textContent, 'Transient error');

  let rejectNetPost;
  ctx.fetch = () => new Promise((_, rej) => { rejectNetPost = rej; });
  const netPostP = ctx.triggerServerSelfUpdate();
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.5.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });
  rejectNetPost(new Error('Failed to fetch'));
  await netPostP;
  assert.strictEqual(state.serverUpdateAvailable, false);
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true);
  assert.strictEqual(getEl('rs-server-update-status').textContent, 'In-place updates are enabled on this host.');

  // Restore v0.2.0 handshake for subsequent checks.
  ctx.applyServerHandshakeFromInit({
    _meta: { redstart: { serverVersion: '0.2.0', apiVersion: 1, minClientApiVersion: 1, capabilities: ['version_handshake', 'self_update'] } },
  });

  // Re-establish an available update and confirm non-restarting POST hides apply button.
  ctx.fetch = async () => ({
    ok: true, status: 200,
    json: async () => ({ eligible: true, current_version: '0.2.0', latest_version: '0.3.0', update_available: true, asset_available: true }),
  });
  await ctx.checkForServerUpdate();
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, false);
  ctx.fetch = async (url) => {
    if (url === '/api/server/update') {
      return { ok: true, status: 200, json: async () => ({ updated: false, restarting: false, message: 'Server is already up to date.' }) };
    }
    throw new Error('unexpected fetch ' + url);
  };
  await ctx.triggerServerSelfUpdate();
  assert.strictEqual(getEl('rs-server-update-apply-btn').hidden, true, 'non-restarting update response must hide apply button');

  let healthAttempt = 0;
  ctx.fetch = async (url) => {
    if (url === '/api/server/update') {
      return { ok: true, status: 202, json: async () => ({ updated: true, restarting: true, from_version: '0.1.0', to_version: '0.2.0' }) };
    }
    if (url === '/healthz') {
      healthAttempt += 1;
      if (healthAttempt === 1) return { ok: false, status: 502, json: async () => ({}) };
      if (healthAttempt === 2) throw new Error('ECONNREFUSED');
      return { ok: true, status: 200, json: async () => ({ status: 'ok', server_version: '0.2.0' }) };
    }
    throw new Error('unexpected fetch ' + url);
  };
  const reloadsBefore = reloadCount;
  await ctx.triggerServerSelfUpdate();
  assert.strictEqual(state.serverUpdateBusy, true, 'must stay busy while polling for restart');
  assert.strictEqual(reloadCount, reloadsBefore, 'must not reload immediately');
  assert.strictEqual(scheduled.length, 1);
  // Attempt 1: 502 -> must not reload, schedules next poll
  await scheduled.shift().fn();
  assert.strictEqual(reloadCount, reloadsBefore, 'must not reload on 502');
  // Attempt 2: connection refused -> must not reload, schedules next poll
  await scheduled.shift().fn();
  assert.strictEqual(reloadCount, reloadsBefore, 'must not reload on network error');
  // Attempt 3: 200 OK after downtime -> reloads now
  await scheduled.shift().fn();
  assert.strictEqual(reloadCount, reloadsBefore + 1, 'must reload once /healthz recovers');
  ctx.setTimeout = origSetTimeout;
  ctx.boot = origBoot;
  __done = true;
})().catch((e) => { console.error(e); process.exit(1); });
";

#[test]
fn js_server_handshake_version_and_capability_detection() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    assert!(html.contains("data-server-version="));
    assert!(html.contains("data-api-version="));
    assert!(html.contains(r#"id="rs-compat-banner""#));
    assert!(html.contains(r#"id="rs-server-update-box""#));
    assert!(html.contains(r#"id="rs-server-update-apply-btn""#));
    assert!(
        html.contains(r#"id="rs-server-update-apply-btn" style="display:inline-flex;align-items:center;gap:0.35rem;" hidden"#),
        "apply button must be hidden in initial HTML until an update check confirms an installable update"
    );
    run_node_test(SERVER_HANDSHAKE_JS);
    run_node_test(SERVER_HANDSHAKE_LOCKOUT_JS);
    run_node_test(HANDSHAKE_HARDENING_ROUND1_JS);
}

const SVG_EXPORT_POPOVER_JS: &str = r#"
(async () => {
  const docListeners = new Map();
  const winListeners = new Map();
  const bodyChildren = [];
  const downloads = [];
  const fetchCalls = [];
  let revokedUrls = 0;

  function makeNode(tag) {
    const attrs = {};
    const node = {
      tagName: tag.toUpperCase(),
      className: '',
      innerHTML: '',
      style: {},
      dataset: {},
      offsetWidth: 214,
      offsetHeight: 228,
      isConnected: true,
      disabled: false,
      focused: false,
      setAttribute(k, v) { attrs[k] = String(v); },
      getAttribute(k) { return attrs[k]; },
      focus() { node.focused = true; },
      contains(other) { return other === node; },
      remove() {
        const idx = bodyChildren.indexOf(node);
        if (idx >= 0) bodyChildren.splice(idx, 1);
      },
      click() {
        downloads.push({ href: node.href, download: node.download });
      },
      getBoundingClientRect() { return { left: 200, right: 320, top: 100, bottom: 128 }; },
    };
    return node;
  }

  const dlBtn = makeNode('button');
  const card = {
    dataset: { svgKind: 'mermaid', svgSource: encodeURIComponent('flowchart LR\nA-->B') },
    classList: { contains: (c) => c === 'rs-svg-card' },
  };

  const ctx = vm.createContext({
    basePrefix: '/acp',
    authHeaders: () => ({ Authorization: 'Bearer tok-1' }),
    lucideSvg: (name) => `<svg data-ic="${name}"></svg>`,
    escapeHtml: (s) => String(s),
    Blob,
    URL: {
      createObjectURL: () => 'blob:mock-1',
      revokeObjectURL: () => { revokedUrls += 1; },
    },
    setTimeout: (fn) => { fn(); return 1; },
    window: {
      innerWidth: 1024,
      innerHeight: 768,
      addEventListener(k, fn) { winListeners.set(k, fn); },
      removeEventListener(k, fn) { if (winListeners.get(k) === fn) winListeners.delete(k); },
    },
    document: {
      documentElement: { getAttribute: () => 'dark' },
      body: {
        appendChild(el) { bodyChildren.push(el); return el; },
      },
      createElement: makeNode,
      getElementById: () => null,
      addEventListener(k, fn) { docListeners.set(k, fn); },
      removeEventListener(k, fn) { if (docListeners.get(k) === fn) docListeners.delete(k); },
    },
    fetch: async (url, init) => {
      const body = JSON.parse(init.body);
      fetchCalls.push({ url, auth: init.headers.Authorization, body });
      const mimeMap = { webp: 'image/webp', png: 'image/png', jpg: 'image/jpeg', svg: 'image/svg+xml; charset=utf-8' };
      return {
        ok: true,
        status: 200,
        headers: { get: (k) => k.toLowerCase() === 'content-type' ? mimeMap[body.format] : null },
        blob: async () => new Blob(['fake-image-bytes'], { type: mimeMap[body.format] }),
      };
    },
  });
  loadMods(ctx, ['svg_cards.js']);

  // 1. Rendered card markup exposes Export diagram menu button (no legacy Shift+click hint).
  const html = vm.runInContext(`renderSvgCardHtml('mermaid', 'flowchart LR\\nA-->B', true)`, ctx);
  assert.ok(html.includes('aria-haspopup="menu"'));
  assert.ok(!html.includes('Shift+click'));

  // 2. Open anchored popover, toggle solid backdrop (stays open), then export WebP.
  ctx.card = card;
  ctx.dlBtn = dlBtn;
  vm.runInContext(`openSvgExportMenu(card, dlBtn)`, ctx);
  assert.strictEqual(bodyChildren.length, 1);
  assert.strictEqual(dlBtn.getAttribute('aria-expanded'), 'true');
  const menu = bodyChildren[0];
  assert.ok(menu.innerHTML.includes('data-export-format="webp"'));
  assert.ok(menu.innerHTML.includes('data-export-format="png"'));
  assert.ok(menu.innerHTML.includes('data-export-format="jpg"'));
  assert.ok(menu.innerHTML.includes('data-export-format="svg"'));
  assert.ok(menu.innerHTML.includes('aria-checked="false"'));

  // Toggle solid theme backdrop without closing the menu.
  await menu.onclick({
    target: { closest: (sel) => sel === '.rs-svg-export-bg' ? {} : null },
  });
  assert.strictEqual(bodyChildren.length, 1, 'toggling backdrop must keep menu open');
  assert.ok(menu.innerHTML.includes('aria-checked="true"'));

  // Click WebP -> dispatches POST /acp/api/render/svg with format=webp & background=theme.
  await menu.onclick({
    target: { closest: (sel) => sel === '.rs-svg-export-item' ? { dataset: { exportFormat: 'webp' } } : null },
  });
  assert.strictEqual(bodyChildren.length, 0, 'selecting format must close menu');
  assert.strictEqual(dlBtn.getAttribute('aria-expanded'), 'false');
  assert.strictEqual(docListeners.size, 0, 'closing menu must clean up document listeners');
  assert.strictEqual(winListeners.size, 0, 'closing menu must clean up window listeners');
  assert.strictEqual(fetchCalls.length, 1);
  assert.strictEqual(fetchCalls[0].url, '/acp/api/render/svg');
  assert.strictEqual(fetchCalls[0].auth, 'Bearer tok-1');
  assert.strictEqual(fetchCalls[0].body.format, 'webp');
  assert.strictEqual(fetchCalls[0].body.background, 'theme');
  assert.strictEqual(fetchCalls[0].body.scale, 2);
  assert.strictEqual(fetchCalls[0].body.padding, 16);
  assert.strictEqual(downloads.length, 1);
  assert.ok(downloads[0].download.endsWith('.webp'));
  assert.strictEqual(revokedUrls, 1);

  // 3. Re-open and press Escape -> closes menu and restores focus to trigger button.
  dlBtn.focused = false;
  vm.runInContext(`openSvgExportMenu(card, dlBtn)`, ctx);
  assert.strictEqual(bodyChildren.length, 1);
  docListeners.get('keydown')({ key: 'Escape', preventDefault() {} });
  assert.strictEqual(bodyChildren.length, 0);
  assert.strictEqual(dlBtn.focused, true);
  assert.strictEqual(docListeners.size, 0);

  // 4. F-03 + XPLAT-02: Mount inside open modal <dialog>, keyboard navigation, focus restore,
  // internal scroll tolerance, and cleanup on dialog close / card hide.
  const dialogChildren = [];
  const dialogListeners = new Map();
  const modalDialog = {
    tagName: 'DIALOG',
    appendChild(el) { dialogChildren.push(el); return el; },
    addEventListener(k, fn) { dialogListeners.set(k, fn); },
    removeEventListener(k, fn) { if (dialogListeners.get(k) === fn) dialogListeners.delete(k); },
  };
  let activeEl = null;
  Object.defineProperty(ctx.document, 'activeElement', { get: () => activeEl, configurable: true });
  ctx.document.querySelectorAll = () => [];

  const origCreate = ctx.document.createElement;
  ctx.document.createElement = (tag) => {
    const el = origCreate(tag);
    el._items = [];
    el.remove = () => {
      const bi = bodyChildren.indexOf(el);
      if (bi >= 0) bodyChildren.splice(bi, 1);
      const di = dialogChildren.indexOf(el);
      if (di >= 0) dialogChildren.splice(di, 1);
    };
    const makeItem = (name) => {
      const it = {
        name,
        focused: false,
        focus() { it.focused = true; activeEl = it; },
      };
      return it;
    };
    const rebuildItems = () => {
      el._items = [makeItem('webp'), makeItem('png'), makeItem('jpg'), makeItem('svg'), makeItem('bg')];
    };
    let htmlBuf = '';
    Object.defineProperty(el, 'innerHTML', {
      get: () => htmlBuf,
      set: (v) => { htmlBuf = v; rebuildItems(); },
      configurable: true,
    });
    el.querySelectorAll = () => el._items;
    el.querySelector = (sel) => sel === '.rs-svg-export-bg' ? el._items[4] : el._items[0];
    el.contains = (other) => other === el || el._items.includes(other);
    return el;
  };

  const dlgBtn = makeNode('button');
  dlgBtn.focus = () => { dlgBtn.focused = true; activeEl = dlgBtn; };
  dlgBtn.closest = (sel) => sel === 'dialog[open]' ? modalDialog : null;
  const dlgCard = {
    isConnected: true,
    dataset: { svgKind: 'mermaid', svgSource: encodeURIComponent('flowchart LR\nA-->B'), svgReady: '1' },
    classList: { contains: (c) => c === 'rs-svg-card' },
    querySelector: () => null,
  };
  ctx.dlgCard = dlgCard;
  ctx.dlgBtn = dlgBtn;

  vm.runInContext(`openSvgExportMenu(dlgCard, dlgBtn)`, ctx);
  assert.strictEqual(bodyChildren.length, 0, 'menu inside modal dialog must not mount on document.body');
  assert.strictEqual(dialogChildren.length, 1, 'menu must mount inside open dialog');
  assert.strictEqual(dialogListeners.has('close'), true, 'must attach close listener to dialog');
  const dlgMenu = dialogChildren[0];
  assert.strictEqual(activeEl, dlgMenu._items[0], 'opening menu must focus first menu item');

  // ArrowDown / ArrowUp / Home / End navigate menu items.
  let prevented = 0;
  const keyEv = (key) => ({ key, preventDefault() { prevented += 1; } });
  docListeners.get('keydown')(keyEv('ArrowDown'));
  assert.strictEqual(activeEl, dlgMenu._items[1]);
  docListeners.get('keydown')(keyEv('End'));
  assert.strictEqual(activeEl, dlgMenu._items[4]);
  docListeners.get('keydown')(keyEv('Home'));
  assert.strictEqual(activeEl, dlgMenu._items[0]);
  docListeners.get('keydown')(keyEv('ArrowUp'));
  assert.strictEqual(activeEl, dlgMenu._items[4]);
  assert.strictEqual(prevented, 4);

  // Scrolling inside the menu must NOT close it.
  docListeners.get('scroll')({ type: 'scroll', target: dlgMenu._items[0] });
  assert.strictEqual(dialogChildren.length, 1, 'internal menu scroll must not close popover');

  // Toggling solid backdrop must re-focus the recreated checkbox item.
  await dlgMenu.onclick({
    target: { closest: (sel) => sel === '.rs-svg-export-bg' ? {} : null },
  });
  assert.strictEqual(activeEl, dlgMenu._items[4], 'toggling backdrop must restore focus to toggle button');

  // Dialog close event cleans up menu and listeners.
  dialogListeners.get('close')();
  assert.strictEqual(dialogChildren.length, 0);
  assert.strictEqual(dialogListeners.size, 0);
  assert.strictEqual(docListeners.size, 0);

  // Opening and hiding card via applySvgCardView closes menu cleanly.
  vm.runInContext(`openSvgExportMenu(dlgCard, dlgBtn)`, ctx);
  assert.strictEqual(dialogChildren.length, 1);
  dlgCard.dataset.svgReady = '0';
  vm.runInContext(`applySvgCardView(dlgCard)`, ctx);
  assert.strictEqual(dialogChildren.length, 0, 'hiding card must close open export menu');
  assert.strictEqual(docListeners.size, 0);

  // Tab closes menu cleanly, and keyboard selection restores focus to trigger after export.
  dlgCard.dataset.svgReady = '1';
  vm.runInContext(`openSvgExportMenu(dlgCard, dlgBtn)`, ctx);
  docListeners.get('keydown')({ key: 'Tab', preventDefault() {} });
  assert.strictEqual(dialogChildren.length, 0, 'Tab must close menu');
  vm.runInContext(`openSvgExportMenu(dlgCard, dlgBtn)`, ctx);
  dlgBtn.focused = false;
  await dialogChildren[0].onclick({
    detail: 0,
    target: { closest: (sel) => sel === '.rs-svg-export-item' ? { dataset: { exportFormat: 'png' } } : null },
  });
  assert.strictEqual(dlgBtn.focused, true, 'keyboard selection must restore focus to trigger button');
})().catch((e) => { console.error(e); process.exit(1); });
"#;

#[test]
fn js_svg_card_export_popover_and_multi_format_download() {
    run_node_test(SVG_EXPORT_POPOVER_JS);
}

const USAGE_RING_AND_COMPOSER_WRAP_JS: &str = r##"
(async () => {
  const els = new Map();
  const makeDomEl = () => {
    const listeners = new Map();
    return {
      hidden: false, innerHTML: '', textContent: '', title: '', className: '',
      dataset: {}, style: {}, attrs: {},
      setAttribute(k, v) { this.attrs[k] = String(v); },
      getAttribute(k) { return this.attrs[k] ?? null; },
      addEventListener(type, fn) {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(fn);
      },
      dispatch(type, detail) {
        const ev = { type, detail };
        for (const fn of (listeners.get(type) || [])) fn(ev);
        return ev;
      },
      contains() { return false; },
    };
  };
  const getEl = (id) => {
    if (!els.has(id)) els.set(id, makeDomEl());
    return els.get(id);
  };

  // Word-wrapping layout simulator (20 chars per visual row, 20px per row):
  // breaks on spaces first, breaking inside a word only when the word itself exceeds 20 chars.
  function computeWordWrapLineTops(text, maxCols) {
    const tops = new Array(text.length).fill(0);
    let row = 0;
    let col = 0;
    let i = 0;
    while (i < text.length) {
      if (text[i] === '\n') {
        tops[i] = row * 20;
        row += 1;
        col = 0;
        i += 1;
        continue;
      }
      if (text[i] === ' ') {
        tops[i] = row * 20;
        col += 1;
        if (col > maxCols) { row += 1; col = 0; }
        i += 1;
        continue;
      }
      let end = i;
      while (end < text.length && text[end] !== ' ' && text[end] !== '\n') end += 1;
      const wordLen = end - i;
      if (col > 0 && col + wordLen > maxCols) {
        row += 1;
        col = 0;
      }
      for (let k = i; k < end; k += 1) {
        if (col >= maxCols) { row += 1; col = 0; }
        tops[k] = row * 20;
        col += 1;
      }
      i = end;
    }
    return tops;
  }

  let mirrorTextNode = null;
  let injectedSpans = 0;
  const fakeMirror = {
    style: {},
    setAttribute() {},
    set textContent(_v) { mirrorTextNode = null; },
    appendChild(node) {
      if (node && node.kind === 'text') {
        assert.ok(!node.text.includes('\u200b'), 'mirror must not inject U+200B break opportunities');
        mirrorTextNode = node;
      } else {
        injectedSpans += 1;
      }
      return node;
    },
  };
  const docListeners = new Map();
  let mirrorCreated = false;
  const htmxAjaxCalls = [];
  const ctx = vm.createContext({
    console, Date, Math, URLSearchParams, setTimeout, clearTimeout,
    document: {
      querySelector: () => ({ dataset: { basePrefix: '', defaultCwd: '/repo' } }),
      getElementById: getEl,
      addEventListener: (type, fn) => {
        if (!docListeners.has(type)) docListeners.set(type, []);
        docListeners.get(type).push(fn);
      },
      body: { appendChild: () => {}, addEventListener: () => {} },
      createElement: (tag) => {
        if (tag === 'div' && !mirrorCreated) { mirrorCreated = true; return fakeMirror; }
        return makeDomEl();
      },
      createTextNode: (text) => ({ kind: 'text', text }),
      createRange: () => {
        let start = 0;
        let node = null;
        return {
          setStart(n, s) { node = n; start = s; },
          setEnd() {},
          getClientRects() {
            const text = (node && node.text) || (mirrorTextNode && mirrorTextNode.text) || '';
            const tops = computeWordWrapLineTops(text, 20);
            const top = tops[Math.min(start, Math.max(0, tops.length - 1))] ?? 0;
            return [{ top, height: 20, width: 8 }];
          },
        };
      },
    },
    window: {
      location: { search: '' },
      htmx: {
        trigger() {},
        ajax(method, url, opts) { htmxAjaxCalls.push({ method, url, opts }); },
      },
      getComputedStyle: () => ({
        font: '14px sans-serif', fontFamily: 'sans-serif', fontSize: '14px',
        fontWeight: '400', letterSpacing: '0px', lineHeight: '20px',
        paddingTop: '0px', paddingRight: '0px', paddingBottom: '0px', paddingLeft: '0px',
        tabSize: '4',
      }),
    },
  });
  ctx.window.document = ctx.document;
  loadMods(ctx, ['state.js', 'queue.js', 'usage.js', 'commands.js']);
  const state = vm.runInContext('state', ctx);
  state.sessionId = 'S1';
  state.activeAgentId = 'agy';
  state.items = [
    { type: 'user', body: 'first older prompt' },
    { type: 'user', body: 'second wrapped prompt that spans more than twenty chars' },
  ];

  // 1. Word-wrapped line 2: "hello world " on row 1, "supercalifragilistic" intact on row 2.
  const wrappedDraft = 'hello world supercalifragilistic';
  const input = {
    value: wrappedDraft,
    selectionStart: 'hello world super'.length,
    selectionEnd: 'hello world super'.length,
    clientWidth: 200,
    setSelectionRange(a, b) { this.selectionStart = a; this.selectionEnd = b; },
  };
  let prevented = false;
  const upEv = { key: 'ArrowUp', preventDefault() { prevented = true; } };
  assert.strictEqual(ctx.handleComposerArrowKey(upEv, input), false, 'ArrowUp mid-wrapped-word on row 2 must NOT recall history');
  assert.strictEqual(prevented, false);
  assert.strictEqual(injectedSpans, 0, 'Range measurement must not inject mid-word spans');

  // Column 0 of wrapped word ("hello world |supercalifragilistic") is also row 2.
  input.selectionStart = 'hello world '.length;
  input.selectionEnd = 'hello world '.length;
  assert.strictEqual(ctx.handleComposerArrowKey(upEv, input), false, 'ArrowUp at col 0 of wrapped word must NOT recall history');

  // Inside wrapped word on row 2 IS on the last line.
  input.selectionStart = 'hello world super'.length;
  input.selectionEnd = 'hello world super'.length;
  assert.strictEqual(ctx.isCursorOnLastLine(input), true, 'caret inside wrapped word on row 2 must be detected as last line');

  // 2. Caret on visual row 1 ("hello| world ..."): ArrowUp recalls newest history item.
  input.selectionStart = 5;
  input.selectionEnd = 5;
  assert.strictEqual(ctx.handleComposerArrowKey(upEv, input), true, 'ArrowUp on visual row 1 must recall history');
  assert.strictEqual(prevented, true);
  assert.strictEqual(input.value, 'second wrapped prompt that spans more than twenty chars');

  // 3. Consecutive ArrowUp immediately after recalling a wrapped message cycles cleanly to the older message.
  prevented = false;
  assert.strictEqual(ctx.handleComposerArrowKey(upEv, input), true, 'consecutive ArrowUp after history recall must cycle to older prompt');
  assert.strictEqual(input.value, 'first older prompt');

  // 4. used_percent <= 1 is scaled as percentage (1% -> 0.01, 0.5% -> 0.005), not 100x fraction.
  const rl1 = ctx.parseWebRateLimitObj({ used_percent: 1 });
  const rlHalf = ctx.parseWebRateLimitObj({ usedPercent: 0.5 });
  assert.ok(Math.abs(rl1.utilization - 0.01) < 1e-6, 'used_percent: 1 must normalize to 0.01');
  assert.ok(Math.abs(rlHalf.utilization - 0.005) < 1e-6, 'usedPercent: 0.5 must normalize to 0.005');

  // 5. Top-bar circular context ring renders gauge when idle and percentage arc when usage arrives.
  ctx.renderUsagePill();
  const pill = getEl('rs-usage-pill');
  assert.strictEqual(pill.hidden, false, 'top-bar ring must be visible when connected to an agent');
  assert.ok(pill.innerHTML.includes('rs-context-ring-svg'), 'idle pill renders circular context ring');
  state.usage = { used: 42000, max: 100000, hasUsed: true };
  ctx.renderUsagePill();
  assert.ok(pill.innerHTML.includes('>42<'), 'context ring renders rounded percentage inside ring');

  // 6. RACE-04: Switching agents while Usage popover is open hides popover cleanly.
  const pop = getEl('rs-usage-popover');
  const quotaHost = getEl('rs-usage-quota-host');
  const sessionBody = getEl('rs-usage-session-body');
  const footerHost = getEl('rs-usage-footer-host');
  assert.ok(sessionBody && footerHost);
  state.usagePopoverOpen = true;
  ctx.renderUsagePopover();
  assert.strictEqual(pop.hidden, false);
  // Simulate agent switch from agy -> codex (mirrors ws.js connectAgent).
  state.activeAgentId = 'codex';
  state.usage = null;
  state.usagePopoverOpen = false;
  ctx.resetAgentQuotaState();
  ctx.renderUsagePill();
  assert.strictEqual(pop.hidden, true, 'switching agents must hide open usage popover');

  // 7. RACE-03: In-flight child-button XHR is aborted and stale beforeSwap is rejected on agent switch.
  // Force ensureUsagePopoverShell to bind HTMX listeners on quotaHost.
  els.delete('rs-usage-session-body');
  els.delete('rs-usage-quota-host');
  els.delete('rs-usage-footer-host');
  const boundHost = getEl('rs-usage-quota-host');
  const pop2 = getEl('rs-usage-popover');
  // Manually trigger shell initialization by temporarily returning null for missing child ids once.
  let shellCreated = false;
  const origGetEl = ctx.document.getElementById;
  ctx.document.getElementById = (id) => {
    if (!shellCreated && id === 'rs-usage-session-body') {
      shellCreated = true;
      return null;
    }
    return origGetEl(id);
  };
  state.activeAgentId = 'agy';
  state.usagePopoverOpen = true;
  ctx.ensureUsagePopoverShell(pop2);
  ctx.document.getElementById = origGetEl;
  assert.ok(pop2.innerHTML.includes('hx-sync="#rs-usage-quota-host:replace"'), 'quota host must declare hx-sync');

  const xhr1 = { aborted: false, abort() { this.aborted = true; } };
  boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr1 });
  state.activeAgentId = 'codex';
  ctx.loadAgentQuotaPartial(false);
  assert.strictEqual(xhr1.aborted, true, 'loadAgentQuotaPartial must abort in-flight child-button XHR');
  assert.strictEqual(boundHost.dataset.loadedAgent, '', 'loadedAgent must stay empty until afterSwap succeeds');

  const xhr2 = { aborted: false, abort() { this.aborted = true; } };
  boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr2 });
  const swapOk = boundHost.dispatch('htmx:beforeSwap', { target: boundHost, xhr: xhr2, shouldSwap: true });
  assert.strictEqual(swapOk.detail.shouldSwap, true, 'current sequence XHR should swap');
  boundHost.dispatch('htmx:afterSwap', { target: boundHost, xhr: xhr2 });
  assert.strictEqual(boundHost.dataset.loadedAgent, 'codex', 'afterSwap sets loadedAgent to active agent');

  const swapStale = boundHost.dispatch('htmx:beforeSwap', { target: boundHost, xhr: xhr1, shouldSwap: true });
  assert.strictEqual(swapStale.detail.shouldSwap, false, 'stale child-button XHR must be rejected in beforeSwap');

  // Timeout on current XHR clears loadedAgent so reopening retries cleanly.
  const xhr3 = { aborted: false, abort() { this.aborted = true; } };
  boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhr3 });
  boundHost.dispatch('htmx:timeout', { target: boundHost, xhr: xhr3 });
  assert.strictEqual(boundHost.dataset.loadedAgent, '', 'htmx:timeout must clear loadedAgent');

  // 8. RACE-WEB-01: hx-sync:replace triggers htmx:sendAbort on xhrA BEFORE btn2 fires htmx:beforeRequest.
  //    htmx:sendAbort must NOT wipe boundHost.innerHTML or detach btn2, so xhrB is stamped & swapped and popover stays open.
  state.activeAgentId = 'codex';
  state.usagePopoverOpen = true;
  boundHost.innerHTML = '<div class="rs-usage-quota"><button id="btn1">Refresh</button><button id="btn2">All agents</button></div>';
  boundHost.dataset.loadedAgent = 'codex';
  const btn2 = { id: 'btn2' };
  pop2.contains = (node) => node === btn2 && boundHost.innerHTML.includes('id="btn2"');

  const xhrA = { aborted: false, abort() { this.aborted = true; } };
  boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhrA });
  assert.strictEqual(typeof xhrA._rsQuotaSeq, 'number');

  // Simulate HTMX hx-sync="#rs-usage-quota-host:replace" aborting xhrA synchronously before xhrB's beforeRequest.
  boundHost.dispatch('htmx:sendAbort', { target: boundHost, xhr: xhrA });
  assert.ok(boundHost.innerHTML.includes('id="btn2"'), 'htmx:sendAbort must NOT wipe quota host or detach replacement button');
  assert.strictEqual(pop2.contains(btn2), true, 'replacement button must stay connected inside popover');

  // Click on btn2 bubbles to document: popover must remain open because btn2 was not detached.
  for (const fn of (docListeners.get('click') || [])) fn({ target: btn2 });
  assert.strictEqual(state.usagePopoverOpen, true, 'popover must stay open when replacement button is clicked mid-flight');

  // Replacement xhrB bubbles htmx:beforeRequest -> stamped -> htmx:beforeSwap allows swap -> afterSwap commits.
  const xhrB = { aborted: false, abort() { this.aborted = true; } };
  boundHost.dispatch('htmx:beforeRequest', { target: boundHost, xhr: xhrB });
  assert.strictEqual(typeof xhrB._rsQuotaSeq, 'number', 'replacement xhrB must be tagged with sequence number');
  assert.notStrictEqual(xhrB._rsQuotaSeq, xhrA._rsQuotaSeq);
  const swapB = boundHost.dispatch('htmx:beforeSwap', { target: boundHost, xhr: xhrB, shouldSwap: true });
  assert.strictEqual(swapB.detail.shouldSwap, true, 'replacement xhrB must be allowed to swap');
  boundHost.dispatch('htmx:afterSwap', { target: boundHost, xhr: xhrB });
  assert.strictEqual(boundHost.dataset.loadedAgent, 'codex');
  const swapAbortedA = boundHost.dispatch('htmx:beforeSwap', { target: boundHost, xhr: xhrA, shouldSwap: true });
  assert.strictEqual(swapAbortedA.detail.shouldSwap, false, 'aborted xhrA must still be rejected if it somehow reaches beforeSwap');

  // 9. RACE-WEB-USAGE-SLASH-CLICK-DISMISS: Submitting /usage via Send button click must NOT dismiss
  //    the popover when that same click bubbles to document, must close any open config popover,
  //    and must still allow a subsequent outside click after the current turn to dismiss it.
  let closedConfigCount = 0;
  ctx.closeConfigPopover = () => { closedConfigCount += 1; };
  state.activeAgentId = 'agy';
  state.usagePopoverOpen = false;
  pop2.hidden = true;
  pop2.contains = () => false;
  const sendBtn = makeDomEl();
  const htmxCountBefore = htmxAjaxCalls.length;
  const slashPromise = ctx.executeLocalSlashCommand('/usage');
  // Same click event on #rs-send-btn bubbles synchronously to document right after requestSubmit().
  for (const fn of (docListeners.get('click') || [])) fn({ target: sendBtn });
  assert.strictEqual(closedConfigCount, 1, '/usage must close any open config popover');
  assert.strictEqual(state.usagePopoverOpen, true, 'bubbling Send click must NOT immediately dismiss usage popover');
  assert.strictEqual(pop2.hidden, false, 'usage popover must remain visible after Send button click bubbles');
  assert.ok(htmxAjaxCalls.length > htmxCountBefore, '/usage must trigger quota partial load');
  assert.strictEqual(await slashPromise, true);
  // After the current event turn finishes, a genuine outside click must dismiss the popover.
  await new Promise((r) => setTimeout(r, 0));
  for (const fn of (docListeners.get('click') || [])) fn({ target: sendBtn });
  assert.strictEqual(state.usagePopoverOpen, false, 'subsequent outside click must dismiss usage popover');
  assert.strictEqual(pop2.hidden, true, 'usage popover must hide on subsequent outside click');
})().catch((e) => { console.error(e); process.exit(1); });
"##;

#[test]
fn js_usage_ring_and_wrapped_composer_arrow_nav() {
    run_node_test(USAGE_RING_AND_COMPOSER_WRAP_JS);
}
