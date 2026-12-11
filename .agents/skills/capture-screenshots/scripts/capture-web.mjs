#!/usr/bin/env node
// Launches an isolated demo redstart-server against /tmp/redstart-demo + mock ACP agents
// and captures Web UI showcase screenshots (web-workspace.png, web-git-history.png, web-light.png)
// using headless Chrome DevTools Protocol (zero external npm dependencies; requires Node 22+).

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');

function parseArgs(argv) {
  const opts = {
    outDir: path.join(REPO_ROOT, 'assets', 'screenshots'),
    demoRoot: '/tmp/redstart-demo',
    port: 19123,
    keepServer: false,
    skipWeb: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--out-dir' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (a === '--demo-root' && argv[i + 1]) opts.demoRoot = path.resolve(argv[++i]);
    else if (a === '--port' && argv[i + 1]) opts.port = Number(argv[++i]);
    else if (a === '--keep-server') opts.keepServer = true;
    else if (a === '--skip-web') opts.skipWeb = true;
  }
  return opts;
}

function findServerBinary() {
  if (process.env.REDSTART_SERVER_BIN && fs.existsSync(process.env.REDSTART_SERVER_BIN)) {
    return process.env.REDSTART_SERVER_BIN;
  }
  const candidates = [
    path.join(REPO_ROOT, 'target/release/redstart-server'),
    path.join(REPO_ROOT, 'target/debug/redstart-server'),
    path.join(process.env.HOME || '', '.cargo/bin/redstart-server'),
  ];
  for (const p of candidates) {
    if (p && fs.existsSync(p)) return p;
  }
  throw new Error('redstart-server binary not found; run `cargo build --release -p redstart-server` first.');
}

function findChromeBinary() {
  const candidates = [
    process.env.CHROME_BIN,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    path.join(process.env.HOME || '', '.local/bin/google-chrome'),
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error('Chrome/Chromium binary not found; set CHROME_BIN.');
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

async function openCdpSession(chromeBin) {
  const userDataDir = '/tmp/redstart-chrome-cdp-profile';
  fs.rmSync(userDataDir, { recursive: true, force: true });
  const proc = spawn(chromeBin, [
    '--headless=new',
    '--disable-gpu',
    '--no-sandbox',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    '--window-size=1440,900',
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] });

  const wsUrl = await new Promise((resolve, reject) => {
    let stderr = '';
    const timer = setTimeout(() => reject(new Error(`Chrome CDP start timeout:\n${stderr}`)), 15000);
    proc.stderr.on('data', (chunk) => {
      stderr += chunk.toString();
      const m = stderr.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) {
        clearTimeout(timer);
        resolve(m[1]);
      }
    });
    proc.on('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`Chrome exited early (${code}):\n${stderr}`));
    });
  });

  const browserBase = wsUrl.replace(/^ws:/, 'http:').replace(/\/devtools\/browser\/.*$/, '');
  const targets = await (await fetch(`${browserBase}/json/list`)).json();
  const pageTarget = targets.find((t) => t.type === 'page') || targets[0];
  if (!pageTarget || !pageTarget.webSocketDebuggerUrl) {
    throw new Error('No Chrome page target found');
  }

  const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', rej, { once: true });
  });

  let seq = 1;
  const pending = new Map();
  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
      else resolve(msg.result);
    }
  });

  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = seq++;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });

  const evalJs = async (expression) => {
    const res = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    return res && res.result ? res.result.value : undefined;
  };

  const close = () => {
    try { ws.close(); } catch {}
    try { proc.kill('SIGTERM'); } catch {}
    try { fs.rmSync(userDataDir, { recursive: true, force: true }); } catch {}
  };

  return { send, evalJs, close };
}

async function captureWebScreenshots(baseUrl, outDir) {
  fs.mkdirSync(outDir, { recursive: true });
  const cdp = await openCdpSession(findChromeBinary());
  try {
    await cdp.send('Page.enable');
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 1440,
      height: 900,
      deviceScaleFactor: 2,
      mobile: false,
    });
    await cdp.send('Emulation.setEmulatedMedia', {
      features: [{ name: 'prefers-color-scheme', value: 'dark' }],
    });
    await cdp.send('Page.navigate', { url: `${baseUrl}/?nopair=1` });

    // Wait for session timeline + Git changes panel to finish hydrating.
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline) {
      const ready = await cdp.evalJs(`
        Boolean(
          document.querySelector('#rs-timeline .rs-agent-msg') &&
          document.querySelector('#rs-session-list .rs-session-row') &&
          document.querySelector('#rs-inspector-panel-changes .rs-git-row, #rs-inspector-panel-changes [data-path]')
        )
      `);
      if (ready) break;
      await sleep(250);
    }
    // Switch to All filter tab so all clean demo sessions are visible alongside Live indicators.
    await cdp.evalJs(`
      const allTab = document.querySelector('button[data-filter="recent"]');
      if (allTab) allTab.click();
    `);
    await sleep(300);
    // Scrub workstation hostname, default agent label, and display clean generic demo paths.
    await cdp.evalJs(`
      const h = document.querySelector('#rs-host-label .rs-host-label-text') || document.getElementById('rs-host-label');
      if (h) h.textContent = 'devbox';
      const c = document.getElementById('rs-topbar-cwd-text') || document.getElementById('rs-topbar-cwd');
      if (c) c.textContent = '~/projects/beacon-api';
      const wsCwd = document.getElementById('rs-ws-cwd');
      if (wsCwd) wsCwd.textContent = '~/projects/beacon-api';
      document.querySelectorAll('.rs-session-cwd-path bdi').forEach((el) => {
        if (el.textContent && el.textContent.includes('/projects/beacon-api')) {
          el.textContent = '~/projects/beacon-api';
        }
      });
      const firstChip = document.querySelector('#rs-agent-chips .rs-chip');
      if (firstChip && firstChip.textContent.trim() === 'python3') {
        firstChip.textContent = 'Antigravity';
      }
      const tl = document.getElementById('rs-timeline');
      if (tl) tl.scrollTop = tl.scrollHeight;
      localStorage.setItem('rs_pair_onboarded', '1');
      document.querySelectorAll('.rs-nudge-popover').forEach((n) => n.remove());
    `);
    await sleep(500);

    const snap = async (filename) => {
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      const dest = path.join(outDir, filename);
      fs.writeFileSync(dest, Buffer.from(data, 'base64'));
      console.log(`Captured ${dest}`);
    };

    await snap('web-workspace.png');

    // Switch inspector to Git History tab for SVG commit graph.
    await cdp.evalJs(`
      const btn = document.querySelector('#rs-inspector-tabs button[data-tab="history"]');
      if (btn) btn.click();
    `);
    await sleep(900);
    await snap('web-git-history.png');

    // Switch to Light theme and capture.
    await cdp.send('Emulation.setEmulatedMedia', {
      features: [{ name: 'prefers-color-scheme', value: 'light' }],
    });
    await cdp.evalJs(`
      document.documentElement.setAttribute('data-theme', 'light');
      const tl = document.getElementById('rs-timeline');
      if (tl) tl.scrollTop = tl.scrollHeight;
    `);
    await sleep(500);
    await snap('web-light.png');
  } finally {
    cdp.close();
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const setupScript = path.join(SCRIPT_DIR, 'setup-demo-env.sh');
  const mockAgent = path.join(SCRIPT_DIR, 'mock-acp-agent.py');
  execFileSync('bash', [setupScript, opts.demoRoot], { stdio: 'inherit' });

  const demoRepo = path.join(opts.demoRoot, 'projects', 'beacon-api');
  const demoHome = path.join(opts.demoRoot, 'home');
  const demoXdg = path.join(opts.demoRoot, 'xdg');
  const demoXdgConfig = path.join(opts.demoRoot, 'xdg-config');
  const demoBin = path.join(opts.demoRoot, 'bin');
  fs.mkdirSync(demoHome, { recursive: true });
  fs.mkdirSync(demoXdgConfig, { recursive: true });
  fs.mkdirSync(demoBin, { recursive: true });
  const tailscaleStub = path.join(demoBin, 'tailscale');
  fs.writeFileSync(tailscaleStub, '#!/usr/bin/env bash\nexit 1\n', { mode: 0o755 });
  const agyLauncher = path.join(opts.demoRoot, 'agy');
  fs.writeFileSync(
    agyLauncher,
    `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(mockAgent)} agy ${JSON.stringify(demoRepo)} "$@"\n`,
    { mode: 0o755 },
  );
  const serverBin = findServerBinary();
  const bindAddr = `127.0.0.1:${opts.port}`;
  const baseUrl = `http://${bindAddr}`;

  const server = spawn(serverBin, [
    '--bind', bindAddr,
    '--host-name', 'devbox',
    '--cwd', demoRepo,
    '--tailscale-auth', 'off',
    '--no-auto-discover',
    '--no-mdns',
    '--command', agyLauncher,
    '--agent', `claude:Claude Code=python3 ${mockAgent} claude ${demoRepo}`,
    '--agent', `qwen:Qwen Code=python3 ${mockAgent} qwen ${demoRepo}`,
  ], {
    env: {
      ...process.env,
      HOME: demoHome,
      PATH: `${demoBin}:${process.env.PATH || ''}`,
      XDG_DATA_HOME: demoXdg,
      XDG_CONFIG_HOME: demoXdgConfig,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });

  const cleanup = () => {
    try { server.kill('SIGTERM'); } catch {}
    if (!opts.keepServer) {
      fs.rmSync(opts.demoRoot, { recursive: true, force: true });
    }
  };
  process.on('SIGINT', () => { cleanup(); process.exit(0); });
  process.on('SIGTERM', () => { cleanup(); process.exit(0); });

  try {
    await waitForHealthz(baseUrl);
    if (!opts.skipWeb) {
      await captureWebScreenshots(baseUrl, opts.outDir);
    }
    if (opts.keepServer) {
      console.log(`\nDemo server running at ${baseUrl}`);
      console.log(`WebSocket URL for Android: ws://${bindAddr}/acp`);
      console.log(`Run: adb reverse tcp:${opts.port} tcp:${opts.port}`);
      console.log('Press Ctrl-C when finished capturing Android screenshots.');
      await new Promise(() => {});
    }
  } finally {
    if (!opts.keepServer) cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
