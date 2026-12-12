#!/usr/bin/env node
// Choreographed Hands-Free Mode promo video recorder for Redstart.
// Drives Desktop Web (`workstation` / `beacon-api`) and Android (`redstart_api36`)
// simultaneously, entering the real OLED Hands-Free Mode overlay (`HandsFreeModeOverlay`),
// pulsing its oscilloscope 1-to-1 with Brad's real synthesized voice RMS envelope,
// approving a live permission request by voice ("Allow once"), and emitting `timeline.json`
// with exact wall-clock `cues` AND `voiceCues` for speech captions + ducked audio mixing.

import { execFile, execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { openPromoBrowser, sleep } from './promo-cdp.mjs';
import {
  ANDROID_PKG,
  cleanupAndroidDemo,
  compositeSideBySide,
  dumpUiXml,
  ensureEmulator,
  findAdbBinary,
  parseUiNodes,
  prepareAndroidDemo,
  startAndroidRecording,
} from './promo-android.mjs';
const execFileAsync = promisify(execFile);
const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');
const ACTION_DEMO_VOICE = 'cc.westness.redstart.debug.DEMO_VOICE';

function parseArgs(argv) {
  const opts = {
    outDir: '/tmp/redstart-hands-free-out',
    demoRoot: '/tmp/redstart-promo-demo',
    wsPort: 19123,
    gpuPort: 19124,
    voiceDir: '',
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--out-dir' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (a === '--demo-root' && argv[i + 1]) opts.demoRoot = path.resolve(argv[++i]);
    else if (a === '--ws-port' && argv[i + 1]) opts.wsPort = Number(argv[++i]);
    else if (a === '--gpu-port' && argv[i + 1]) opts.gpuPort = Number(argv[++i]);
    else if (a === '--voice-dir' && argv[i + 1]) opts.voiceDir = path.resolve(argv[++i]);
  }
  if (!opts.voiceDir) opts.voiceDir = path.join(opts.outDir, 'voice');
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

async function postJson(baseUrl, route, body) {
  const res = await fetch(`${baseUrl}${route}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: baseUrl },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`POST ${baseUrl}${route} -> ${res.status}: ${await res.text()}`);
  return res.json();
}

function spawnHost(serverBin, { root, hostName, port, repoDir, mockAgent, primaryId, extraAgents }) {
  const writeLauncher = (id) => {
    const p = path.join(root, id);
    fs.writeFileSync(
      p,
      `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(mockAgent)} ${id} ${JSON.stringify(repoDir)} ${hostName} "$@"\n`,
      { mode: 0o755 },
    );
    return p;
  };
  const args = [
    '--bind', `127.0.0.1:${port}`,
    '--host-name', hostName,
    '--cwd', repoDir,
    '--tailscale-auth', 'off',
    '--no-auto-discover',
    '--no-mdns',
    '--command', writeLauncher(primaryId),
  ];
  for (const ag of extraAgents) {
    args.push('--agent', `${ag.id}=${writeLauncher(ag.id)}`, '--agent-label', `${ag.id}=${ag.label}`);
  }
  return spawn(serverBin, args, {
    stdio: 'ignore',
    env: {
      ...process.env,
      HOME: path.join(root, 'home'),
      PATH: `${path.join(root, 'bin')}:${process.env.PATH}`,
      XDG_DATA_HOME: path.join(root, 'xdg'),
      XDG_CONFIG_HOME: path.join(root, 'xdg-config'),
    },
  });
}

const shQuote = (s) => `'${String(s).replace(/'/g, `'\\''`)}'`;

async function sendDemoVoice(adb, serial, cmd, extras = {}) {
  const parts = ['am', 'broadcast', '-a', ACTION_DEMO_VOICE, '-p', ANDROID_PKG, '--es', 'cmd', shQuote(cmd)];
  if (extras.durationMs != null) parts.push('--ei', 'duration_ms', String(extras.durationMs));
  if (extras.transcript != null) parts.push('--es', 'transcript', shQuote(extras.transcript));
  if (extras.rmsCsv != null) parts.push('--es', 'rms_csv', shQuote(extras.rmsCsv));
  await execFileAsync(adb, ['-s', serial, 'shell', parts.join(' ')], { maxBuffer: 4 * 1024 * 1024 });
}

function ensureVoiceManifest(voiceDir) {
  const manifestPath = path.join(voiceDir, 'voice-manifest.json');
  if (!fs.existsSync(manifestPath)) {
    const bradDir = process.env.BRAD_VOICE_DIR || path.join(process.env.HOME || '', '.omp/agent/skills/brad-voice');
    console.log('Synthesizing Hands-Free dialogue via brad-voice...');
    execFileSync(
      'uv',
      ['--directory', bradDir, 'run', 'python', path.join(SCRIPT_DIR, 'generate-voice-lines.py'), '--out-dir', voiceDir],
      { stdio: 'inherit' },
    );
  }
  const items = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  return Object.fromEntries(items.map((x) => [x.id, x]));
}

async function performHandsFreeScenes(browser, android, lines, recStartMs) {
  const cues = [];
  const voiceCues = [];
  const nowSec = () => +((Date.now() - recStartMs) / 1000).toFixed(2);
  const markCue = (step, title, subtitle, accent) => {
    const t = nowSec();
    if (cues.length > 0 && cues[cues.length - 1].endSec == null) {
      cues[cues.length - 1].endSec = Math.max(cues[cues.length - 1].startSec + 1.5, +(t - 0.35).toFixed(2));
    }
    cues.push({ step, title, subtitle, accent, startSec: t, endSec: null });
  };

  // ── Scene 1: Enter Hands-Free OLED Voice Mode on Android ──
  markCue('01', 'Swipe Up for Hands-Free Mode', 'Glanceable OLED waveform — pauses car audio over Bluetooth', '#f05a28');
  await sleep(1600);
  console.log('  [Android] Entering Hands-Free Mode...');
  await sendDemoVoice(android.adb, android.serial, 'enter');
  await sleep(1700);

  // ── Scene 2: Speak a Coding Prompt (Brad's voice -> live oscilloscope -> Desktop Web!) ──
  markCue('02', 'Speak Your Prompt Eyes-Free', 'Real-time voice loop syncs edits & plans straight to your host', '#f05a28');
  const beforeWsMsgs = await browser.evalJs(`document.querySelectorAll('#rs-timeline .rs-agent-msg').length`);
  const promptLine = lines.user_prompt;
  const promptStart = nowSec();
  console.log(`  [Voice -> Android] Brad speaks prompt (${promptLine.durationSec}s)...`);
  await sendDemoVoice(android.adb, android.serial, 'listen', {
    durationMs: promptLine.durationMs,
    transcript: promptLine.transcript,
    rmsCsv: promptLine.rmsCsv,
  });
  voiceCues.push({
    id: promptLine.id,
    speaker: 'you',
    caption: promptLine.caption,
    wavPath: promptLine.wavPath,
    startSec: promptStart,
    durationSec: promptLine.durationSec,
  });
  await sleep(promptLine.durationMs + 450);

  // Wait for Desktop Web to receive the spoken prompt & hit the live permission card!
  await browser.waitFor(`document.querySelector('.rs-perm-card button')`, 15000);
  await sleep(850);

  // ── Scene 3: Redstart Reads Permission Aloud -> Brad Approves by Voice! ──
  markCue('03', 'Approve Commands by Voice', 'Redstart reads permission prompts aloud with voice safety checks', '#f05a28');
  const permLine = lines.agent_perm;
  const permStart = nowSec();
  console.log(`  [Voice -> Android] Redstart speaks permission request (${permLine.durationSec}s)...`);
  await sendDemoVoice(android.adb, android.serial, 'speak', { durationMs: permLine.durationMs });
  voiceCues.push({
    id: permLine.id,
    speaker: 'redstart',
    caption: permLine.caption,
    wavPath: permLine.wavPath,
    startSec: permStart,
    durationSec: permLine.durationSec,
  });
  await sleep(permLine.durationMs + 500);

  const approveLine = lines.user_approve;
  const approveStart = nowSec();
  console.log(`  [Voice -> Android] Brad says "Allow once" (${approveLine.durationSec}s)...`);
  await sendDemoVoice(android.adb, android.serial, 'listen', {
    durationMs: approveLine.durationMs,
    transcript: approveLine.transcript,
    rmsCsv: approveLine.rmsCsv,
  });
  voiceCues.push({
    id: approveLine.id,
    speaker: 'you',
    caption: approveLine.caption,
    wavPath: approveLine.wavPath,
    startSec: approveStart,
    durationSec: approveLine.durationSec,
  });
  await sleep(approveLine.durationMs + 350);

  // Wait for Desktop Web permission card to resolve & agent turn to finish streaming!
  await browser.waitFor(`!document.querySelector('.rs-perm-card button')`, 15000);
  await browser.waitFor(
    `document.querySelectorAll('#rs-timeline .rs-agent-msg').length > ${beforeWsMsgs} && ` +
      `!document.getElementById('rs-stop-btn')?.classList.contains('is-visible')`,
    22000,
  );
  await sleep(500);

  // ── Scene 4: Spoken Summary + Exit Back to Full Synced Timeline ──
  markCue('04', 'Spoken Summary & Instant Handoff', 'Exit Hands-Free Mode to inspect diffs & auto-resume music', '#a855f7');
  const doneLine = lines.agent_done;
  const doneStart = nowSec();
  console.log(`  [Voice -> Android] Redstart speaks summary (${doneLine.durationSec}s)...`);
  await sendDemoVoice(android.adb, android.serial, 'speak', { durationMs: doneLine.durationMs });
  voiceCues.push({
    id: doneLine.id,
    speaker: 'redstart',
    caption: doneLine.caption,
    wavPath: doneLine.wavPath,
    startSec: doneStart,
    durationSec: doneLine.durationSec,
  });
  await sleep(doneLine.durationMs + 700);

  // Dismiss Hands-Free overlay back to the live timeline showing the completed Rust diff on both devices!
  console.log('  [Android] Exiting Hands-Free Mode back to live timeline...');
  await sendDemoVoice(android.adb, android.serial, 'exit');
  await sleep(2200);

  if (cues.length > 0 && cues[cues.length - 1].endSec == null) {
    cues[cues.length - 1].endSec = nowSec();
  }
  return { cues, voiceCues };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(opts.outDir, { recursive: true });
  const lines = ensureVoiceManifest(opts.voiceDir);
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
    extraAgents: [{ id: 'omp', label: 'OMP' }],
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

    const adb = findAdbBinary();
    emu = await ensureEmulator(adb);
    await prepareAndroidDemo(adb, emu.serial, {
      repoRoot: REPO_ROOT,
      wsPort: opts.wsPort,
      gpuPort: opts.gpuPort,
      wsRepo,
      gpuRepo,
    });
    // Grant RECORD_AUDIO so `enterHandsFreeMode()` succeeds cleanly on Android 16.
    try {
      execFileSync(adb, ['-s', emu.serial, 'shell', 'pm', 'grant', ANDROID_PKG, 'android.permission.RECORD_AUDIO'], { stdio: 'ignore' });
    } catch {}
    android = { adb, serial: emu.serial };

    browser = await openPromoBrowser({ width: 1440, height: 900, scale: 1 });
    await browser.send('Page.navigate', { url: `${wsUrl}/?nopair=1` });
    await browser.waitFor(
      `document.querySelector('#rs-timeline .rs-agent-msg') && ` +
        `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]')`,
      20000,
    );
    await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
    await sleep(600);

    const outMp4 = path.join(opts.outDir, 'promo-web.mp4');
    const outAndroid = path.join(opts.outDir, 'promo-android.mp4');
    const outComposite = path.join(opts.outDir, 'promo-side-by-side.mp4');
    console.log(`Recording Hands-Free Mode demo -> ${outMp4} + ${outAndroid} ...`);

    const recStartMs = Date.now();
    const rec = await browser.startRecording(outMp4, { fps: 30 });
    androidRec = startAndroidRecording(android.adb, android.serial, outAndroid);
    const { cues, voiceCues } = await performHandsFreeScenes(browser, android, lines, recStartMs);
    const [stats] = await Promise.all([rec.stop(), androidRec.stop()]);

    const timelinePath = path.join(opts.outDir, 'timeline.json');
    fs.writeFileSync(
      timelinePath,
      JSON.stringify(
        {
          scenario: 'hands-free',
          durationSec: stats.durationSec,
          hasAndroid: true,
          kicker: 'HANDS-FREE VOICE MODE',
          title: 'Redstart Hands-Free',
          tagline: 'Code by Voice. Eyes Free. Over Your Tailnet.',
          pills: ['OLED Voice Loop', 'Voice Permissions', 'Bluetooth Auto-Pause', 'Live Desktop Sync'],
          outroHeadline: 'Keep your hands free. Keep your agents local.',
          thumbLine1: 'Code by Voice.',
          thumbLine2: 'Hands Free.',
          thumbSubtitle: 'OLED Voice Mode · Live Sync Over Tailscale',
          thumbWebSec: 18.0,
          thumbAndroidSec: 7.5,
          cues,
          voiceCues,
        },
        null,
        2,
      ) + '\n',
    );
    compositeSideBySide(outMp4, outAndroid, outComposite);
    console.log(`Saved ${outMp4} (${stats.durationSec}s), ${outAndroid}, ${outComposite}, ${timelinePath}`);
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
