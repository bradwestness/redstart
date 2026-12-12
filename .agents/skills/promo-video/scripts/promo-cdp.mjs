// Zero-dependency Chrome CDP controller + 30fps real-time ffmpeg screencast recorder
// with a smooth virtual cursor & click-ripple overlay for Redstart promo recordings.

import { spawn } from 'node:child_process';
import fs from 'node:fs';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function findChromeBinary() {
  const candidates = [
    process.env.CHROME_BIN,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    `${process.env.HOME || ''}/.local/bin/google-chrome`,
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error('Chrome/Chromium binary not found; set CHROME_BIN.');
}

export async function openPromoBrowser({ width = 1440, height = 900, scale = 1 } = {}) {
  const chromeBin = findChromeBinary();
  const userDataDir = `/tmp/redstart-promo-chrome-${process.pid}`;
  fs.rmSync(userDataDir, { recursive: true, force: true });

  const proc = spawn(chromeBin, [
    '--headless=new',
    '--disable-gpu',
    '--no-sandbox',
    '--hide-scrollbars',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    `--window-size=${width},${height}`,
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
  if (!pageTarget?.webSocketDebuggerUrl) throw new Error('No Chrome page target found');

  const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
  await new Promise((res, rej) => {
    ws.addEventListener('open', res, { once: true });
    ws.addEventListener('error', rej, { once: true });
  });

  let seq = 1;
  const pending = new Map();
  const eventHandlers = new Map();

  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
      else resolve(msg.result);
    } else if (msg.method && eventHandlers.has(msg.method)) {
      for (const fn of eventHandlers.get(msg.method)) fn(msg.params || {});
    }
  });

  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = seq++;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });

  const on = (method, fn) => {
    if (!eventHandlers.has(method)) eventHandlers.set(method, new Set());
    eventHandlers.get(method).add(fn);
    return () => eventHandlers.get(method)?.delete(fn);
  };

  const evalJs = async (expression) => {
    const res = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (res.exceptionDetails) {
      throw new Error(res.exceptionDetails.text || 'JS eval error');
    }
    return res.result?.value;
  };

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', {
    width,
    height,
    deviceScaleFactor: scale,
    mobile: false,
  });
  await send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value: 'dark' }],
  });

  // Pre-seed demo localStorage flags, hide update nudges, and continuously scrub /tmp demo paths
  // on every document load (works seamlessly across cross-host jumps and HTMX inspector refreshes).
  await send('Page.addScriptToEvaluateOnNewDocument', {
    source: `
      try {
        localStorage.setItem('rs_pair_onboarded', '1');
        localStorage.setItem('rs_pref_nudges_disabled', '1');
        const installStyle = () => {
          if (!document.getElementById('rs-promo-hide-nudge')) {
            const st = document.createElement('style');
            st.id = 'rs-promo-hide-nudge';
            st.textContent = '#rs-nudge-popover, .rs-nudge-popover { display: none !important; }';
            (document.head || document.documentElement).appendChild(st);
          }
        };
        const scrub = () => {
          installStyle();
          for (const id of ['rs-ws-cwd', 'rs-topbar-cwd-text', 'rs-topbar-cwd']) {
            const el = document.getElementById(id);
            if (!el || !el.textContent) continue;
            if (el.textContent.includes('redstart-promo-demo')) {
              const cleaned = el.textContent.replace(/^.*redstart-promo-demo\\/[^/]+\\/projects\\//, '~/projects/');
              el.textContent = cleaned.includes('redstart-promo-demo')
                ? (location.port === '19124' ? '~/projects/ml-worker' : '~/projects/beacon-api')
                : cleaned;
            }
          }
        };
        window.addEventListener('DOMContentLoaded', () => {
          scrub();
          new MutationObserver(scrub).observe(document.body, {
            childList: true,
            subtree: true,
            characterData: true,
          });
        });
      } catch {}
    `,
  });

  let cursorX = Math.round(width * 0.5);
  let cursorY = Math.round(height * 0.5);

  const installCursorOverlay = async () => {
    await evalJs(`(() => {
      if (document.getElementById('rs-promo-cursor')) return;
      const st = document.createElement('style');
      st.id = 'rs-promo-cursor-style';
      st.textContent = \`
        #rs-promo-cursor {
          position: fixed; left: 0; top: 0; z-index: 999999; pointer-events: none;
          width: 20px; height: 20px; margin-left: -4px; margin-top: -2px;
          filter: drop-shadow(0 2px 6px rgba(0,0,0,0.55));
          transform: translate3d(${cursorX}px, ${cursorY}px, 0);
          will-change: transform;
        }
        .rs-promo-ripple {
          position: fixed; z-index: 999998; pointer-events: none;
          width: 34px; height: 34px; margin-left: -17px; margin-top: -17px;
          border-radius: 999px; border: 2px solid var(--rs-accent, #dd633a);
          background: rgba(var(--rs-accent-rgb, 221, 99, 58), 0.22);
          animation: rs-promo-pop 420ms cubic-bezier(0.2, 0.8, 0.2, 1) forwards;
        }
        @keyframes rs-promo-pop {
          0% { transform: scale(0.35); opacity: 0.95; }
          100% { transform: scale(1.65); opacity: 0; }
        }
      \`;
      document.head.appendChild(st);
      const el = document.createElement('div');
      el.id = 'rs-promo-cursor';
      el.innerHTML = '<svg viewBox="0 0 24 24" width="22" height="22"><path d="M5 3l14 9-6.2 1.7L9.8 20z" fill="#ffffff" stroke="#111827" stroke-width="1.6" stroke-linejoin="round"/></svg>';
      document.body.appendChild(el);
    })()`);
  };

  const moveCursorTo = async (tx, ty, durationMs = 480) => {
    await installCursorOverlay();
    const sx = cursorX;
    const sy = cursorY;
    const steps = Math.max(8, Math.round(durationMs / 24));
    for (let i = 1; i <= steps; i += 1) {
      const t = i / steps;
      const ease = t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
      const x = Math.round(sx + (tx - sx) * ease);
      const y = Math.round(sy + (ty - sy) * ease);
      await evalJs(`(() => {
        const c = document.getElementById('rs-promo-cursor');
        if (c) c.style.transform = 'translate3d(${x}px, ${y}px, 0)';
      })()`);
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
      await sleep(Math.round(durationMs / steps));
    }
    cursorX = tx;
    cursorY = ty;
  };

  const getCenter = async (selector) => evalJs(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) return null;
    return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
  })()`);

  const hoverSmooth = async (selector, durationMs = 480) => {
    const pt = await getCenter(selector);
    if (!pt) throw new Error(`Element not found or invisible: ${selector}`);
    await moveCursorTo(pt.x, pt.y, durationMs);
  };

  const clickSmooth = async (selector, { moveMs = 460, pauseAfterMs = 260 } = {}) => {
    const pt = await getCenter(selector);
    if (!pt) throw new Error(`Element not found or invisible: ${selector}`);
    await moveCursorTo(pt.x, pt.y, moveMs);
    await evalJs(`(() => {
      const r = document.createElement('div');
      r.className = 'rs-promo-ripple';
      r.style.left = '${pt.x}px';
      r.style.top = '${pt.y}px';
      document.body.appendChild(r);
      setTimeout(() => r.remove(), 460);
    })()`);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: pt.x, y: pt.y, button: 'left', clickCount: 1 });
    await sleep(55);
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: pt.x, y: pt.y, button: 'left', clickCount: 1 });
    if (pauseAfterMs > 0) await sleep(pauseAfterMs);
  };

  const typeSmooth = async (selector, text, charDelayMs = 34) => {
    await clickSmooth(selector, { moveMs: 420, pauseAfterMs: 140 });
    for (const ch of text) {
      await send('Input.insertText', { text: ch });
      await sleep(charDelayMs + (ch === ' ' ? 14 : 0));
    }
  };

  const waitFor = async (jsPredicate, timeoutMs = 20000, pollMs = 150) => {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      try {
        if (await evalJs(`Boolean(${jsPredicate})`)) return true;
      } catch {}
      await sleep(pollMs);
    }
    throw new Error(`Timed out waiting for condition: ${jsPredicate}`);
  };

  const startRecording = async (mp4Path, { fps = 30 } = {}) => {
    const ffmpeg = spawn('ffmpeg', [
      '-y',
      '-loglevel', 'error',
      '-f', 'image2pipe',
      '-vcodec', 'mjpeg',
      '-r', String(fps),
      '-i', '-',
      '-c:v', 'libx264',
      '-pix_fmt', 'yuv420p',
      '-crf', '17',
      '-preset', 'medium',
      '-movflags', '+faststart',
      mp4Path,
    ], { stdio: ['pipe', 'ignore', 'pipe'] });

    let ffmpegErr = '';
    ffmpeg.stderr.on('data', (c) => { ffmpegErr += c.toString(); });

    let latestFrame = null;
    let frameCount = 0;
    const unsub = on('Page.screencastFrame', (ev) => {
      latestFrame = Buffer.from(ev.data, 'base64');
      send('Page.screencastFrameAck', { sessionId: ev.sessionId }).catch(() => {});
    });

    await send('Page.startScreencast', {
      format: 'jpeg',
      quality: 92,
      maxWidth: width * scale,
      maxHeight: height * scale,
      everyNthFrame: 1,
    });

    // Wait for first frame so the MP4 starts with a rendered picture.
    const firstDeadline = Date.now() + 5000;
    while (!latestFrame && Date.now() < firstDeadline) await sleep(30);

    const frameMs = 1000 / fps;
    const startedAt = Date.now();
    const pump = () => {
      if (!latestFrame || ffmpeg.stdin.destroyed || !ffmpeg.stdin.writable) return;
      const target = Math.max(1, Math.floor((Date.now() - startedAt) / frameMs) + 1);
      while (frameCount < target) {
        ffmpeg.stdin.write(latestFrame);
        frameCount += 1;
      }
    };
    pump();
    const timer = setInterval(pump, Math.max(10, Math.floor(frameMs / 2)));

    return {
      stop: async () => {
        pump();
        clearInterval(timer);
        unsub();
        await send('Page.stopScreencast').catch(() => {});
        await new Promise((resolve, reject) => {
          ffmpeg.on('exit', (code) => {
            if (code === 0) resolve();
            else reject(new Error(`ffmpeg exited ${code}: ${ffmpegErr}`));
          });
          ffmpeg.stdin.end();
        });
        return { frameCount, durationSec: +(frameCount / fps).toFixed(1) };
      },
    };
  };

  const close = () => {
    try { ws.close(); } catch {}
    try { proc.kill('SIGTERM'); } catch {}
    try { fs.rmSync(userDataDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 }); } catch {}
  };

  return {
    send, evalJs, installCursorOverlay, moveCursorTo, hoverSmooth, clickSmooth, typeSmooth, waitFor, startRecording, close,
  };
}
