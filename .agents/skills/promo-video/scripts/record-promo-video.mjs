#!/usr/bin/env node
// End-to-end choreographed Redstart promo video recorder.
// Spins up two isolated sandbox hosts (`workstation` + `gpu-box`), peers them,
// runs a smooth 4-scene live feature demo in headless Chrome at 1440x900 @ 30fps,
// and writes a crisp H.264 MP4 (`promo-web.mp4`) plus optional `promo-android.mp4`.

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { openPromoBrowser, sleep } from './promo-cdp.mjs';
import {
  cleanupAndroidDemo,
  compositeSideBySide,
  ensureEmulator,
  findAdbBinary,
  prepareAndroidDemo,
  startAndroidRecording,
  tapNode,
  typeAndroidText,
  waitForNode,
} from './promo-android.mjs';
const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');

function parseArgs(argv) {
  const opts = {
    outDir: '/tmp/redstart-promo-out',
    demoRoot: '/tmp/redstart-promo-demo',
    wsPort: 19123,
    gpuPort: 19124,
    withAndroid: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--out-dir' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (a === '--demo-root' && argv[i + 1]) opts.demoRoot = path.resolve(argv[++i]);
    else if (a === '--ws-port' && argv[i + 1]) opts.wsPort = Number(argv[++i]);
    else if (a === '--gpu-port' && argv[i + 1]) opts.gpuPort = Number(argv[++i]);
    else if (a === '--with-android') opts.withAndroid = true;
  }
  return opts;
}

function findServerBinary() {
  if (process.env.REDSTART_SERVER_BIN && fs.existsSync(process.env.REDSTART_SERVER_BIN)) {
    return process.env.REDSTART_SERVER_BIN;
  }
  const candidates = ['target/release/redstart-server', 'target/debug/redstart-server']
    .map((rel) => path.join(REPO_ROOT, rel))
    .filter((p) => fs.existsSync(p))
    .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
  if (candidates.length > 0) return candidates[0];
  throw new Error('redstart-server binary not found; run `cargo build -p redstart-server` first.');
}

async function waitForHealthz(baseUrl, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${baseUrl}/healthz`);
      if (res.ok) return;
    } catch {}
    await sleep(200);
  }
  throw new Error(`Timed out waiting for ${baseUrl}/healthz`);
}

async function postJson(baseUrl, pathname, body) {
  const res = await fetch(`${baseUrl}${pathname}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: baseUrl },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`POST ${baseUrl}${pathname} failed (${res.status})`);
  return res.json();
}

function spawnHost(serverBin, cfg) {
  const primaryLauncher = path.join(cfg.root, cfg.primaryId);
  fs.writeFileSync(
    primaryLauncher,
    `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(cfg.mockAgent)} ${JSON.stringify(cfg.primaryId)} ${JSON.stringify(cfg.repoDir)} ${JSON.stringify(cfg.hostName)} "$@"\n`,
    { mode: 0o755 },
  );
  const args = [
    '--bind', `127.0.0.1:${cfg.port}`,
    '--host-name', cfg.hostName,
    '--cwd', cfg.repoDir,
    '--tailscale-auth', 'off',
    '--no-auto-discover',
    '--no-mdns',
    '--command', primaryLauncher,
  ];
  for (const a of cfg.extraAgents) {
    args.push('--agent', `${a.id}:${a.label}=python3 ${cfg.mockAgent} ${a.id} ${cfg.repoDir} ${cfg.hostName}`);
  }
  return spawn(serverBin, args, {
    env: {
      ...process.env,
      HOME: path.join(cfg.root, 'home'),
      PATH: `${path.join(cfg.root, 'bin')}:${process.env.PATH || ''}`,
      XDG_DATA_HOME: path.join(cfg.root, 'xdg'),
      XDG_CONFIG_HOME: path.join(cfg.root, 'xdg-config'),
    },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
}

async function scrubDisplayPaths(browser, hostName, repoName) {
  await browser.evalJs(`(() => {
    const c = document.getElementById('rs-topbar-cwd-text') || document.getElementById('rs-topbar-cwd');
    if (c) c.textContent = '~/projects/${repoName}';
    const wsCwd = document.getElementById('rs-ws-cwd');
    if (wsCwd) wsCwd.textContent = '~/projects/${repoName}';
    document.querySelectorAll('.rs-nudge-popover').forEach((n) => n.remove());
  })()`);
}

async function runChoreography(browser, wsUrl) {
  // Navigate to Host 1 (`workstation` / `beacon-api`) and wait for full hydration BEFORE recording starts.
  await browser.send('Page.navigate', { url: `${wsUrl}/?nopair=1` });
  await browser.waitFor(
    `document.querySelector('#rs-timeline .rs-agent-msg') && ` +
      `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]')`,
    20000,
  );
  // Switch Unified Menu from Live -> All so both workstation and gpu-box sessions are visible from frame 1.
  await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
  await browser.waitFor(
    `document.querySelector('#rs-session-list .rs-session-row[data-session-id="qwen-kv-quant"]')`,
    15000,
  );
  await sleep(600);
  await scrubDisplayPaths(browser, 'workstation', 'beacon-api');
  await browser.installCursorOverlay();
}

async function performScenes(browser, gpuPort, android, recStartMs) {
  const cues = [];
  const nowSec = () => +((Date.now() - recStartMs) / 1000).toFixed(2);
  const markCue = (step, title, subtitle, accent) => {
    const t = nowSec();
    if (cues.length > 0 && cues[cues.length - 1].endSec == null) {
      cues[cues.length - 1].endSec = Math.max(cues[cues.length - 1].startSec + 1.5, +(t - 0.35).toFixed(2));
    }
    cues.push({ step, title, subtitle, accent, startSec: t, endSec: null });
  };

  // ── Scene 1: Hero Workspace + Live Git Diff + Multi-Branch Git Commit Graph ──
  markCue('01', 'Multi-Host Workspace & Git Inspector', 'Browse live diffs and branch graphs from any device', '#f05a28');
  await sleep(1100);
  await browser.clickSmooth('#rs-inspector-tabs button[data-tab="history"]', { moveMs: 550, pauseAfterMs: 1400 });
  await browser.clickSmooth('#rs-inspector-tabs button[data-tab="changes"]', { moveMs: 420, pauseAfterMs: 700 });

  // Open a live syntax-highlighted diff preview, pause to read, then close cleanly.
  const changeRowSel = '#rs-inspector-panel-changes .rs-file-row[data-preview-diff]';
  if (await browser.evalJs(`Boolean(document.querySelector(${JSON.stringify(changeRowSel)}))`)) {
    await browser.clickSmooth(changeRowSel, { moveMs: 480, pauseAfterMs: 1600 });
    await browser.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    await browser.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    await sleep(450);
  }

  // ── Scene 2: Start Turn on Desktop Web -> Approve Permission Live on Android! ──
  markCue(
    '02',
    android ? 'Start on Desktop, Approve on Android' : 'Live Streaming & Permission Controls',
    android ? 'Real-time ACP sync across Web and mobile' : 'Stream plans, code edits, and command approvals live',
    '#f05a28',
  );
  const beforeWsMsgs = await browser.evalJs(`document.querySelectorAll('#rs-timeline .rs-agent-msg').length`);
  await browser.typeSmooth(
    '#rs-prompt-input',
    'Add remaining_tokens helper to rate_limit.rs and run cargo test',
    30,
  );
  await sleep(320);
  await browser.clickSmooth('#rs-send-btn', { moveMs: 360, pauseAfterMs: 250 });

  // Wait for the real `session/request_permission` card to appear on screen.
  await browser.waitFor(`document.querySelector('.rs-perm-card button')`, 15000);
  await sleep(1100);

  if (android) {
    // Cross-device handoff: approve the permission card on Android and watch Desktop Web resolve live!
    console.log('  [Android] Tapping "Allow once" on live permission card...');
    await tapNode(android.adb, android.serial, (n) => n.text === 'Allow once', 15000);
    await browser.waitFor(`!document.querySelector('.rs-perm-card button')`, 15000);
  } else {
    await browser.clickSmooth('.rs-perm-card button', { moveMs: 520, pauseAfterMs: 300 });
  }

  // Wait for streaming reply to finish on Desktop Web (syncs live to Android simultaneously).
  await browser.waitFor(
    `document.querySelectorAll('#rs-timeline .rs-agent-msg').length > ${beforeWsMsgs} && ` +
      `!document.getElementById('rs-stop-btn')?.classList.contains('is-visible')`,
    20000,
  );
  await sleep(1600);

  // ── Scene 3: Cross-Host + Cross-Device Jump (`workstation` -> `gpu-box` / Qwen Code) ──
  markCue(
    '03',
    'Jump Hosts Seamlessly Over Tailscale',
    android ? 'Switch to gpu-box from Android and send a follow-up live' : 'Switch from workstation to gpu-box in one click',
    '#a855f7',
  );
  if (android) {
    console.log('  [Android] Opening Unified Menu and jumping to gpu-box (Qwen Code)...');
    await tapNode(android.adb, android.serial, (n) => n.desc === 'Open Redstart menu', 10000);
    await sleep(900);
    await tapNode(
      android.adb,
      android.serial,
      (n) => n.text.includes('Benchmark fp8 KV cache quantization'),
      12000,
    );
    await waitForNode(android.adb, android.serial, (n) => n.text.includes('fp8_e4m3') || n.text.includes('RTX 4090'), 15000);
  }

  // Desktop Web follows to the same `gpu-box` session via the Unified Multi-Host Sidebar.
  const peerSel = '#rs-session-list .rs-session-row[data-session-id="qwen-kv-quant"]';
  await browser.waitFor(`document.querySelector(${JSON.stringify(peerSel)})`, 10000);
  await browser.clickSmooth(peerSel, { moveMs: 650, pauseAfterMs: 350 });

  await browser.waitFor(
    `location.port === ${JSON.stringify(String(gpuPort))} && ` +
      `document.querySelector('#rs-timeline .rs-agent-msg table') && ` +
      `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]')`,
    20000,
  );
  await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
  await scrubDisplayPaths(browser, 'gpu-box', 'ml-worker');
  await browser.installCursorOverlay();
  await sleep(1100);

  const beforeGpuMsgs = await browser.evalJs(`document.querySelectorAll('#rs-timeline .rs-agent-msg').length`);
  if (android) {
    // Send the follow-up prompt FROM Android and watch it stream live into Desktop Web!
    console.log('  [Android] Typing follow-up prompt on phone and sending to gpu-box...');
    await tapNode(android.adb, android.serial, (n) => n.cls === 'android.widget.EditText', 10000);
    await sleep(400);
    await typeAndroidText(android.adb, android.serial, 'Add max_concurrent_batches helper to worker/batcher.py');
    await sleep(350);
    await tapNode(android.adb, android.serial, (n) => n.desc === 'Send', 10000);
  } else {
    await browser.typeSmooth('#rs-prompt-input', 'Add max_concurrent_batches helper to worker/batcher.py', 28);
    await sleep(280);
    await browser.clickSmooth('#rs-send-btn', { moveMs: 340, pauseAfterMs: 200 });
  }

  await browser.waitFor(
    `document.querySelectorAll('#rs-timeline .rs-agent-msg').length > ${beforeGpuMsgs} && ` +
      `!document.getElementById('rs-stop-btn')?.classList.contains('is-visible')`,
    25000,
  );
  await sleep(1400);

  // ── Scene 4: Live Mobile Workspace Inspector + Desktop Git Commit Graph & Light Theme ──
  markCue(
    '04',
    'Full Parity: Dark & Light Studio',
    'Git inspector, commit graph, and live diffs everywhere',
    '#a855f7',
  );
  if (android) {
    console.log('  [Android] Opening mobile Workspace / Git Changes sheet...');
    await tapNode(android.adb, android.serial, (n) => n.desc === 'Open workspace', 10000);
    await sleep(1400);
  }
  await browser.clickSmooth('#rs-inspector-tabs button[data-tab="history"]', { moveMs: 520, pauseAfterMs: 1100 });
  await browser.send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value: 'light' }],
  });
  await browser.evalJs(`document.documentElement.setAttribute('data-theme', 'light')`);
  await sleep(1900);
  if (cues.length > 0 && cues[cues.length - 1].endSec == null) {
    cues[cues.length - 1].endSec = nowSec();
  }
  return cues;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(opts.outDir, { recursive: true });
  const serverBin = findServerBinary();
  const setupScript = path.join(SCRIPT_DIR, 'setup-demo-fleet.sh');
  const mockAgent = path.join(SCRIPT_DIR, 'mock-live-agent.py');

  execFileSync('bash', [setupScript, opts.demoRoot], { stdio: 'inherit' });

  const wsUrl = `http://127.0.0.1:${opts.wsPort}`;
  const gpuUrl = `http://127.0.0.1:${opts.gpuPort}`;
  const wsRepo = path.join(opts.demoRoot, 'workstation', 'projects', 'beacon-api');
  const gpuRepo = path.join(opts.demoRoot, 'gpu-box', 'projects', 'ml-worker');

  const wsProc = spawnHost(serverBin, {
    root: path.join(opts.demoRoot, 'workstation'),
    hostName: 'workstation',
    port: opts.wsPort,
    repoDir: wsRepo,
    mockAgent,
    primaryId: 'agy',
    extraAgents: [
      { id: 'claude', label: 'Claude Code' },
      { id: 'codex', label: 'Codex' },
    ],
  });
  const gpuProc = spawnHost(serverBin, {
    root: path.join(opts.demoRoot, 'gpu-box'),
    hostName: 'gpu-box',
    port: opts.gpuPort,
    repoDir: gpuRepo,
    mockAgent,
    primaryId: 'qwen',
    extraAgents: [
      { id: 'omp', label: 'OMP' },
      { id: 'gemini', label: 'Gemini CLI' },
    ],
  });

  let browser = null;
  let android = null;
  let androidRec = null;
  let emu = null;

  const cleanup = () => {
    try { browser?.close(); } catch {}
    if (android) {
      try { cleanupAndroidDemo(android.adb, android.serial, { wsPort: opts.wsPort, gpuPort: opts.gpuPort }); } catch {}
    }
    try { emu?.stop(); } catch {}
    try { wsProc.kill('SIGTERM'); } catch {}
    try { gpuProc.kill('SIGTERM'); } catch {}
    fs.rmSync(opts.demoRoot, { recursive: true, force: true });
  };
  process.on('SIGINT', () => { cleanup(); process.exit(130); });
  process.on('SIGTERM', () => { cleanup(); process.exit(143); });

  try {
    await Promise.all([waitForHealthz(wsUrl), waitForHealthz(gpuUrl)]);
    await Promise.all([
      postJson(wsUrl, '/api/fleet/peers', { name: 'gpu-box', url: gpuUrl }),
      postJson(gpuUrl, '/api/fleet/peers', { name: 'workstation', url: wsUrl }),
    ]);
    await Promise.all([
      postJson(wsUrl, '/api/sessions/agy-rate-limiter/open', { agent: 'agy', cwd: wsRepo }),
      postJson(gpuUrl, '/api/sessions/qwen-kv-quant/open', { agent: 'qwen', cwd: gpuRepo }),
    ]);

    if (opts.withAndroid) {
      const adb = findAdbBinary();
      emu = await ensureEmulator(adb);
      await prepareAndroidDemo(adb, emu.serial, {
        repoRoot: REPO_ROOT,
        wsPort: opts.wsPort,
        gpuPort: opts.gpuPort,
        wsRepo,
        gpuRepo,
      });
      android = { adb, serial: emu.serial };
    }

    browser = await openPromoBrowser({ width: 1440, height: 900, scale: 1 });
    await runChoreography(browser, wsUrl);

    const outMp4 = path.join(opts.outDir, 'promo-web.mp4');
    const outAndroid = path.join(opts.outDir, 'promo-android.mp4');
    const outComposite = path.join(opts.outDir, 'promo-side-by-side.mp4');
    console.log(`Recording choreographed promo demo -> ${outMp4}${android ? ' + ' + outAndroid : ''} ...`);

    const recStartMs = Date.now();
    const rec = await browser.startRecording(outMp4, { fps: 30 });
    if (android) {
      androidRec = startAndroidRecording(android.adb, android.serial, outAndroid);
    }
    const cues = await performScenes(browser, opts.gpuPort, android, recStartMs);
    const [stats] = await Promise.all([
      rec.stop(),
      androidRec ? androidRec.stop() : Promise.resolve(),
    ]);
    const sizeMb = (fs.statSync(outMp4).size / (1024 * 1024)).toFixed(2);
    console.log(`Saved ${outMp4} (${stats.durationSec}s, ${stats.frameCount} frames, ${sizeMb} MB)`);

    const timelinePath = path.join(opts.outDir, 'timeline.json');
    fs.writeFileSync(
      timelinePath,
      JSON.stringify(
        {
          durationSec: stats.durationSec,
          hasAndroid: Boolean(androidRec),
          title: 'Redstart',
          tagline: 'Your Local AI Agents. Any Device. Your Tailnet.',
          cues,
        },
        null,
        2,
      ) + '\n',
    );
    console.log(`Saved ${timelinePath} (${cues.length} motion-text cues)`);

    if (androidRec) {
      const aSizeMb = (fs.statSync(outAndroid).size / (1024 * 1024)).toFixed(2);
      console.log(`Saved ${outAndroid} (${aSizeMb} MB)`);
      compositeSideBySide(outMp4, outAndroid, outComposite);
      const cSizeMb = (fs.statSync(outComposite).size / (1024 * 1024)).toFixed(2);
      console.log(`Saved ${outComposite} (${cSizeMb} MB)`);
    }
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
