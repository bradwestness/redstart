#!/usr/bin/env node
// Renders a crisp 1280x720 YouTube thumbnail (`youtube-thumbnail.png`) compositing
// real frames from `promo-web.mp4` and `promo-android.mp4` with Redstart studio branding.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { openPromoBrowser, sleep } from './promo-cdp.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');

function escapeHtml(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function fileToDataUri(filePath) {
  if (!filePath || !fs.existsSync(filePath)) return '';
  return `data:image/png;base64,${fs.readFileSync(filePath).toString('base64')}`;
}

function probeDurationSec(filePath) {
  const out = execFileSync(
    'ffprobe',
    ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=noprint_wrappers=1:nokey=1', filePath],
    { encoding: 'utf8' },
  ).trim();
  return Number.parseFloat(out) || 10;
}

function extractFrame(mp4Path, sec, outPng) {
  execFileSync(
    'ffmpeg',
    ['-y', '-loglevel', 'error', '-ss', String(sec.toFixed(2)), '-i', mp4Path, '-vframes', '1', outPng],
    { stdio: 'ignore' },
  );
}

function buildThumbnailHtml({
  iconUri,
  webUri,
  web2Uri = '',
  androidUri,
  line1,
  line2,
  subtitle,
  badges,
}) {
  const badgesHtml = badges
    .map((b, i) => `<span class="badge ${i === 0 ? 'b-ember' : 'b-violet'}">${escapeHtml(b)}</span>`)
    .join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 1280px; height: 720px; overflow: hidden;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "Inter", "Segoe UI", sans-serif;
      -webkit-font-smoothing: antialiased;
      color: #f4f7fc;
      background:
        radial-gradient(680px 520px at 16% 20%, rgba(240, 90, 40, 0.28), transparent 64%),
        radial-gradient(720px 560px at 84% 78%, rgba(168, 85, 247, 0.30), transparent 64%),
        linear-gradient(140deg, #090c12 0%, #111623 52%, #0c1018 100%);
      position: relative;
    }
    .grid {
      position: absolute; inset: 0;
      background-image: radial-gradient(rgba(255,255,255,0.065) 1px, transparent 1px);
      background-size: 28px 28px;
      mask-image: radial-gradient(circle at 38% 50%, black 25%, transparent 88%);
    }
    .left {
      position: absolute; left: 56px; top: 0; bottom: 0; width: 515px;
      display: flex; flex-direction: column; justify-content: center; gap: 22px;
      z-index: 4;
    }
    .brand {
      display: inline-flex; align-items: center; gap: 14px;
    }
    .brand-icon {
      width: 54px; height: 54px; border-radius: 14px;
      box-shadow: 0 12px 32px rgba(240, 90, 40, 0.36);
      border: 1px solid rgba(255,255,255,0.16);
    }
    .brand-name {
      font-size: 26px; font-weight: 750; letter-spacing: 0.14em; text-transform: uppercase;
      color: #ff9a76;
    }
    h1 {
      font-size: 68px; font-weight: 800; line-height: 1.02; letter-spacing: -0.038em;
      color: #ffffff;
    }
    h1 .accent {
      display: block;
      background: linear-gradient(95deg, #ff7849 0%, #f05a28 38%, #c084fc 100%);
      -webkit-background-clip: text; -webkit-text-fill-color: transparent;
    }
    .sub {
      font-size: 24px; font-weight: 500; color: #c4cee2; line-height: 1.32;
      letter-spacing: -0.01em;
    }
    .badges { display: flex; gap: 12px; flex-wrap: wrap; margin-top: 6px; }
    .badge {
      padding: 10px 18px; border-radius: 999px; font-size: 16px; font-weight: 650;
      color: #ffffff; background: rgba(255,255,255,0.07);
      border: 1px solid rgba(255,255,255,0.16);
    }
    .b-ember { border-color: rgba(240, 90, 40, 0.55); background: rgba(240, 90, 40, 0.16); }
    .b-violet { border-color: rgba(168, 85, 247, 0.55); background: rgba(168, 85, 247, 0.16); }

    .stage {
      position: absolute; right: 0; top: 0; bottom: 0; width: 730px;
      z-index: 2;
    }
    .web-shot {
      position: absolute; left: 16px; top: 58px; width: 690px;
      border-radius: 16px; overflow: hidden;
      border: 2px solid rgba(255, 255, 255, 0.18);
      box-shadow: 0 34px 90px rgba(0, 0, 0, 0.72), 0 0 50px rgba(240, 90, 40, 0.20);
      transform: perspective(1200px) rotateY(-6deg) rotateX(2deg);
    }
    .web-shot img { display: block; width: 100%; height: auto; }
    .phone-shot {
      position: absolute; right: 34px; bottom: 32px; width: 256px;
      border-radius: 28px; overflow: hidden;
      border: 3px solid rgba(192, 132, 252, 0.65);
      box-shadow: 0 32px 86px rgba(0, 0, 0, 0.84), 0 0 44px rgba(168, 85, 247, 0.34);
      z-index: 5;
      transform: rotate(2.2deg);
    }
    .phone-shot img { display: block; width: 100%; height: auto; }
    .web2-shot {
      position: absolute; right: 18px; bottom: 26px; width: 590px;
      border-radius: 16px; overflow: hidden;
      border: 2.5px solid rgba(192, 132, 252, 0.78);
      box-shadow: 0 32px 86px rgba(0, 0, 0, 0.88), 0 0 48px rgba(168, 85, 247, 0.38);
      z-index: 5;
      transform: perspective(1200px) rotateY(-4deg) rotateX(1.5deg);
    }
    .web2-shot img { display: block; width: 100%; height: auto; }
    .web-shot.dual-back { left: 0px; top: 24px; width: 615px; }
    .web-shot.solo { left: 10px; top: 132px; width: 696px; }
  </style></head><body>
    <div class="grid"></div>
    <div class="left">
      <div class="brand">
        ${iconUri ? `<img class="brand-icon" src="${iconUri}" alt="Redstart">` : ''}
        <span class="brand-name">Redstart</span>
      </div>
      <h1>${escapeHtml(line1)}<span class="accent">${escapeHtml(line2)}</span></h1>
      <p class="sub">${escapeHtml(subtitle)}</p>
      <div class="badges">${badgesHtml}</div>
    </div>
    <div class="stage">
      ${webUri ? `<div class="web-shot${web2Uri ? ' dual-back' : (!androidUri ? ' solo' : '')}"><img src="${webUri}" alt="Desktop Web UI"></div>` : ''}
      ${web2Uri ? `<div class="web2-shot"><img src="${web2Uri}" alt="Desktop Web UI Secondary"></div>` : ''}
      ${androidUri ? `<div class="phone-shot"><img src="${androidUri}" alt="Android App"></div>` : ''}
    </div>
  </body></html>`;
}

export async function renderYouTubeThumbnail({
  repoRoot = REPO_ROOT,
  webMp4,
  androidMp4 = null,
  outPng,
  webSec = null,
  web2Sec = null,
  androidSec = null,
  line1 = 'Local AI Agents.',
  line2 = 'Any Device.',
  subtitle = 'Desktop Web ↔ Android · Over Tailscale',
  badges = ['Zero Cloud Relays', 'Multi-Host Live Sync'],
}) {
  const tmpDir = path.join(path.dirname(outPng), '_thumb_tmp');
  fs.mkdirSync(tmpDir, { recursive: true });
  const browser = await openPromoBrowser({ width: 1280, height: 720, scale: 1 });
  try {
    const webFrame = path.join(tmpDir, 'web.png');
    const wDur = probeDurationSec(webMp4);
    extractFrame(webMp4, webSec ?? Math.min(wDur - 2, Math.max(1, wDur * 0.30)), webFrame);

    let web2Uri = '';
    if (web2Sec != null) {
      const web2Frame = path.join(tmpDir, 'web2.png');
      extractFrame(webMp4, Math.min(wDur - 0.5, Math.max(0.5, web2Sec)), web2Frame);
      web2Uri = fileToDataUri(web2Frame);
    }

    let androidUri = '';
    if (!web2Uri && androidMp4 && fs.existsSync(androidMp4)) {
      const andFrame = path.join(tmpDir, 'android.png');
      const aDur = probeDurationSec(androidMp4);
      extractFrame(androidMp4, androidSec ?? Math.min(aDur - 1.5, Math.max(1, aDur * 0.85)), andFrame);
      androidUri = fileToDataUri(andFrame);
    }

    const html = buildThumbnailHtml({
      iconUri: fileToDataUri(path.join(repoRoot, 'assets', 'icon.png')),
      webUri: fileToDataUri(webFrame),
      web2Uri,
      androidUri,
      line1,
      line2,
      subtitle,
      badges,
    });
    const { frameTree } = await browser.send('Page.getFrameTree');
    await browser.send('Page.setDocumentContent', { frameId: frameTree.frame.id, html });
    await sleep(220);
    const { data } = await browser.send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(outPng, Buffer.from(data, 'base64'));
    return outPng;
  } finally {
    browser.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const get = (flag, fallback) => {
    const idx = args.indexOf(flag);
    return idx >= 0 && args[idx + 1] ? args[idx + 1] : fallback;
  };
  const inDir = path.resolve(get('--in-dir', '/tmp/redstart-promo-out'));
  const outPng = path.resolve(get('--out', path.join(inDir, 'youtube-thumbnail.png')));
  const webMp4 = path.join(inDir, 'promo-web.mp4');
  const androidMp4 = path.join(inDir, 'promo-android.mp4');
  renderYouTubeThumbnail({
    webMp4,
    androidMp4: fs.existsSync(androidMp4) ? androidMp4 : null,
    outPng,
    webSec: args.includes('--web-sec') ? Number(get('--web-sec', '15')) : null,
    androidSec: args.includes('--android-sec') ? Number(get('--android-sec', '42')) : null,
    line1: get('--line1', 'Local AI Agents.'),
    line2: get('--line2', 'Any Device.'),
    subtitle: get('--subtitle', 'Desktop Web ↔ Android · Over Tailscale'),
  })
    .then((p) => console.log(`Saved ${p} (1280x720)`))
    .catch((err) => {
      console.error(err);
      process.exit(1);
    });
}
