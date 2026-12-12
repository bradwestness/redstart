// Zero-dependency Chrome CDP motion-graphics renderer for Redstart YouTube promo videos.
// Renders:
//   - intro.mp4   (1920x1080 @ 30fps animated branded intro bumper)
//   - outro.mp4   (1920x1080 @ 30fps animated branded outro bumper)
//   - chrome.png  (1920x1080 RGBA transparent bezel & device-label overlay)
//   - callout-N.png (1920x1080 RGBA transparent glassmorphic lower-third motion cards)

import fs from 'node:fs';
import path from 'node:path';
import { openPromoBrowser, sleep } from './promo-cdp.mjs';

function escapeHtml(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function loadIconDataUri(repoRoot) {
  const iconPath = path.join(repoRoot, 'assets', 'icon.png');
  if (!fs.existsSync(iconPath)) return '';
  return `data:image/png;base64,${fs.readFileSync(iconPath).toString('base64')}`;
}

function baseCss() {
  return `
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 1920px; height: 1080px; overflow: hidden;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "Inter", "Segoe UI", sans-serif;
      -webkit-font-smoothing: antialiased;
      color: #f3f6fc;
    }
  `;
}

function buildIntroHtml({ iconUri, title, kicker, tagline, pills }) {
  const pillsHtml = pills
    .map((p) => `<span class="pill">${escapeHtml(p)}</span>`)
    .join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    ${baseCss()}
    body {
      background:
        radial-gradient(920px 620px at 26% 24%, rgba(240, 90, 40, 0.22), transparent 64%),
        radial-gradient(880px 620px at 78% 76%, rgba(168, 85, 247, 0.20), transparent 64%),
        linear-gradient(155deg, #0b0e14 0%, #111622 55%, #0c1018 100%);
      display: flex; align-items: center; justify-content: center; position: relative;
    }
    .grid {
      position: absolute; inset: 0;
      background-image: radial-gradient(rgba(255,255,255,0.06) 1px, transparent 1px);
      background-size: 36px 36px;
      mask-image: radial-gradient(circle at center, black 35%, transparent 85%);
      animation: drift 4s ease-out forwards;
    }
    .wrap {
      position: relative; z-index: 2; text-align: center;
      display: flex; flex-direction: column; align-items: center; gap: 22px;
      max-width: 1280px; padding: 0 60px;
    }
    .logo-wrap {
      width: 116px; height: 116px; border-radius: 28px;
      background: rgba(255, 255, 255, 0.04);
      border: 1px solid rgba(255, 255, 255, 0.14);
      box-shadow: 0 24px 80px rgba(240, 90, 40, 0.28), 0 0 0 1px rgba(240, 90, 40, 0.22) inset;
      display: flex; align-items: center; justify-content: center;
      opacity: 0; transform: scale(0.82) translateY(16px);
      animation: popIn 0.72s cubic-bezier(0.16, 1, 0.3, 1) 0.15s forwards;
    }
    .logo-wrap img { width: 82px; height: 82px; border-radius: 18px; }
    .kicker {
      font-size: 18px; font-weight: 600; letter-spacing: 0.22em; text-transform: uppercase;
      color: #ff8a61;
      opacity: 0; transform: translateY(14px);
      animation: riseIn 0.65s cubic-bezier(0.16, 1, 0.3, 1) 0.42s forwards;
    }
    h1 {
      font-size: 86px; font-weight: 750; letter-spacing: -0.035em; line-height: 1.04;
      background: linear-gradient(180deg, #ffffff 10%, #cfd8ea 100%);
      -webkit-background-clip: text; -webkit-text-fill-color: transparent;
      opacity: 0; transform: translateY(20px);
      animation: riseIn 0.72s cubic-bezier(0.16, 1, 0.3, 1) 0.58s forwards;
    }
    .sub {
      font-size: 31px; font-weight: 450; color: #aeb8cc; letter-spacing: -0.01em;
      max-width: 960px; line-height: 1.35;
      opacity: 0; transform: translateY(18px);
      animation: riseIn 0.72s cubic-bezier(0.16, 1, 0.3, 1) 0.80s forwards;
    }
    .pills {
      display: flex; gap: 14px; margin-top: 10px; flex-wrap: wrap; justify-content: center;
      opacity: 0; transform: translateY(16px);
      animation: riseIn 0.70s cubic-bezier(0.16, 1, 0.3, 1) 1.08s forwards;
    }
    .pill {
      padding: 10px 20px; border-radius: 999px; font-size: 18px; font-weight: 550;
      color: #dbe4f5; background: rgba(255,255,255,0.055);
      border: 1px solid rgba(255,255,255,0.12);
    }
    @keyframes popIn { to { opacity: 1; transform: scale(1) translateY(0); } }
    @keyframes riseIn { to { opacity: 1; transform: translateY(0); } }
    @keyframes drift { from { transform: scale(1.04); } to { transform: scale(1); } }
  </style></head><body>
    <div class="grid"></div>
    <div class="wrap">
      ${iconUri ? `<div class="logo-wrap"><img src="${iconUri}" alt="Redstart"></div>` : ''}
      <div class="kicker">${escapeHtml(kicker)}</div>
      <h1>${escapeHtml(title)}</h1>
      <p class="sub">${escapeHtml(tagline)}</p>
      <div class="pills">${pillsHtml}</div>
    </div>
  </body></html>`;
}

function buildOutroHtml({ iconUri, headline, repoUrl, highlights }) {
  const cards = highlights
    .map((h) => `<div class="hl"><span class="dot"></span><span>${escapeHtml(h)}</span></div>`)
    .join('');
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    ${baseCss()}
    body {
      background:
        radial-gradient(960px 640px at 72% 24%, rgba(168, 85, 247, 0.22), transparent 64%),
        radial-gradient(900px 640px at 26% 78%, rgba(240, 90, 40, 0.20), transparent 64%),
        linear-gradient(155deg, #0b0e14 0%, #111622 55%, #0b0e14 100%);
      display: flex; align-items: center; justify-content: center; position: relative;
    }
    .grid {
      position: absolute; inset: 0;
      background-image: radial-gradient(rgba(255,255,255,0.055) 1px, transparent 1px);
      background-size: 36px 36px;
      mask-image: radial-gradient(circle at center, black 30%, transparent 82%);
    }
    .wrap {
      position: relative; z-index: 2; text-align: center;
      display: flex; flex-direction: column; align-items: center; gap: 24px;
      max-width: 1200px;
    }
    .brand {
      display: flex; align-items: center; gap: 20px;
      opacity: 0; transform: translateY(16px);
      animation: riseIn 0.65s cubic-bezier(0.16, 1, 0.3, 1) 0.15s forwards;
    }
    .brand img { width: 76px; height: 76px; border-radius: 18px; box-shadow: 0 16px 48px rgba(240, 90, 40, 0.32); }
    .brand-name { font-size: 56px; font-weight: 750; letter-spacing: -0.03em; color: #fff; }
    h2 {
      font-size: 48px; font-weight: 650; letter-spacing: -0.025em; color: #dde5f4;
      opacity: 0; transform: translateY(16px);
      animation: riseIn 0.68s cubic-bezier(0.16, 1, 0.3, 1) 0.42s forwards;
    }
    .hls {
      display: flex; gap: 18px; margin-top: 4px;
      opacity: 0; transform: translateY(14px);
      animation: riseIn 0.68s cubic-bezier(0.16, 1, 0.3, 1) 0.68s forwards;
    }
    .hl {
      display: flex; align-items: center; gap: 10px;
      padding: 12px 22px; border-radius: 14px;
      background: rgba(255,255,255,0.05); border: 1px solid rgba(255,255,255,0.11);
      font-size: 20px; color: #cfd8ea; font-weight: 500;
    }
    .dot { width: 9px; height: 9px; border-radius: 50%; background: #f05a28; box-shadow: 0 0 12px #f05a28; }
    .cta {
      margin-top: 14px; padding: 16px 34px; border-radius: 999px;
      background: linear-gradient(135deg, rgba(240, 90, 40, 0.22), rgba(168, 85, 247, 0.22));
      border: 1px solid rgba(255,255,255,0.22);
      font-family: ui-monospace, "SF Mono", "JetBrains Mono", monospace;
      font-size: 24px; font-weight: 600; color: #ffffff; letter-spacing: -0.01em;
      box-shadow: 0 16px 50px rgba(0, 0, 0, 0.35);
      opacity: 0; transform: scale(0.95) translateY(12px);
      animation: popIn 0.72s cubic-bezier(0.16, 1, 0.3, 1) 0.96s forwards;
    }
    @keyframes riseIn { to { opacity: 1; transform: translateY(0); } }
    @keyframes popIn { to { opacity: 1; transform: scale(1) translateY(0); } }
  </style></head><body>
    <div class="grid"></div>
    <div class="wrap">
      <div class="brand">
        ${iconUri ? `<img src="${iconUri}" alt="Redstart">` : ''}
        <span class="brand-name">Redstart</span>
      </div>
      <h2>${escapeHtml(headline)}</h2>
      <div class="hls">${cards}</div>
      <div class="cta">${escapeHtml(repoUrl)}</div>
    </div>
  </body></html>`;
}

function buildChromeHtml({ hasAndroid }) {
  if (!hasAndroid) {
    return `<!doctype html><html><head><meta charset="utf-8"><style>
      ${baseCss()}
      body { background: transparent; position: relative; }
      .lbl {
        position: absolute; top: 24px; left: 244px;
        display: flex; align-items: center; gap: 10px;
        font-size: 14px; font-weight: 650; letter-spacing: 0.14em; text-transform: uppercase;
        color: #a3afc7;
      }
      .dot { width: 8px; height: 8px; border-radius: 50%; background: #22c55e; box-shadow: 0 0 10px #22c55e; }
      .frame-web {
        position: absolute; left: 238px; top: 54px; width: 1444px; height: 904px;
        border-radius: 12px; border: 1.5px solid rgba(255,255,255,0.14);
        box-shadow: 0 28px 70px rgba(0,0,0,0.58);
        pointer-events: none;
      }
    </style></head><body>
      <div class="lbl"><span class="dot"></span><span>Desktop Web · workstation &amp; gpu-box</span></div>
      <div class="frame-web"></div>
    </body></html>`;
  }
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    ${baseCss()}
    body { background: transparent; position: relative; }
    .lbl {
      position: absolute; display: flex; align-items: center; gap: 10px;
      font-size: 14px; font-weight: 650; letter-spacing: 0.14em; text-transform: uppercase;
      color: #a3afc7;
    }
    .lbl-web { top: 48px; left: 48px; }
    .lbl-and { top: 34px; left: 1460px; }
    .dot { width: 8px; height: 8px; border-radius: 50%; background: #22c55e; box-shadow: 0 0 10px #22c55e; }
    .frame-web {
      position: absolute; left: 42px; top: 82px; width: 1364px; height: 854px;
      border-radius: 12px; border: 1.5px solid rgba(255,255,255,0.13);
      box-shadow: 0 28px 70px rgba(0,0,0,0.55);
      pointer-events: none;
    }
    .frame-and {
      position: absolute; left: 1453px; top: 64px; width: 416px; height: 918px;
      border-radius: 26px; border: 2px solid rgba(255,255,255,0.16);
      box-shadow: 0 28px 70px rgba(0,0,0,0.62);
      pointer-events: none;
    }
  </style></head><body>
    <div class="lbl lbl-web"><span class="dot"></span><span>Desktop Web · workstation &amp; gpu-box</span></div>
    <div class="lbl lbl-and"><span class="dot"></span><span>Android · Live Sync</span></div>
    <div class="frame-web"></div>
    <div class="frame-and"></div>
  </body></html>`;
}

function buildCalloutHtml({ step, title, subtitle, accent }, compact = false, hasAndroid = true) {
  const safeAccent = /^#[0-9a-fA-F]{6}$/.test(accent || '') ? accent : '#f05a28';
  const maxW = compact ? '650px' : (hasAndroid ? '1356px' : '1440px');
  const leftPx = hasAndroid ? 44 : 240;
  const bottomPx = hasAndroid ? 26 : 22;
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    ${baseCss()}
    body { background: transparent; position: relative; }
    .card {
      position: absolute; left: ${leftPx}px; bottom: ${bottomPx}px;
      display: flex; align-items: center; gap: 16px;
      padding: 14px 22px 14px 16px;
      border-radius: 16px;
      background: rgba(15, 19, 28, 0.92);
      border: 1px solid rgba(255, 255, 255, 0.14);
      box-shadow:
        0 18px 46px rgba(0, 0, 0, 0.58),
        0 0 0 1px ${safeAccent}40 inset;
      max-width: ${maxW};
    }
    .badge {
      flex: 0 0 auto; min-width: 42px; height: 42px; padding: 0 11px;
      border-radius: 12px;
      background: ${safeAccent};
      color: #ffffff; font-size: 17px; font-weight: 750;
      display: flex; align-items: center; justify-content: center;
      box-shadow: 0 8px 24px ${safeAccent}66;
      font-variant-numeric: tabular-nums;
    }
    .copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
    .title { font-size: 21px; font-weight: 700; letter-spacing: -0.02em; color: #ffffff; }
    .sub { font-size: 14.5px; font-weight: 450; color: #b4bfd4; }
  </style></head><body>
    <div class="card">
      <div class="badge">${escapeHtml(step)}</div>
      <div class="copy">
        <div class="title">${escapeHtml(title)}</div>
        <div class="sub">${escapeHtml(subtitle)}</div>
      </div>
    </div>
  </body></html>`;
}

function buildVoiceCaptionHtml({ speaker, caption }) {
  const isYou = speaker === 'you';
  const accent = isYou ? '#f05a28' : '#38bdf8';
  const label = isYou ? 'YOU' : 'REDSTART';
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    ${baseCss()}
    body { background: transparent; position: relative; }
    .cap {
      position: absolute; left: 716px; bottom: 26px; max-width: 688px;
      display: flex; align-items: center; gap: 14px;
      padding: 14px 22px 14px 16px;
      border-radius: 16px;
      background: rgba(15, 19, 28, 0.94);
      border: 1px solid ${accent}66;
      box-shadow: 0 18px 46px rgba(0, 0, 0, 0.62), 0 0 24px ${accent}22;
    }
    .who {
      flex: 0 0 auto; padding: 6px 12px; border-radius: 999px;
      background: ${accent}26; border: 1px solid ${accent}80;
      color: ${isYou ? '#ff9a76' : '#7dd3fc'};
      font-size: 13px; font-weight: 750; letter-spacing: 0.12em;
    }
    .txt {
      font-size: 18px; font-weight: 550; color: #f3f6fc; line-height: 1.3;
      letter-spacing: -0.01em;
    }
  </style></head><body>
    <div class="cap">
      <span class="who">${label}</span>
      <span class="txt">&ldquo;${escapeHtml(caption)}&rdquo;</span>
    </div>
  </body></html>`;
}

async function renderAnimatedBumper(browser, html, outMp4, durationMs) {
  await browser.send('Emulation.setDefaultBackgroundColorOverride', {
    color: { r: 11, g: 14, b: 20, a: 1 },
  });
  await browser.send('Page.navigate', { url: 'about:blank' });
  await sleep(80);
  const { frameTree } = await browser.send('Page.getFrameTree');
  await browser.send('Page.setDocumentContent', { frameId: frameTree.frame.id, html });
  const rec = await browser.startRecording(outMp4, { fps: 30 });
  await sleep(durationMs);
  return rec.stop();
}

async function renderTransparentPng(browser, html, outPng) {
  await browser.send('Emulation.setDefaultBackgroundColorOverride', {
    color: { r: 0, g: 0, b: 0, a: 0 },
  });
  const { frameTree } = await browser.send('Page.getFrameTree');
  await browser.send('Page.setDocumentContent', { frameId: frameTree.frame.id, html });
  await sleep(120);
  const { data } = await browser.send('Page.captureScreenshot', {
    format: 'png',
    omitBackground: true,
  });
  fs.writeFileSync(outPng, Buffer.from(data, 'base64'));
}

export async function renderMotionAssets({
  repoRoot,
  assetsDir,
  hasAndroid,
  title = 'Redstart',
  kicker = 'TAILNET-NATIVE ACP HOST & CLIENTS',
  tagline = 'Your Local AI Agents. Any Device. Your Tailnet.',
  pills = ['Desktop Web UI', 'Native Android App', 'Multi-Host Live Sync', 'Zero Cloud Relays'],
  outroHeadline = 'Keep your agents local. Code from anywhere.',
  outroHighlights = ['Tailscale-Native', 'Rust + Kotlin + HTMX', 'Open Source'],
  repoUrl = 'github.com/bradwestness/redstart',
  cues = [],
  voiceCues = [],
}) {
  fs.mkdirSync(assetsDir, { recursive: true });
  const iconUri = loadIconDataUri(repoRoot);
  const browser = await openPromoBrowser({ width: 1920, height: 1080, scale: 1 });
  try {
    const introMp4 = path.join(assetsDir, 'intro.mp4');
    await renderAnimatedBumper(
      browser,
      buildIntroHtml({ iconUri, title, kicker, tagline, pills }),
      introMp4,
      3600,
    );

    const outroMp4 = path.join(assetsDir, 'outro.mp4');
    await renderAnimatedBumper(
      browser,
      buildOutroHtml({ iconUri, headline: outroHeadline, repoUrl, highlights: outroHighlights }),
      outroMp4,
      4200,
    );

    const chromePng = path.join(assetsDir, 'chrome.png');
    await renderTransparentPng(browser, buildChromeHtml({ hasAndroid }), chromePng);

    const compactCallouts = voiceCues.length > 0;
    const calloutPngs = [];
    for (let i = 0; i < cues.length; i += 1) {
      const p = path.join(assetsDir, `callout-${i}.png`);
      await renderTransparentPng(browser, buildCalloutHtml(cues[i], compactCallouts, hasAndroid), p);
      calloutPngs.push(p);
    }

    const voiceCaptionPngs = [];
    for (let i = 0; i < voiceCues.length; i += 1) {
      const p = path.join(assetsDir, `voice-${i}.png`);
      await renderTransparentPng(browser, buildVoiceCaptionHtml(voiceCues[i]), p);
      voiceCaptionPngs.push(p);
    }

    return { introMp4, outroMp4, chromePng, calloutPngs, voiceCaptionPngs };
  } finally {
    browser.close();
  }
}
