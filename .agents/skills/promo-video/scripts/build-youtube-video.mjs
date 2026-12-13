#!/usr/bin/env node
// Master YouTube 1080p promo video assembler for Redstart.
// Combines:
//   1. Animated branded Intro bumper (3.6s)
//   2. Live Desktop Web (+ optional Android) recording with rounded device chrome +
//      animated slide/fade motion-text callouts synced to timeline.json
//   3. Animated branded Outro bumper (4.2s)
//   4. Existing CC0 1.0 human-produced chill lo-fi track (HoliznaCC0 on Free Music Archive)
//      or any local track via `--music <path>`, mastered to YouTube -15 LUFS AAC stereo.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { renderMotionAssets } from './render-motion-assets.mjs';
import { renderYouTubeThumbnail } from './render-thumbnail.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '../../../..');
const CACHE_DIR = '/tmp/redstart-promo-cache';

// Curated YouTube-safe, human-produced instrumental tracks (CC BY 4.0 & CC0 1.0).
const PRESET_TRACKS = {
  'leopard-print-elevator': {
    title: 'Leopard Print Elevator',
    artist: 'Kevin MacLeod',
    credit:
      '"Leopard Print Elevator" Kevin MacLeod (incompetech.com) — Licensed under Creative Commons: By Attribution 4.0 License http://creativecommons.org/licenses/by/4.0/',
    url: 'https://incompetech.com/music/royalty-free/mp3-royaltyfree/Leopard%20Print%20Elevator.mp3',
    defaultOffsetSec: 0,
  },
  'chill-wave': {
    title: 'Chill Wave',
    artist: 'Kevin MacLeod',
    credit:
      '"Chill Wave" Kevin MacLeod (incompetech.com) — Licensed under Creative Commons: By Attribution 4.0 License http://creativecommons.org/licenses/by/4.0/',
    url: 'https://incompetech.com/music/royalty-free/mp3-royaltyfree/Chill%20Wave.mp3',
    defaultOffsetSec: 0,
  },
  'limit-70': {
    title: 'Limit 70',
    artist: 'Kevin MacLeod',
    credit:
      '"Limit 70" Kevin MacLeod (incompetech.com) — Licensed under Creative Commons: By Attribution 4.0 License http://creativecommons.org/licenses/by/4.0/',
    url: 'https://incompetech.com/music/royalty-free/mp3-royaltyfree/Limit%2070.mp3',
    defaultOffsetSec: 0,
  },
  monarch: {
    title: 'Monarch of the street',
    artist: 'Loyalty Freak Music',
    credit:
      'Loyalty Freak Music — Monarch of the street (CC0 1.0 Universal) https://freemusicarchive.org/music/Loyalty_Freak_Music/TO_CHILL_AND_STAY_AWAKE',
    url: 'https://files.freemusicarchive.org/storage-freemusicarchive-org/music/Music_for_Video/Loyalty_Freak_Music/TO_CHILL_AND_STAY_AWAKE/Loyalty_Freak_Music_-_07_-_Monarch_of_the_street.mp3',
    defaultOffsetSec: 4,
  },
  shimmer: {
    title: 'Shimmer (LoFi, Chill)',
    artist: 'HoliznaCC0',
    credit:
      'HoliznaCC0 — Shimmer (LoFi, Chill) (CC0 1.0 Universal) https://freemusicarchive.org/music/holiznacc0/public-domain-lofi/shimmer-lofi-chill/',
    url: 'https://files.freemusicarchive.org/storage-freemusicarchive-org/tracks/JX8dB2Y2tCty4tibXtqqd04m1IVgPegvzOeLOSzP.mp3',
    defaultOffsetSec: 8,
  },
  bubbles: {
    title: 'Bubbles (Lofi, Bright, Relaxed)',
    artist: 'HoliznaCC0',
    credit:
      'HoliznaCC0 — Bubbles (Lofi, Bright, Relaxed) (CC0 1.0 Universal) https://freemusicarchive.org/music/holiznacc0/public-domain-lofi/bubbles-lofi-bright-relaxed/',
    url: 'https://files.freemusicarchive.org/storage-freemusicarchive-org/tracks/zh5usndkyEfVvKOz8dvsrCd1Ga0jfz4xIcLUendD.mp3',
    defaultOffsetSec: 6,
  },
};

function parseArgs(argv) {
  const opts = {
    inDir: '/tmp/redstart-promo-out',
    outMp4: '',
    record: false,
    scenario: 'multi-host',
    withAndroid: true,
    track: 'leopard-print-elevator',
    music: '',
    musicOffset: null,
    title: '',
    kicker: '',
    tagline: '',
    thumbLine1: '',
    thumbLine2: '',
    thumbSubtitle: '',
    thumbWebSec: null,
    thumbAndroidSec: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--in-dir' && argv[i + 1]) opts.inDir = path.resolve(argv[++i]);
    else if (a === '--out' && argv[i + 1]) opts.outMp4 = path.resolve(argv[++i]);
    else if (a === '--record') opts.record = true;
    else if (a === '--scenario' && argv[i + 1]) opts.scenario = argv[++i];
    else if (a === '--no-android') opts.withAndroid = false;
    else if (a === '--track' && argv[i + 1]) opts.track = argv[++i];
    else if (a === '--music' && argv[i + 1]) opts.music = path.resolve(argv[++i]);
    else if (a === '--music-offset' && argv[i + 1]) opts.musicOffset = Number(argv[++i]);
    else if (a === '--title' && argv[i + 1]) opts.title = argv[++i];
    else if (a === '--kicker' && argv[i + 1]) opts.kicker = argv[++i];
    else if (a === '--tagline' && argv[i + 1]) opts.tagline = argv[++i];
    else if (a === '--thumb-line1' && argv[i + 1]) opts.thumbLine1 = argv[++i];
    else if (a === '--thumb-line2' && argv[i + 1]) opts.thumbLine2 = argv[++i];
    else if (a === '--thumb-subtitle' && argv[i + 1]) opts.thumbSubtitle = argv[++i];
    else if (a === '--thumb-web-sec' && argv[i + 1]) opts.thumbWebSec = Number(argv[++i]);
    else if (a === '--thumb-android-sec' && argv[i + 1]) opts.thumbAndroidSec = Number(argv[++i]);
  }
  if (!opts.outMp4) opts.outMp4 = path.join(opts.inDir, 'redstart-promo-youtube.mp4');
  return opts;
}

function probeDurationSec(filePath) {
  const out = execFileSync(
    'ffprobe',
    ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=noprint_wrappers=1:nokey=1', filePath],
    { encoding: 'utf8' },
  ).trim();
  const val = Number.parseFloat(out);
  if (!Number.isFinite(val) || val <= 0) throw new Error(`Invalid media duration for ${filePath}`);
  return val;
}

function resolveMusicTrack(opts) {
  if (opts.music) {
    if (!fs.existsSync(opts.music)) throw new Error(`Music file not found: ${opts.music}`);
    return {
      path: opts.music,
      offsetSec: opts.musicOffset ?? 0,
      credit: path.basename(opts.music),
    };
  }
  const spec = PRESET_TRACKS[opts.track];
  if (!spec) {
    throw new Error(`Unknown --track "${opts.track}". Choices: ${Object.keys(PRESET_TRACKS).join(', ')}`);
  }
  fs.mkdirSync(CACHE_DIR, { recursive: true });
  const localPath = path.join(CACHE_DIR, `track-${opts.track}.mp3`);
  if (!fs.existsSync(localPath) || fs.statSync(localPath).size < 100_000) {
    console.log(`Downloading track "${spec.title}" by ${spec.artist} ...`);
    execFileSync('curl', ['-fsSL', '-o', localPath, spec.url], { stdio: 'inherit' });
  }
  return {
    path: localPath,
    offsetSec: opts.musicOffset ?? spec.defaultOffsetSec,
    credit: spec.credit,
  };
}

function buildDemoStage({
  webMp4,
  androidMp4,
  chromePng,
  calloutPngs,
  cues,
  voiceCaptionPngs = [],
  voiceCues = [],
  outStageMp4,
}) {
  const webDur = probeDurationSec(webMp4);
  const inputs = ['-i', webMp4];
  let nextIdx = 1;
  let andIdx = null;
  if (androidMp4 && fs.existsSync(androidMp4)) {
    inputs.push('-i', androidMp4);
    andIdx = nextIdx++;
  }
  inputs.push('-loop', '1', '-i', chromePng);
  const chromeIdx = nextIdx++;

  const calloutInputs = [];
  for (let i = 0; i < calloutPngs.length; i += 1) {
    inputs.push('-loop', '1', '-i', calloutPngs[i]);
    calloutInputs.push({ idx: nextIdx++, cue: cues[i] });
  }
  const voiceCapInputs = [];
  for (let i = 0; i < voiceCaptionPngs.length; i += 1) {
    inputs.push('-loop', '1', '-i', voiceCaptionPngs[i]);
    voiceCapInputs.push({ idx: nextIdx++, vc: voiceCues[i] });
  }
  const filters = [
    `color=c=0x0b0e14:s=1920x1080:r=30:d=${webDur.toFixed(3)}[bg]`,
  ];

  let cur = 'bg';
  if (andIdx != null) {
    const andDur = probeDurationSec(androidMp4);
    const padStart = Math.max(0, webDur - andDur);
    const tpad = `tpad=start_mode=clone:start_duration=${padStart.toFixed(3)}:stop_mode=clone:stop_duration=1`;
    filters.push('[0:v]fps=30,scale=1360:850:flags=lanczos[web]');
    filters.push(`[${andIdx}:v]fps=30,${tpad},scale=410:912:flags=lanczos[phone]`);
    filters.push(`[${cur}][web]overlay=44:84:shortest=1[s1]`);
    filters.push('[s1][phone]overlay=1456:67:shortest=1[s2]');
    cur = 's2';
  } else {
    filters.push('[0:v]fps=30,scale=1440:900:flags=lanczos[web]');
    filters.push(`[${cur}][web]overlay=240:56:shortest=1[s1]`);
    cur = 's1';
  }

  // Layer transparent device bezels & labels.
  filters.push(`[${chromeIdx}:v]format=rgba[chr]`);
  filters.push(`[${cur}][chr]overlay=0:0:shortest=1[chrd]`);
  cur = 'chrd';

  // Layer animated slide-up + fade-in/out motion-text callouts from timeline.json.
  for (let i = 0; i < calloutInputs.length; i += 1) {
    const { idx, cue } = calloutInputs[i];
    const st = Math.max(0.25, Number(cue.startSec) || 0);
    const rawEnd = Number(cue.endSec) || webDur;
    const en = Math.min(webDur - 0.15, Math.max(st + 2.0, rawEnd));
    const fadeD = 0.35;
    const fadeOutSt = Math.max(st + fadeD, en - fadeD);
    // Gentle 16px upward settle over the first 0.35s of each callout.
    const yExpr = `if(lt(t,${(st + fadeD).toFixed(3)}),16*(1-(t-${st.toFixed(3)})/${fadeD}),0)`;
    const tag = `co${i}`;
    const nextCur = `ov${i}`;
    filters.push(
      `[${idx}:v]format=rgba,` +
        `fade=t=in:st=${st.toFixed(3)}:d=${fadeD}:alpha=1,` +
        `fade=t=out:st=${fadeOutSt.toFixed(3)}:d=${fadeD}:alpha=1[${tag}]`,
    );
    filters.push(
      `[${cur}][${tag}]overlay=x=0:y='${yExpr}':enable='between(t,${st.toFixed(3)},${en.toFixed(3)})':shortest=1[${nextCur}]`,
    );
    cur = nextCur;
  }

  // Layer animated speech caption pills synced to voiceCues (for Hands-Free / narrated demos).
  for (let i = 0; i < voiceCapInputs.length; i += 1) {
    const { idx, vc } = voiceCapInputs[i];
    const st = Math.max(0.1, Number(vc.startSec) || 0);
    const en = Math.min(webDur - 0.1, st + (Number(vc.durationSec) || 2.0) + 0.35);
    const fadeD = 0.22;
    const fadeOutSt = Math.max(st + fadeD, en - fadeD);
    const yExpr = `if(lt(t,${(st + fadeD).toFixed(3)}),12*(1-(t-${st.toFixed(3)})/${fadeD}),0)`;
    const tag = `vc${i}`;
    const nextCur = `vov${i}`;
    filters.push(
      `[${idx}:v]format=rgba,` +
        `fade=t=in:st=${st.toFixed(3)}:d=${fadeD}:alpha=1,` +
        `fade=t=out:st=${fadeOutSt.toFixed(3)}:d=${fadeD}:alpha=1[${tag}]`,
    );
    filters.push(
      `[${cur}][${tag}]overlay=x=0:y='${yExpr}':enable='between(t,${st.toFixed(3)},${en.toFixed(3)})':shortest=1[${nextCur}]`,
    );
    cur = nextCur;
  }
  execFileSync(
    'ffmpeg',
    [
      '-y', '-loglevel', 'error',
      ...inputs,
      '-filter_complex', filters.join(';'),
      '-map', `[${cur}]`,
      '-t', webDur.toFixed(3),
      '-c:v', 'libx264', '-preset', 'medium', '-crf', '16',
      '-pix_fmt', 'yuv420p',
      outStageMp4,
    ],
    { stdio: 'inherit' },
  );
  return webDur;
}

function formatYtTimestamp(sec) {
  const s = Math.max(0, Math.round(sec));
  const mm = Math.floor(s / 60);
  const ss = String(s % 60).padStart(2, '0');
  return `${mm}:${ss}`;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(opts.inDir, { recursive: true });

  if (opts.record) {
    const recScript = opts.scenario === 'hands-free'
      ? 'record-hands-free-video.mjs'
      : opts.scenario === 'switch-teleport'
      ? 'record-switch-teleport-video.mjs'
      : opts.scenario === 'private-shell'
      ? 'record-private-shell-video.mjs'
      : 'record-promo-video.mjs';
    const recArgs = ['--experimental-websocket', path.join(SCRIPT_DIR, recScript), '--out-dir', opts.inDir];
    if (opts.withAndroid && opts.scenario === 'default') recArgs.push('--with-android');
    execFileSync(process.execPath, recArgs, { stdio: 'inherit' });
  }

  const webMp4 = path.join(opts.inDir, 'promo-web.mp4');
  const androidMp4 = path.join(opts.inDir, 'promo-android.mp4');
  const timelinePath = path.join(opts.inDir, 'timeline.json');
  if (!fs.existsSync(webMp4)) {
    throw new Error(`Missing ${webMp4}. Pass --record or run record-promo-video.mjs first.`);
  }

  const hasAndroid = opts.withAndroid && fs.existsSync(androidMp4);
  const timeline = fs.existsSync(timelinePath)
    ? JSON.parse(fs.readFileSync(timelinePath, 'utf8'))
    : { title: 'Redstart', tagline: 'Your Local AI Agents. Any Device. Your Tailnet.', cues: [] };
  const cues = Array.isArray(timeline.cues) ? timeline.cues : [];
  const voiceCues = Array.isArray(timeline.voiceCues)
    ? timeline.voiceCues.filter((v) => v && v.wavPath && fs.existsSync(v.wavPath))
    : [];

  const music = resolveMusicTrack(opts);
  const assetsDir = path.join(opts.inDir, '_motion');
  console.log('Rendering 1080p Intro, Outro, device chrome, and motion-text callout cards...');
  const { introMp4, outroMp4, chromePng, calloutPngs, voiceCaptionPngs } = await renderMotionAssets({
    repoRoot: REPO_ROOT,
    assetsDir,
    hasAndroid,
    title: opts.title || timeline.title || 'Redstart',
    kicker: opts.kicker || timeline.kicker || 'TAILNET-NATIVE ACP HOST & CLIENTS',
    tagline: opts.tagline || timeline.tagline || 'Your Local AI Agents. Any Device. Your Tailnet.',
    ...(Array.isArray(timeline.pills) ? { pills: timeline.pills } : {}),
    ...(timeline.outroHeadline ? { outroHeadline: timeline.outroHeadline } : {}),
    cues,
    voiceCues,
  });

  const stageMp4 = path.join(assetsDir, 'demo-stage.mp4');
  console.log('Compositing live stage with animated motion-text callouts...');
  const stageDur = buildDemoStage({
    webMp4,
    androidMp4: hasAndroid ? androidMp4 : null,
    chromePng,
    calloutPngs,
    cues,
    voiceCaptionPngs,
    voiceCues,
    outStageMp4: stageMp4,
  });

  const introDur = probeDurationSec(introMp4);
  const outroDur = probeDurationSec(outroMp4);
  const xf1 = 0.45;
  const xf2 = 0.55;
  const off1 = +(introDur - xf1).toFixed(3);
  const off2 = +(introDur - xf1 + stageDur - xf2).toFixed(3);
  const totalDur = +(off2 + outroDur).toFixed(3);
  const fadeOutStart = Math.max(1.0, +(totalDur - 2.8).toFixed(3));

  console.log(`Mastering YouTube 1080p MP4 (${totalDur}s) with ${music.credit} ...`);
  const ffInputs = [
    '-i', introMp4,
    '-i', stageMp4,
    '-i', outroMp4,
    '-stream_loop', '-1', '-i', music.path,
  ];
  const masterFilters = [
    '[0:v]fps=30,settb=AVTB,format=yuv420p[v0]',
    '[1:v]fps=30,settb=AVTB,format=yuv420p[v1]',
    '[2:v]fps=30,settb=AVTB,format=yuv420p[v2]',
    `[v0][v1]xfade=transition=fade:duration=${xf1}:offset=${off1}[v01]`,
    `[v01][v2]xfade=transition=fade:duration=${xf2}:offset=${off2}[vout]`,
  ];

  if (voiceCues.length > 0) {
    const vTags = [];
    for (let i = 0; i < voiceCues.length; i += 1) {
      const inIdx = 4 + i;
      ffInputs.push('-i', voiceCues[i].wavPath);
      const delayMs = Math.max(0, Math.round((off1 + (Number(voiceCues[i].startSec) || 0)) * 1000));
      const tag = `va${i}`;
      masterFilters.push(
        `[${inIdx}:a]aresample=48000,aformat=channel_layouts=stereo,volume=1.25,adelay=${delayMs}|${delayMs}[${tag}]`,
      );
      vTags.push(`[${tag}]`);
    }
    masterFilters.push(`${vTags.join('')}amix=inputs=${vTags.length}:duration=longest:normalize=0,asplit=2[vkey][vmix]`);
    masterFilters.push(
      `[3:a]aresample=48000,aformat=channel_layouts=stereo,` +
        `atrim=start=${music.offsetSec.toFixed(2)}:duration=${totalDur.toFixed(3)},asetpts=PTS-STARTPTS,` +
        `afade=t=in:st=0:d=1.2,afade=t=out:st=${fadeOutStart}:d=2.8,volume=0.34[mbase]`,
    );
    masterFilters.push(
      `[mbase][vkey]sidechaincompress=threshold=0.015:ratio=7:attack=35:release=420:makeup=1[mduck]`,
    );
    masterFilters.push(
      `[mduck][vmix]amix=inputs=2:duration=first:normalize=0,loudnorm=I=-15:TP=-1.5:LRA=11[aout]`,
    );
  } else {
    masterFilters.push(
      `[3:a]atrim=start=${music.offsetSec.toFixed(2)}:duration=${totalDur.toFixed(3)},asetpts=PTS-STARTPTS,` +
        `afade=t=in:st=0:d=1.2,afade=t=out:st=${fadeOutStart}:d=2.8,` +
        `loudnorm=I=-15:TP=-1.5:LRA=11[aout]`,
    );
  }

  execFileSync(
    'ffmpeg',
    [
      '-y', '-loglevel', 'error',
      ...ffInputs,
      '-filter_complex', masterFilters.join(';'),
      '-map', '[vout]',
      '-map', '[aout]',
      '-t', totalDur.toFixed(3),
      '-c:v', 'libx264', '-profile:v', 'high', '-level:v', '4.1',
      '-preset', 'medium', '-crf', '17', '-pix_fmt', 'yuv420p',
      '-c:a', 'aac', '-b:a', '192k', '-ar', '48000', '-ac', '2',
      '-movflags', '+faststart',
      opts.outMp4,
    ],
    { stdio: 'inherit' },
  );

  // Clean up scratch motion assets and emit ready-to-paste YouTube chapters + credits.
  fs.rmSync(assetsDir, { recursive: true, force: true });
  const chapters = [
    `0:00 Intro`,
    ...cues.map((c) => `${formatYtTimestamp(off1 + (Number(c.startSec) || 0))} ${c.title}`),
    `${formatYtTimestamp(off2)} Get Redstart`,
  ];
  const ytNotesPath = path.join(opts.inDir, 'youtube-description.txt');
  fs.writeFileSync(
    ytNotesPath,
    [
      `${opts.title || timeline.title || 'Redstart'} — ${opts.tagline || timeline.tagline || ''}`,
      '',
      'Chapters:',
      ...chapters,
      '',
      `Music: ${music.credit}`,
      'Repo: https://github.com/bradwestness/redstart',
      '',
    ].join('\n'),
  );

  const sizeMb = (fs.statSync(opts.outMp4).size / (1024 * 1024)).toFixed(2);
  const thumbPath = path.join(opts.inDir, 'youtube-thumbnail.png');
  await renderYouTubeThumbnail({
    repoRoot: REPO_ROOT,
    webMp4,
    androidMp4: hasAndroid ? androidMp4 : null,
    outPng: thumbPath,
    ...(opts.thumbLine1 || timeline.thumbLine1 ? { line1: opts.thumbLine1 || timeline.thumbLine1 } : {}),
    ...(opts.thumbLine2 || timeline.thumbLine2 ? { line2: opts.thumbLine2 || timeline.thumbLine2 } : {}),
    ...(opts.thumbSubtitle || timeline.thumbSubtitle ? { subtitle: opts.thumbSubtitle || timeline.thumbSubtitle } : {}),
    ...(opts.thumbWebSec != null || timeline.thumbWebSec != null ? { webSec: opts.thumbWebSec ?? timeline.thumbWebSec } : {}),
    ...(timeline.thumbWeb2Sec != null ? { web2Sec: timeline.thumbWeb2Sec } : {}),
    ...(opts.thumbAndroidSec != null || timeline.thumbAndroidSec != null ? { androidSec: opts.thumbAndroidSec ?? timeline.thumbAndroidSec } : {}),
    ...(Array.isArray(timeline.thumbBadges) ? { badges: timeline.thumbBadges } : {}),
  });
  console.log(`Saved ${thumbPath} (1280x720)`);
  console.log(`Saved ${opts.outMp4} (${totalDur}s, 1920x1080 @ 30fps, AAC 192k, ${sizeMb} MB)`);
  console.log(`Saved ${ytNotesPath}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
