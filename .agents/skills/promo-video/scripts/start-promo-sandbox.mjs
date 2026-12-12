#!/usr/bin/env node
// Launches a two-host isolated Redstart sandbox for live promo video screen recordings:
//   - workstation (127.0.0.1:19123) -> Rust `beacon-api` (agy, claude, codex)
//   - gpu-box     (127.0.0.1:19124) -> Python `ml-worker` (qwen, omp, gemini)
// Automatically peers both hosts bidirectionally, warms their initial sessions, and
// configures `adb reverse` when an Android emulator/device is attached.

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');

function parseArgs(argv) {
  const opts = {
    demoRoot: '/tmp/redstart-promo-demo',
    wsPort: 19123,
    gpuPort: 19124,
    keepFiles: false,
    smokeTest: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--demo-root' && argv[i + 1]) opts.demoRoot = path.resolve(argv[++i]);
    else if (a === '--ws-port' && argv[i + 1]) opts.wsPort = Number(argv[++i]);
    else if (a === '--gpu-port' && argv[i + 1]) opts.gpuPort = Number(argv[++i]);
    else if (a === '--keep-files') opts.keepFiles = true;
    else if (a === '--smoke-test') opts.smokeTest = true;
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

function findAdbBinary() {
  const candidates = [
    process.env.ADB_BIN,
    '/opt/homebrew/share/android-commandlinetools/platform-tools/adb',
    'adb',
  ].filter(Boolean);
  for (const c of candidates) {
    try {
      execFileSync(c, ['version'], { stdio: 'ignore' });
      return c;
    } catch {}
  }
  return null;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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
  if (!res.ok) {
    const txt = await res.text().catch(() => '');
    throw new Error(`POST ${baseUrl}${pathname} failed (${res.status}): ${txt}`);
  }
  return res.json();
}

function writeLauncher(filePath, mockAgent, agentKind, repoDir, hostProfile) {
  fs.writeFileSync(
    filePath,
    `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(mockAgent)} ${JSON.stringify(agentKind)} ${JSON.stringify(repoDir)} ${JSON.stringify(hostProfile)} "$@"\n`,
    { mode: 0o755 },
  );
}

function spawnDemoHost(serverBin, cfg) {
  const primaryLauncher = path.join(cfg.root, cfg.primaryAgent.id);
  writeLauncher(primaryLauncher, cfg.mockAgent, cfg.primaryAgent.id, cfg.repoDir, cfg.hostName);

  const args = [
    '--bind', `127.0.0.1:${cfg.port}`,
    '--host-name', cfg.hostName,
    '--cwd', cfg.repoDir,
    '--tailscale-auth', 'off',
    '--no-auto-discover',
    '--no-mdns',
    '--command', primaryLauncher,
  ];
  for (const agent of cfg.extraAgents) {
    args.push(
      '--agent',
      `${agent.id}:${agent.label}=python3 ${cfg.mockAgent} ${agent.id} ${cfg.repoDir} ${cfg.hostName}`,
    );
  }

  const proc = spawn(serverBin, args, {
    env: {
      ...process.env,
      HOME: path.join(cfg.root, 'home'),
      PATH: `${path.join(cfg.root, 'bin')}:${process.env.PATH || ''}`,
      XDG_DATA_HOME: path.join(cfg.root, 'xdg'),
      XDG_CONFIG_HOME: path.join(cfg.root, 'xdg-config'),
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  proc.stderr.on('data', (chunk) => {
    const text = chunk.toString();
    if (process.env.PROMO_VERBOSE === '1') process.stderr.write(`[${cfg.hostName}] ${text}`);
  });
  return proc;
}

function setupAdbReverse(adbBin, ports) {
  if (!adbBin) return false;
  try {
    const out = execFileSync(adbBin, ['devices'], { encoding: 'utf8' });
    const hasDevice = out.split('\n').some((l) => /\tdevice\b/.test(l));
    if (!hasDevice) return false;
    for (const p of ports) {
      execFileSync(adbBin, ['reverse', `tcp:${p}`, `tcp:${p}`], { stdio: 'ignore' });
    }
    return true;
  } catch {
    return false;
  }
}

function teardownAdbReverse(adbBin, ports) {
  if (!adbBin) return;
  for (const p of ports) {
    try { execFileSync(adbBin, ['reverse', '--remove', `tcp:${p}`], { stdio: 'ignore' }); } catch {}
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const setupScript = path.join(SCRIPT_DIR, 'setup-demo-fleet.sh');
  const mockAgent = path.join(SCRIPT_DIR, 'mock-live-agent.py');
  const serverBin = findServerBinary();
  const adbBin = findAdbBinary();

  execFileSync('bash', [setupScript, opts.demoRoot], { stdio: 'inherit' });

  const wsUrl = `http://127.0.0.1:${opts.wsPort}`;
  const gpuUrl = `http://127.0.0.1:${opts.gpuPort}`;
  const wsRepo = path.join(opts.demoRoot, 'workstation', 'projects', 'beacon-api');
  const gpuRepo = path.join(opts.demoRoot, 'gpu-box', 'projects', 'ml-worker');

  const wsProc = spawnDemoHost(serverBin, {
    root: path.join(opts.demoRoot, 'workstation'),
    hostName: 'workstation',
    port: opts.wsPort,
    repoDir: wsRepo,
    mockAgent,
    primaryAgent: { id: 'agy', label: 'Antigravity' },
    extraAgents: [
      { id: 'claude', label: 'Claude Code' },
      { id: 'codex', label: 'Codex' },
    ],
  });

  const gpuProc = spawnDemoHost(serverBin, {
    root: path.join(opts.demoRoot, 'gpu-box'),
    hostName: 'gpu-box',
    port: opts.gpuPort,
    repoDir: gpuRepo,
    mockAgent,
    primaryAgent: { id: 'qwen', label: 'Qwen Code' },
    extraAgents: [
      { id: 'omp', label: 'OMP' },
      { id: 'gemini', label: 'Gemini CLI' },
    ],
  });

  let adbReversed = false;
  const cleanup = () => {
    try { wsProc.kill('SIGTERM'); } catch {}
    try { gpuProc.kill('SIGTERM'); } catch {}
    if (adbReversed) teardownAdbReverse(adbBin, [opts.wsPort, opts.gpuPort]);
    if (!opts.keepFiles) {
      fs.rmSync(opts.demoRoot, { recursive: true, force: true });
    }
  };
  process.on('SIGINT', () => { cleanup(); process.exit(0); });
  process.on('SIGTERM', () => { cleanup(); process.exit(0); });

  try {
    await Promise.all([waitForHealthz(wsUrl), waitForHealthz(gpuUrl)]);

    // Peer both sandbox hosts bidirectionally so Unified Menu, host jumping,
    // remote-agent sessions, and worktree teleport all work natively.
    await Promise.all([
      postJson(wsUrl, '/api/fleet/peers', { name: 'gpu-box', url: gpuUrl }),
      postJson(gpuUrl, '/api/fleet/peers', { name: 'workstation', url: wsUrl }),
    ]);

    // Warm one rich curated session per host so timelines & Unified Menu populate immediately.
    await Promise.all([
      postJson(wsUrl, '/api/sessions/agy-rate-limiter/open', { agent: 'agy', cwd: wsRepo }),
      postJson(gpuUrl, '/api/sessions/qwen-kv-quant/open', { agent: 'qwen', cwd: gpuRepo }),
    ]);

    adbReversed = setupAdbReverse(adbBin, [opts.wsPort, opts.gpuPort]);

    if (opts.smokeTest) {
      const fleetRes = await fetch(`${wsUrl}/api/fleet/sessions?limit=20`);
      if (!fleetRes.ok) throw new Error(`/api/fleet/sessions failed (${fleetRes.status})`);
      const fleet = await fleetRes.json();
      const hosts = [...new Set((fleet.sessions || []).map((s) => s.host_name))];
      console.log(`SMOKE OK: fleet hosts=${JSON.stringify(hosts)} sessions=${(fleet.sessions || []).length} adbReversed=${adbReversed}`);
      return;
    }

    console.log('\nRedstart Two-Host Promo Sandbox Ready');
    console.log('────────────────────────────────────────────────────────────────');
    console.log(`  Host 1 (workstation): ${wsUrl}   [beacon-api | agy, claude, codex]`);
    console.log(`  Host 2 (gpu-box):     ${gpuUrl}   [ml-worker  | qwen, omp, gemini]`);
    console.log(`  Android WS URLs:      ws://127.0.0.1:${opts.wsPort}/acp  &  ws://127.0.0.1:${opts.gpuPort}/acp`);
    console.log(`  adb reverse:          ${adbReversed ? 'ACTIVE (ports forwarded to device/emulator)' : `not attached yet — run: adb reverse tcp:${opts.wsPort} tcp:${opts.wsPort} && adb reverse tcp:${opts.gpuPort} tcp:${opts.gpuPort}`}`);
    console.log('\nInteractive mock triggers (type from Web or Android):');
    console.log('  • Include "add", "edit", "fix", or "refactor" -> applies a real live diff in Git Changes');
    console.log('  • Include "test", "run", "approve", or "deploy" -> triggers a real cross-device permission card');
    console.log('\nRecording tips:');
    console.log('  • Android (native H.264): adb shell screenrecord /sdcard/promo.mp4   (Ctrl-C then: adb pull /sdcard/promo.mp4)');
    console.log('  • Press Ctrl-C here when done to stop both servers and clean up /tmp/redstart-promo-demo.\n');

    await new Promise(() => {});
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
