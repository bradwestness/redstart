#!/usr/bin/env node
// Choreographed Desktop Web promo recorder illustrating the difference between:
//   1) Switch Agent (mid-session handoff / remote agent tunnel — files stay on workstation)
//   2) Move to Host (peer-to-peer Worktree Teleport — commits + dirty WIP move to gpu-box)
//
// Emits `promo-web.mp4` (1440x900 @ 30fps) and `timeline.json` into `--out-dir`.

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { openPromoBrowser, sleep } from './promo-cdp.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');

function parseArgs(argv) {
  const opts = {
    demoRoot: '/tmp/redstart-promo-demo',
    outDir: '/tmp/redstart-switch-teleport-out',
    wsPort: 19123,
    gpuPort: 19124,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--demo-root' && argv[i + 1]) opts.demoRoot = path.resolve(argv[++i]);
    else if (a === '--out-dir' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (a === '--ws-port' && argv[i + 1]) opts.wsPort = Number(argv[++i]);
    else if (a === '--gpu-port' && argv[i + 1]) opts.gpuPort = Number(argv[++i]);
  }
  return opts;
}

function findServerBinary() {
  const found = ['target/debug/redstart-server', 'target/release/redstart-server']
    .map((rel) => path.join(REPO_ROOT, rel))
    .filter((p) => fs.existsSync(p))
    .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
  if (found.length) return found[0];
  throw new Error('redstart-server binary not found. Run `cargo build -p redstart-server` first.');
}

async function waitForHealth(baseUrl, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${baseUrl}/healthz`);
      if (res.ok) return;
    } catch {}
    await sleep(150);
  }
  throw new Error(`Timed out waiting for ${baseUrl}/healthz`);
}

async function postJson(baseUrl, pathname, body) {
  const res = await fetch(`${baseUrl}${pathname}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', Origin: baseUrl },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`POST ${baseUrl}${pathname} failed (${res.status}): ${await res.text()}`);
  return res.json();
}

function spawnHost(serverBin, { root, hostName, port, repoDir, mockAgent, primaryId, extraAgents }) {
  const primaryLauncher = path.join(root, primaryId);
  fs.writeFileSync(
    primaryLauncher,
    `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(mockAgent)} ${JSON.stringify(primaryId)} ${JSON.stringify(repoDir)} ${JSON.stringify(hostName)} "$@"\n`,
    { mode: 0o755 },
  );
  const args = [
    '--bind', `127.0.0.1:${port}`,
    '--host-name', hostName,
    '--cwd', repoDir,
    '--tailscale-auth', 'off',
    '--no-auto-discover',
    '--no-mdns',
    '--command', primaryLauncher,
  ];
  for (const a of extraAgents) {
    args.push('--agent', `${a.id}:${a.label}=python3 ${mockAgent} ${a.id} ${repoDir} ${hostName}`);
  }

  return spawn(serverBin, args, {
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      ...process.env,
      HOME: path.join(root, 'home'),
      XDG_DATA_HOME: path.join(root, 'xdg'),
      XDG_CONFIG_HOME: path.join(root, 'xdg-config'),
      PATH: `${path.join(root, 'bin')}:${process.env.PATH || ''}`,
      REDSTART_ALLOW_LOOPBACK_HOSTS: '1',
      REDSTART_DISABLE_UPDATE_CHECK: '1',
      REDSTART_TOKEN: '',
    },
  });
}

async function warmSession(baseUrl, agentId, sessionId, cwd) {
  await postJson(baseUrl, `/api/sessions/${encodeURIComponent(sessionId)}/open`, { agent: agentId, cwd });
}

async function installDisplayScrubber(browser) {
  await browser.evalJs(`(() => {
    if (!document.getElementById('rs-promo-hide-nudges')) {
      const st = document.createElement('style');
      st.id = 'rs-promo-hide-nudges';
      st.textContent = '#rs-nudge-card, .rs-nudge-card, #rs-update-banner, .rs-update-banner { display: none !important; }';
      document.head.appendChild(st);
    }
    const cleanText = (s) => s
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/[^\\s)\\"'\\x60]+\\.redstart-worktrees\\/[^\\s)\\"'\\x60]+/g, '~/worktrees/beacon-api')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/workstation\\/projects\\/beacon-api/g, '~/projects/beacon-api')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/gpu-box\\/projects\\/ml-worker/g, '~/projects/ml-worker')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/gpu-box\\/[^\\/\\s]+\\/redstart\\/[^\\/\\s]+\\/[^\\s)\\"'\\x60]+/g, '~/worktrees/beacon-api')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/[^\\s)\\"'\\x60]*/g, '~/projects/beacon-api')
      .replace(/~\\/projects\\/\\.redstart-worktrees\\/[^\\s)\\"'\\x60]+/g, '~/worktrees/beacon-api');
    let scrubbing = false;
    const scrub = () => {
      if (scrubbing) return;
      scrubbing = true;
      try {
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        let node;
        while ((node = walker.nextNode())) {
          const v = node.nodeValue;
          if (v && (v.includes('/tmp/redstart-promo-demo') || v.includes('.redstart-worktrees'))) {
            const next = cleanText(v);
            if (next !== v) node.nodeValue = next;
          }
        }
        const promptInput = document.getElementById('rs-prompt-input');
        if (promptInput && (promptInput.value.includes('/tmp/redstart-promo-demo') || promptInput.value.includes('.redstart-worktrees'))) {
          const next = cleanText(promptInput.value);
          if (next !== promptInput.value) promptInput.value = next;
        }
      } finally {
        scrubbing = false;
      }
    };
    scrub();
    if (!window.__rsPromoScrubber) {
      let scheduled = false;
      window.__rsPromoScrubber = new MutationObserver(() => {
        if (scheduled) return;
        scheduled = true;
        requestAnimationFrame(() => { scheduled = false; scrub(); });
      });
      window.__rsPromoScrubber.observe(document.body, { childList: true, subtree: true });
    }
  })()`);
}

async function clickChipByText(browser, containerSelector, needle, opts = {}) {
  const selector = await browser.evalJs(`(() => {
    const btns = [...document.querySelectorAll(${JSON.stringify(containerSelector + ' button')})];
    const idx = btns.findIndex((b) => (b.textContent || '').toLowerCase().includes(${JSON.stringify(needle.toLowerCase())}));
    if (idx < 0) return null;
    btns[idx].setAttribute('data-promo-target', '1');
    return ${JSON.stringify(containerSelector + ' button[data-promo-target="1"]')};
  })()`);
  if (!selector) {
    const seen = await browser.evalJs(
      `[...document.querySelectorAll(${JSON.stringify(containerSelector + ' button')})].map(b => b.textContent?.trim()).join(' | ')`,
    );
    throw new Error(`Could not find chip matching "${needle}" inside ${containerSelector} (seen: ${seen})`);
  }
  await browser.clickSmooth(selector, opts);
  await browser.evalJs(`document.querySelectorAll('[data-promo-target]').forEach((el) => el.removeAttribute('data-promo-target'))`);
}

async function prepareInitialWeb(browser, wsUrl) {
  await browser.send('Page.navigate', { url: `${wsUrl}/?nopair=1` });
  await browser.waitFor(
    `document.querySelector('#rs-timeline .rs-agent-msg') && ` +
      `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]') && ` +
      `document.getElementById('rs-handoff-btn') && document.getElementById('rs-teleport-btn')`,
    20000,
  );
  await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
  await browser.waitFor(`document.querySelector('#rs-session-list .rs-session-row[data-session-id="qwen-kv-quant"]')`, 15000);
  await installDisplayScrubber(browser);
  await sleep(600);
}

async function performScenes(browser, gpuPort) {
  const t0 = Date.now();
  const elapsed = () => +((Date.now() - t0) / 1000).toFixed(2);
  const cues = [];
  const startCue = (step, title, subtitle, accent) => {
    const c = { step, title, subtitle, accent, startSec: elapsed(), endSec: null };
    cues.push(c);
    return c;
  };

  console.log('[scene] 1: workstation start');
  // --- Scene 1: Starting workspace on workstation (3 dirty files) ---
  const c1 = startCue(
    '01',
    'Start on workstation (~/projects/beacon-api)',
    '3 uncommitted files ready — choose Switch agent or Move to host',
    '#f05a28',
  );
  await browser.installCursorOverlay();
  await sleep(1100);
  await browser.hoverSmooth('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]', 650);
  await sleep(700);
  await browser.hoverSmooth('#rs-handoff-btn', 550);
  await sleep(750);
  c1.endSec = elapsed();

  console.log('[scene] 2: switch agent');
  // --- Scene 2: Switch Agent (Remote Tunnel — Files Stay on workstation!) ---
  const c2 = startCue(
    '02',
    'Switch Agent — Files Stay Put on workstation',
    'Run Qwen Code remotely via gpu-box over a live tunnel',
    '#a855f7',
  );
  await browser.clickSmooth('#rs-handoff-btn', { moveMs: 320, pauseAfterMs: 400 });
  await browser.waitFor(
    `document.getElementById('rs-handoff-dialog')?.open && ` +
      `[...document.querySelectorAll('#rs-handoff-agents button')].some(b => (b.textContent || '').includes('gpu-box'))`,
    15000,
  );
  await installDisplayScrubber(browser);
  await sleep(1200);

  // Pick "Qwen Code · via gpu-box"
  await clickChipByText(browser, '#rs-handoff-agents', 'Qwen Code', { moveMs: 560, pauseAfterMs: 450 });
  const thumbWebSec = elapsed();
  await browser.typeSmooth(
    '#rs-handoff-note-input',
    'Add remaining_tokens helper to src/rate_limit.rs',
    26,
  );
  await sleep(700);

  // Submit handoff -> switches live to violet Qwen via gpu-box while files stay on workstation!
  await browser.clickSmooth('#rs-handoff-submit', { moveMs: 420, pauseAfterMs: 250 });
  await browser.waitFor(
    `!document.getElementById('rs-handoff-dialog')?.open && ` +
      `document.querySelector('#rs-timeline .rs-agent-msg') && ` +
      `(document.querySelector('#rs-timeline')?.textContent || '').includes('remaining_tokens') && ` +
      `!document.getElementById('rs-stop-btn')?.classList.contains('is-visible')`,
    25000,
  );
  await browser.waitFor(
    `(document.querySelector('#rs-inspector-panel-changes')?.textContent || '').includes('src/rate_limit.rs')`,
    12000,
  );
  await sleep(1800);
  c2.endSec = elapsed();

  console.log('[scene] 3: move to host');
  // --- Scene 3: Move to Host (P2P Worktree Teleport to gpu-box!) ---
  const c3 = startCue(
    '03',
    'Move to Host — Teleport Worktree to gpu-box',
    'Bundles commits, 4 dirty WIP files & checkpoints directly over Tailscale',
    '#f05a28',
  );
  await browser.clickSmooth('#rs-teleport-btn', { moveMs: 650, pauseAfterMs: 450 });
  await browser.waitFor(
    `document.getElementById('rs-teleport-dialog')?.open && ` +
      `[...document.querySelectorAll('#rs-teleport-hosts button')].some(b => (b.textContent || '').includes('gpu-box'))`,
    15000,
  );
  await installDisplayScrubber(browser);
  await sleep(1500);
  const thumbWeb2Sec = elapsed();
  await browser.hoverSmooth('#rs-teleport-submit', 520);
  await sleep(600);
  await browser.clickSmooth('#rs-teleport-submit', { moveMs: 180, pauseAfterMs: 250 });

  // Wait for browser jump onto gpu-box (:19124) with teleported worktree hydrated!
  await browser.waitFor(
    `location.port === ${JSON.stringify(String(gpuPort))} && ` +
      `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]') && ` +
      `(document.querySelector('#rs-inspector-panel-changes')?.textContent || '').includes('src/rate_limit.rs')`,
    25000,
  );
  await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
  await installDisplayScrubber(browser);
  await browser.installCursorOverlay();
  c3.endSec = elapsed();

  console.log('[scene] 4: gpu-box native');
  // --- Scene 4: Native Execution on gpu-box with All 4 Teleported Dirty Files ---
  const c4 = startCue(
    '04',
    'All 4 Dirty Files Live on gpu-box — Zero Git Push',
    'Continue natively on target hardware with seeded handoff context',
    '#a855f7',
  );
  await sleep(1400);
  // Highlight the 4 teleported files in Git Changes
  await browser.hoverSmooth('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]', 600);
  await sleep(900);

  // Send the pre-seeded handoff prompt (or fallback prompt if empty) natively on gpu-box!
  const hasDraft = await browser.evalJs(`Boolean((document.getElementById('rs-prompt-input')?.value || '').trim())`);
  if (!hasDraft) {
    await browser.typeSmooth('#rs-prompt-input', 'Verify all 4 teleported worktree files and run cargo test', 24);
    await sleep(260);
  }
  await browser.clickSmooth('#rs-send-btn', { moveMs: 560, pauseAfterMs: 220 });
  await browser.waitFor(
    `(document.querySelector('#rs-timeline')?.textContent || '').includes('teleported dirty files') && ` +
      `!document.getElementById('rs-stop-btn')?.classList.contains('is-visible')`,
    25000,
  );
  await sleep(2200);
  c4.endSec = elapsed();

  return { cues, thumbWebSec, thumbWeb2Sec };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(opts.outDir, { recursive: true });
  const serverBin = findServerBinary();
  const mockAgent = path.join(SCRIPT_DIR, 'mock-live-agent.py');

  execFileSync(path.join(SCRIPT_DIR, 'setup-demo-fleet.sh'), [opts.demoRoot], { stdio: 'inherit' });
  const wsRoot = path.join(opts.demoRoot, 'workstation');
  const gpuRoot = path.join(opts.demoRoot, 'gpu-box');
  const wsRepo = path.join(wsRoot, 'projects', 'beacon-api');
  const gpuRepo = path.join(gpuRoot, 'projects', 'ml-worker');
  const wsUrl = `http://127.0.0.1:${opts.wsPort}`;
  const gpuUrl = `http://127.0.0.1:${opts.gpuPort}`;

  const wsProc = spawnHost(serverBin, {
    root: wsRoot, hostName: 'workstation', port: opts.wsPort, repoDir: wsRepo, mockAgent,
    primaryId: 'agy',
    extraAgents: [
      { id: 'claude', label: 'Claude Code' },
      { id: 'codex', label: 'Codex' },
    ],
  });
  const gpuProc = spawnHost(serverBin, {
    root: gpuRoot, hostName: 'gpu-box', port: opts.gpuPort, repoDir: gpuRepo, mockAgent,
    primaryId: 'qwen',
    extraAgents: [
      { id: 'gemini', label: 'Gemini CLI' },
    ],
  });

  let browser = null;
  const cleanup = () => {
    try { browser?.close(); } catch {}
    for (const p of [wsProc, gpuProc]) { try { p.kill('SIGTERM'); } catch {} }
    try { fs.rmSync(opts.demoRoot, { recursive: true, force: true }); } catch {}
  };
  process.on('SIGINT', () => { cleanup(); process.exit(130); });
  process.on('SIGTERM', () => { cleanup(); process.exit(143); });

  try {
    await Promise.all([waitForHealth(wsUrl), waitForHealth(gpuUrl)]);
    const [wsManifest, gpuManifest] = await Promise.all([
      fetch(`${wsUrl}/api/host/manifest`).then((r) => r.json()),
      fetch(`${gpuUrl}/api/host/manifest`).then((r) => r.json()),
    ]);
    await postJson(wsUrl, '/api/fleet/peers', {
      name: 'gpu-box', host_id: gpuManifest.host_id, url: gpuUrl, enabled: true,
    });
    await postJson(gpuUrl, '/api/fleet/peers', {
      name: 'workstation', host_id: wsManifest.host_id, url: wsUrl, enabled: true,
    });
    await Promise.all([
      warmSession(wsUrl, 'agy', 'agy-rate-limiter', wsRepo),
      warmSession(gpuUrl, 'qwen', 'qwen-kv-quant', gpuRepo),
    ]);
    // Pre-sync remote peer agent catalog on workstation so Qwen Code · via gpu-box is ready immediately.
    await fetch(`${wsUrl}/api/fleet/launch-targets`).catch(() => null);

    browser = await openPromoBrowser({ width: 1440, height: 900, scale: 1 });
    await prepareInitialWeb(browser, wsUrl);

    const outWeb = path.join(opts.outDir, 'promo-web.mp4');
    console.log(`Recording Switch Agent vs. Move to Host demo -> ${outWeb} ...`);
    const webRec = await browser.startRecording(outWeb, { fps: 30 });
    const { cues, thumbWebSec, thumbWeb2Sec } = await performScenes(browser, opts.gpuPort);
    const stats = await webRec.stop();
    const sizeMb = (fs.statSync(outWeb).size / (1024 * 1024)).toFixed(2);
    console.log(`Saved ${outWeb} (${stats.durationSec}s, ${stats.frameCount} frames, ${sizeMb} MB)`);

    const timelinePath = path.join(opts.outDir, 'timeline.json');
    fs.writeFileSync(
      timelinePath,
      JSON.stringify(
        {
          scenario: 'switch-teleport',
          kicker: 'MULTI-HOST WORKFLOWS',
          title: 'Switch Agent vs. Move to Host',
          tagline: 'Keep Files Local Over a Tunnel — or Teleport Your Entire Worktree.',
          pills: ['Mid-Session Handoff', 'Remote Agent Tunnel', 'P2P Worktree Teleport', 'Zero Git Push'],
          outroHeadline: 'Right agent. Right machine. Zero git push.',
          thumbLine1: 'Switch Agent',
          thumbLine2: 'vs. Move Host.',
          thumbSubtitle: 'Remote Tunnel vs. P2P Worktree Teleport',
          thumbBadges: ['Files Stay Put', 'Teleport Dirty WIP'],
          thumbWebSec,
          thumbWeb2Sec,
          durationSec: stats.durationSec,
          cues,
        },
        null,
        2,
      ),
    );
    console.log(`Saved ${timelinePath}`);
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
