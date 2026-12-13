#!/usr/bin/env node
// Choreographed Desktop Web promo recorder for Redstart Private Shell (E2EE, Agent-Blind PTY):
//   1) Bottom-docked VS Code pane + real P-256 ECDH handshake + HISTFILE=<disabled>
//   2) Real MCP `suggest_terminal_command` -> Review bar -> Insert (never auto-executed)
//   3) Launch real full-screen `omp --no-session` TUI + live `Connected · omp` badge + 1-click Full Screen
//   4) Restore bottom pane -> Active-process close guard -> Quit `omp` -> `exit` auto-closes pane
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
    outDir: '/tmp/redstart-private-shell-out',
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
  const found = ['target/release/redstart-server', 'target/debug/redstart-server']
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
    headers: {
      'content-type': 'application/json',
      accept: 'application/json, text/event-stream',
      Origin: baseUrl,
    },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`POST ${baseUrl}${pathname} failed (${res.status}): ${await res.text()}`);
  return res.text();
}

function spawnHost(serverBin, { root, hostName, port, repoDir, mockAgent, primaryId, extraAgents }) {
  const primaryLauncher = path.join(root, primaryId);
  fs.writeFileSync(
    primaryLauncher,
    `#!/usr/bin/env bash\nexec python3 ${JSON.stringify(mockAgent)} ${JSON.stringify(primaryId)} ${JSON.stringify(repoDir)} ${JSON.stringify(hostName)} "$@"\n`,
    { mode: 0o755 },
  );
  const homeDir = path.join(root, 'home');
  fs.mkdirSync(homeDir, { recursive: true });
  // Privacy-safe, zero-noise interactive shell prompt inside the sandboxed HOME.
  fs.writeFileSync(
    path.join(homeDir, '.zshrc'),
    [
      'export PROMPT="%F{209}workstation%f:%F{81}~/projects/beacon-api%f $ "',
      'export RPROMPT=""',
      'export TERM="xterm-256color"',
      'unsetopt BEEP',
    ].join('\n') + '\n',
  );
  fs.writeFileSync(
    path.join(homeDir, '.bashrc'),
    'export PS1="\\[\\e[38;5;209m\\]workstation\\[\\e[0m\\]:\\[\\e[36m\\]~/projects/beacon-api\\[\\e[0m\\] $ "\n',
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
      HOME: homeDir,
      SHELL: fs.existsSync('/bin/zsh') ? '/bin/zsh' : '/bin/bash',
      XDG_DATA_HOME: path.join(root, 'xdg'),
      XDG_CONFIG_HOME: path.join(root, 'xdg-config'),
      PATH: `${path.join(root, 'bin')}:${process.env.PATH || ''}`,
      REDSTART_ALLOW_LOOPBACK_HOSTS: '1',
      REDSTART_DISABLE_UPDATE_CHECK: '1',
      REDSTART_TOKEN: '',
    },
  });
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
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/workstation\\/projects\\/beacon-api/g, '~/projects/beacon-api')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/gpu-box\\/projects\\/ml-worker/g, '~/projects/ml-worker')
      .replace(/(?:\\/private)?\\/tmp\\/redstart-promo-demo\\/[^\\s)\\"'\\x60]*/g, '~/projects/beacon-api');
    let scrubbing = false;
    const scrub = () => {
      if (scrubbing) return;
      scrubbing = true;
      try {
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        let node;
        while ((node = walker.nextNode())) {
          const v = node.nodeValue;
          if (v && v.includes('/tmp/redstart-promo-demo')) {
            const next = cleanText(v);
            if (next !== v) node.nodeValue = next;
          }
        }
      } finally {
        scrubbing = false;
      }
    };
    scrub();
    if (!window.__rsPromoScrubber) {
      window.__rsPromoScrubber = new MutationObserver(scrub);
      window.__rsPromoScrubber.observe(document.body, { childList: true, subtree: true, characterData: true });
    }
  })()`);
}

async function typeIntoTerminal(browser, text, charDelayMs = 42) {
  for (const ch of text) {
    await browser.send('Input.insertText', { text: ch });
    await sleep(charDelayMs);
  }
}

async function sendEnter(browser) {
  await browser.send('Input.dispatchKeyEvent', {
    type: 'keyDown',
    key: 'Enter',
    code: 'Enter',
    windowsVirtualKeyCode: 13,
  });
  await browser.send('Input.dispatchKeyEvent', {
    type: 'keyUp',
    key: 'Enter',
    code: 'Enter',
    windowsVirtualKeyCode: 13,
  });
}

async function sendCtrlKey(browser, keyChar, keyCode) {
  await browser.send('Input.dispatchKeyEvent', {
    type: 'keyDown',
    key: keyChar,
    code: `Key${keyChar.toUpperCase()}`,
    modifiers: 2,
    windowsVirtualKeyCode: keyCode,
  });
  await browser.send('Input.dispatchKeyEvent', {
    type: 'keyUp',
    key: keyChar,
    code: `Key${keyChar.toUpperCase()}`,
    modifiers: 2,
    windowsVirtualKeyCode: keyCode,
  });
}

async function triggerSuggestedCommandViaMcp(wsUrl, command, reason, cwd) {
  const res = await fetch(`${wsUrl}/mcp`, {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      accept: 'application/json, text/event-stream',
    },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 2,
      method: 'tools/call',
      params: {
        name: 'suggest_terminal_command',
        arguments: { command, reason, cwd },
      },
    }),
  });
  if (!res.ok) {
    throw new Error(`POST ${wsUrl}/mcp failed (${res.status}): ${await res.text()}`);
  }
  await res.text();
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(opts.outDir, { recursive: true });

  const serverBin = findServerBinary();
  const setupScript = path.join(SCRIPT_DIR, 'setup-demo-fleet.sh');
  const mockAgent = path.join(SCRIPT_DIR, 'mock-live-agent.py');

  execFileSync('bash', [setupScript, opts.demoRoot], { stdio: 'inherit' });

  const wsRoot = path.join(opts.demoRoot, 'workstation');
  const gpuRoot = path.join(opts.demoRoot, 'gpu-box');
  const wsRepo = path.join(wsRoot, 'projects', 'beacon-api');
  const gpuRepo = path.join(gpuRoot, 'projects', 'ml-worker');
  const wsUrl = `http://127.0.0.1:${opts.wsPort}`;
  const gpuUrl = `http://127.0.0.1:${opts.gpuPort}`;

  const children = [];
  let browser = null;
  let cleaned = false;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    if (browser) try { browser.close(); } catch {}
    for (const c of children) try { c.kill('SIGTERM'); } catch {}
    try { fs.rmSync(opts.demoRoot, { recursive: true, force: true }); } catch {}
  };
  process.on('SIGINT', () => { cleanup(); process.exit(130); });
  process.on('SIGTERM', () => { cleanup(); process.exit(143); });

  try {
    children.push(
      spawnHost(serverBin, {
        root: wsRoot,
        hostName: 'workstation',
        port: opts.wsPort,
        repoDir: wsRepo,
        mockAgent,
        primaryId: 'agy',
        extraAgents: [
          { id: 'claude', label: 'Claude Code' },
          { id: 'codex', label: 'Codex' },
        ],
      }),
    );
    children.push(
      spawnHost(serverBin, {
        root: gpuRoot,
        hostName: 'gpu-box',
        port: opts.gpuPort,
        repoDir: gpuRepo,
        mockAgent,
        primaryId: 'qwen',
        extraAgents: [{ id: 'gemini', label: 'Gemini CLI' }],
      }),
    );
    await Promise.all([waitForHealth(wsUrl), waitForHealth(gpuUrl)]);

    await postJson(wsUrl, '/api/fleet/peers', { name: 'gpu-box', url: gpuUrl, enabled: true });
    await postJson(gpuUrl, '/api/fleet/peers', { name: 'workstation', url: wsUrl, enabled: true });
    await postJson(wsUrl, `/api/sessions/agy-rate-limiter/open`, { agent: 'agy', cwd: wsRepo });
    await postJson(gpuUrl, `/api/sessions/qwen-kv-quant/open`, { agent: 'qwen', cwd: gpuRepo });

    browser = await openPromoBrowser({ width: 1440, height: 900, scale: 1 });
    await browser.send('Page.navigate', { url: `${wsUrl}/?nopair=1` });
    await browser.waitFor(
      `document.querySelector('#rs-timeline .rs-agent-msg') && ` +
        `document.querySelector('#rs-inspector-panel-changes .rs-file-row[data-preview-diff]') && ` +
        `document.getElementById('rs-pty-btn')`,
      20000,
    );
    await browser.evalJs(`document.querySelector('button[data-filter="recent"]')?.click()`);
    await browser.waitFor(
      `document.querySelector('#rs-session-list .rs-session-row[data-session-id="qwen-kv-quant"]')`,
      15000,
    );
    await installDisplayScrubber(browser);
    await browser.installCursorOverlay();
    await sleep(500);

    const outMp4 = path.join(opts.outDir, 'promo-web.mp4');
    console.log(`Recording Private Shell promo demo -> ${outMp4} ...`);
    const rec = await browser.startRecording(outMp4, { fps: 30 });
    const t0 = Date.now();
    const secNow = () => +((Date.now() - t0) / 1000).toFixed(2);
    const cues = [];
    const markCue = (step, title, subtitle, accent) => {
      if (cues.length) cues[cues.length - 1].endSec = secNow();
      cues.push({ step, title, subtitle, accent, startSec: secNow(), endSec: 0 });
    };

    // ── Beat 1: Bottom-Docked E2EE Private Shell + Zero Shell History ───────
    markCue(
      '01',
      'Bottom-Docked E2EE Private Shell',
      'P-256 ECDH + AES-256-GCM · Zero shell history · Chat & diffs stay visible',
      '#10b981',
    );
    await sleep(1100);
    await browser.clickSmooth('#rs-pty-btn', { moveMs: 650, pauseAfterMs: 350 });
    await browser.waitFor(
      `document.getElementById('rs-pty-status')?.dataset.state === 'connected'`,
      15000,
    );
    await sleep(1200);

    // Prove HISTFILE is disabled inside the live shell!
    await typeIntoTerminal(browser, 'printf "HISTFILE=%s\\n" "${HISTFILE:-<disabled>}"', 34);
    await sendEnter(browser);
    await sleep(1500);

    // ── Beat 2: One-Way Agent Command Suggestion (Human Review Bar) ─────────
    markCue(
      '02',
      'One-Way Agent Command Suggestions',
      'Agents propose secret/auth commands via MCP — never auto-executed',
      '#f97316',
    );
    await triggerSuggestedCommandViaMcp(
      wsUrl,
      'gh auth login --web',
      'Authenticate GitHub CLI privately (no shell history)',
      wsRepo,
    );
    await browser.waitFor(
      `document.querySelector('#rs-phone-bridge-toast button[data-run], #rs-pty-suggest-bar:not([hidden])')`,
      8000,
    );
    await sleep(1000);
    // Click Review on the live MCP toast to reveal the amber review bar inside Private Shell.
    const hasToastBtn = await browser.evalJs(
      `Boolean(document.querySelector('#rs-phone-bridge-toast button[data-run]'))`,
    );
    if (hasToastBtn) {
      await browser.clickSmooth('#rs-phone-bridge-toast button[data-run]', { moveMs: 600, pauseAfterMs: 400 });
    }
    await browser.waitFor(`!document.getElementById('rs-pty-suggest-bar')?.hidden`, 8000);
    await sleep(1400);
    const thumbDockedSec = secNow();

    // Click Insert (pastes without running!) -> pause -> Ctrl+U to clear line cleanly
    await browser.clickSmooth('#rs-pty-suggest-insert-btn', { moveMs: 550, pauseAfterMs: 500 });
    await sleep(1300);
    await sendCtrlKey(browser, 'u', 85);
    await sleep(500);

    // ── Beat 3: Launch Real Full-Screen Terminal App (`omp`) + Full Screen ──
    markCue(
      '03',
      'Full-Screen Interactive TUI Apps',
      'Launch real terminal apps (omp, vim, htop) with 1-click Full Screen',
      '#a855f7',
    );
    await typeIntoTerminal(browser, 'omp --no-session', 44);
    await sendEnter(browser);
    // Wait for encrypted PtyFrame::Activity to detect `omp` in the header!
    await browser.waitFor(
      `(document.getElementById('rs-pty-status')?.textContent || '').includes('omp')`,
      12000,
    ).catch(() => {});
    await sleep(2200);

    // Click Maximize -> Full Screen 1440x900!
    await browser.clickSmooth('#rs-pty-max-btn', { moveMs: 600, pauseAfterMs: 400 });
    await sleep(1600);
    // Type into omp's live TUI prompt to show interactive keystrokes over AES-256-GCM!
    await typeIntoTerminal(browser, 'Review src/rate_limit.rs for burst edge cases', 48);
    await sleep(1200);
    const thumbFullScreenSec = secNow();
    await sleep(900);

    // ── Beat 4: Active-Process Close Guard & Auto-Close on Exit ─────────────
    markCue(
      '04',
      'Running-Process Guard & Auto-Close',
      'Warns before terminating live jobs · Closes automatically on shell exit',
      '#38bdf8',
    );
    // Restore bottom-docked pane
    await browser.clickSmooth('#rs-pty-max-btn', { moveMs: 550, pauseAfterMs: 450 });
    await sleep(900);

    // Click Close while `omp` is running -> triggers the red close-confirmation bar!
    await browser.clickSmooth('#rs-pty-close-btn', { moveMs: 550, pauseAfterMs: 450 });
    await browser.waitFor(`!document.getElementById('rs-pty-close-confirm')?.hidden`, 6000).catch(() => {});
    await sleep(2100);

    // Click Keep running -> exit omp cleanly -> type `exit` -> auto-close!
    const confirmOpen = await browser.evalJs(`!document.getElementById('rs-pty-close-confirm')?.hidden`);
    if (confirmOpen) {
      await browser.clickSmooth('#rs-pty-close-keep-btn', { moveMs: 500, pauseAfterMs: 400 });
    }
    await sleep(400);
    // Exit omp cleanly via Ctrl+C twice (or /exit)
    await sendCtrlKey(browser, 'c', 67);
    await sleep(300);
    await sendCtrlKey(browser, 'c', 67);
    await sleep(1100);
    // Type `exit` + Enter to auto-close Private Shell cleanly
    await typeIntoTerminal(browser, 'exit', 65);
    await sendEnter(browser);
    await browser.waitFor(`document.getElementById('rs-pty-pane')?.hidden === true`, 8000).catch(() => {});
    await sleep(1300);

    if (cues.length) cues[cues.length - 1].endSec = secNow();

    const stats = await rec.stop();
    const timeline = {
      title: 'Redstart Private Shell',
      kicker: 'END-TO-END ENCRYPTED PTY',
      tagline: 'Agent-Blind Terminal. Full TUI Apps. Zero Shell History.',
      pills: [
        'P-256 ECDH + AES-256-GCM',
        'Bottom Dock & Full Screen',
        'Zero Shell History',
        'One-Way Suggestions',
      ],
      thumbLine1: 'Private Shell.',
      thumbLine2: 'Full E2EE PTY.',
      thumbSubtitle: 'Agent-Blind · Zero History · Full TUI Apps',
      thumbBadges: ['P-256 + AES-256-GCM', 'Full TUI Apps'],
      thumbWebSec: thumbDockedSec,
      thumbWeb2Sec: thumbFullScreenSec,
      outroHeadline: 'Keep your secrets local. Code from anywhere.',
      durationSec: stats.durationSec,
      cues,
    };
    fs.writeFileSync(path.join(opts.outDir, 'timeline.json'), JSON.stringify(timeline, null, 2));
    const sizeMb = (fs.statSync(outMp4).size / (1024 * 1024)).toFixed(2);
    console.log(`Saved ${outMp4} (${stats.durationSec}s, ${stats.frameCount} frames, ${sizeMb} MB)`);
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
