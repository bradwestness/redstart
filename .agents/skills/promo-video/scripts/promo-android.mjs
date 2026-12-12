// Zero-dependency Android emulator + ADB UIAutomator choreography & screenrecord helper
// for synchronized cross-device (Web + Android) Redstart promo video recordings.

import { execFile, execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);
export const ANDROID_PKG = 'cc.westness.redstart.debug';
const REMOTE_MP4 = '/sdcard/redstart-promo-android.mp4';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function xmlEscape(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

export function findAdbBinary() {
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
  throw new Error('adb binary not found; install Android platform-tools or set ADB_BIN.');
}

function findEmulatorBinary() {
  const candidates = [
    process.env.ANDROID_EMULATOR_BIN,
    '/opt/homebrew/share/android-commandlinetools/emulator/emulator',
    'emulator',
  ].filter(Boolean);
  for (const c of candidates) {
    try {
      execFileSync(c, ['-version'], { stdio: 'ignore' });
      return c;
    } catch {}
  }
  throw new Error('Android emulator binary not found.');
}

export function adbRun(adb, args, opts = {}) {
  return execFileSync(adb, args, { encoding: 'utf8', ...opts });
}

function listReadyDevices(adb) {
  const out = adbRun(adb, ['devices']);
  return out
    .split('\n')
    .slice(1)
    .map((line) => line.trim().split(/\s+/))
    .filter((parts) => parts.length >= 2 && parts[1] === 'device')
    .map((parts) => parts[0]);
}

export async function ensureEmulator(adb, avdName = 'redstart_api36') {
  const existing = listReadyDevices(adb);
  if (existing.length > 0) {
    return { serial: existing[0], startedByUs: false, stop: () => {} };
  }
  const emuBin = findEmulatorBinary();
  console.log(`Booting Android emulator (${avdName}) headless...`);
  const proc = spawn(
    emuBin,
    ['-avd', avdName, '-no-window', '-no-audio', '-no-boot-anim', '-gpu', 'swiftshader_indirect'],
    { stdio: 'ignore', detached: true },
  );
  proc.unref();

  const deadline = Date.now() + 120000;
  let serial = null;
  while (Date.now() < deadline) {
    const devs = listReadyDevices(adb);
    if (devs.length > 0) {
      serial = devs[0];
      try {
        const booted = adbRun(adb, ['-s', serial, 'shell', 'getprop', 'sys.boot_completed']).trim();
        if (booted === '1') break;
      } catch {}
    }
    await sleep(1000);
  }
  if (!serial) {
    try { proc.kill('SIGTERM'); } catch {}
    throw new Error(`Android emulator ${avdName} failed to boot within 120s`);
  }
  // Give SystemUI a brief beat to settle after sys.boot_completed=1.
  await sleep(2500);
  return {
    serial,
    startedByUs: true,
    stop: () => {
      try { execFileSync(adb, ['-s', serial, 'emu', 'kill'], { stdio: 'ignore', timeout: 8000 }); } catch {}
      try { proc.kill('SIGTERM'); } catch {}
    },
  };
}

function setDemoStatusBar(adb, serial, enable) {
  const shell = (...args) => {
    try { adbRun(adb, ['-s', serial, 'shell', ...args], { stdio: 'ignore' }); } catch {}
  };
  if (!enable) {
    shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'exit');
    return;
  }
  shell('settings', 'put', 'global', 'sysui_demo_allowed', '1');
  shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'enter');
  shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'clock', '-e', 'hhmm', '0941');
  shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'battery', '-e', 'level', '100', '-e', 'plugged', 'false');
  shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'network', '-e', 'wifi', 'show', '-e', 'level', '4', '-e', 'mobile', 'hide');
  shell('am', 'broadcast', '-a', 'com.android.systemui.demo', '-e', 'command', 'notifications', '-e', 'visible', 'false');
}

function buildPrefsXml({ wsPort, gpuPort, wsRepo, gpuRepo }) {
  const now = Date.now();
  const profiles = [
    {
      id: 'demo-workstation',
      serverHostId: 'workstation',
      name: 'workstation',
      baseUrl: `ws://127.0.0.1:${wsPort}/acp`,
      defaultCwd: wsRepo,
      lastAgentId: 'agy',
      lastSessionId: 'agy-rate-limiter',
      lastSessionsByAgent: { agy: 'agy-rate-limiter' },
      recentCwds: [wsRepo],
      lastConnectedAtMs: now,
    },
    {
      id: 'demo-gpu-box',
      serverHostId: 'gpu-box',
      name: 'gpu-box',
      baseUrl: `ws://127.0.0.1:${gpuPort}/acp`,
      defaultCwd: gpuRepo,
      lastAgentId: 'qwen',
      lastSessionId: 'qwen-kv-quant',
      lastSessionsByAgent: { qwen: 'qwen-kv-quant' },
      recentCwds: [gpuRepo],
      lastConnectedAtMs: now - 1000,
    },
  ];
  return [
    '<?xml version="1.0" encoding="utf-8" standalone="yes" ?>',
    '<map>',
    '    <int name="hosts_schema_version" value="2" />',
    '    <string name="active_host_id">demo-workstation</string>',
    `    <string name="host_profiles_v2_json">${xmlEscape(JSON.stringify(profiles))}</string>`,
    '    <string name="theme_preference">DARK</string>',
    '    <string name="unified_menu_tab">ALL</string>',
    '    <boolean name="nudge_tips_enabled" value="false" />',
    '    <boolean name="enter_to_send" value="true" />',
    '    <boolean name="voice_replies_enabled" value="false" />',
    '</map>',
    '',
  ].join('\n');
}

export async function prepareAndroidDemo(adb, serial, { repoRoot, wsPort, gpuPort, wsRepo, gpuRepo }) {
  // Forward both local promo hosts to the emulator.
  adbRun(adb, ['-s', serial, 'reverse', `tcp:${wsPort}`, `tcp:${wsPort}`]);
  adbRun(adb, ['-s', serial, 'reverse', `tcp:${gpuPort}`, `tcp:${gpuPort}`]);

  // Always install the latest built debug APK so newly compiled hooks/UI are live on the emulator.
  const apkPath = path.join(repoRoot, 'android', 'app', 'build', 'outputs', 'apk', 'debug', 'app-debug.apk');
  if (fs.existsSync(apkPath)) {
    console.log('Installing latest Redstart debug APK onto emulator...');
    adbRun(adb, ['-s', serial, 'install', '-r', apkPath]);
  } else {
    const installed = adbRun(adb, ['-s', serial, 'shell', 'pm', 'list', 'packages', ANDROID_PKG]).includes(ANDROID_PKG);
    if (!installed) {
      throw new Error(`Debug APK missing at ${apkPath}; run ./android/gradlew -p android assembleDebug first.`);
    }
  }

  // Suppress Android 16 runtime notification dialog & wake screen cleanly.
  try {
    adbRun(adb, ['-s', serial, 'shell', 'pm', 'grant', ANDROID_PKG, 'android.permission.POST_NOTIFICATIONS']);
    adbRun(adb, ['-s', serial, 'shell', 'pm', 'grant', ANDROID_PKG, 'android.permission.RECORD_AUDIO']);
  } catch {}
  adbRun(adb, ['-s', serial, 'shell', 'wm', 'dismiss-keyguard']);
  setDemoStatusBar(adb, serial, true);

  // Cleanly pre-seed multi-host profiles (workstation + gpu-box) with zero onboarding prompts.
  adbRun(adb, ['-s', serial, 'shell', 'am', 'force-stop', ANDROID_PKG]);
  const prefsXml = buildPrefsXml({ wsPort, gpuPort, wsRepo, gpuRepo });
  execFileSync(
    adb,
    [
      '-s', serial, 'shell',
      `run-as ${ANDROID_PKG} sh -c 'mkdir -p shared_prefs && cat > shared_prefs/redstart_prefs.xml'`,
    ],
    { input: prefsXml, encoding: 'utf8' },
  );

  // Launch MainActivity and wait for the live workstation session to render.
  adbRun(adb, ['-s', serial, 'shell', 'am', 'start', '-W', '-n', `${ANDROID_PKG}/cc.westness.redstart.MainActivity`]);
  await waitForNode(adb, serial, (n) => n.text.includes('TokenBucketLimiter') || n.text.includes('Add token-bucket rate limiter'), 25000);
  await sleep(700);
}

export async function dumpUiXml(adb, serial) {
  try {
    await execFileAsync(adb, ['-s', serial, 'shell', 'uiautomator', 'dump', '/sdcard/rs-ui.xml'], { maxBuffer: 4 * 1024 * 1024 });
    const { stdout } = await execFileAsync(adb, ['-s', serial, 'shell', 'cat', '/sdcard/rs-ui.xml'], { maxBuffer: 4 * 1024 * 1024 });
    return stdout || '';
  } catch {
    return '';
  }
}

function unescapeXmlAttr(s) {
  return s
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

export function parseUiNodes(xml) {
  const nodes = [];
  const tagRe = /<node\b([^>]*?)\/?>/g;
  let m;
  while ((m = tagRe.exec(xml)) !== null) {
    const attrs = {};
    const attrRe = /([a-zA-Z0-9_-]+)="([^"]*)"/g;
    let am;
    while ((am = attrRe.exec(m[1])) !== null) {
      attrs[am[1]] = unescapeXmlAttr(am[2]);
    }
    const b = /\[(\d+),(\d+)\]\[(\d+),(\d+)\]/.exec(attrs.bounds || '');
    if (!b) continue;
    const x1 = Number(b[1]);
    const y1 = Number(b[2]);
    const x2 = Number(b[3]);
    const y2 = Number(b[4]);
    nodes.push({
      text: attrs.text || '',
      desc: attrs['content-desc'] || '',
      cls: attrs.class || '',
      clickable: attrs.clickable === 'true',
      cx: Math.round((x1 + x2) / 2),
      cy: Math.round((y1 + y2) / 2),
      x1, y1, x2, y2,
    });
  }
  return nodes;
}

export async function waitForNode(adb, serial, predicate, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  let lastNodes = [];
  while (Date.now() < deadline) {
    lastNodes = parseUiNodes(await dumpUiXml(adb, serial));
    const found = lastNodes.find(predicate);
    if (found) return found;
    await sleep(250);
  }
  const sample = lastNodes.map((n) => n.text || n.desc).filter(Boolean).slice(0, 14).join(' | ');
  throw new Error(`Timed out waiting for Android UI node (visible: ${sample || '<empty>'})`);
}

export async function tapXY(adb, serial, x, y) {
  await execFileAsync(adb, ['-s', serial, 'shell', 'input', 'tap', String(Math.round(x)), String(Math.round(y))]);
}

export async function tapNode(adb, serial, predicate, timeoutMs = 15000) {
  const node = await waitForNode(adb, serial, predicate, timeoutMs);
  await tapXY(adb, serial, node.cx, node.cy);
  return node;
}

export async function typeAndroidText(adb, serial, text) {
  // Send words in small chunks so the text appears smoothly in the recording without choking ADB input.
  const words = text.split(' ');
  for (let i = 0; i < words.length; i += 1) {
    const chunk = (i === 0 ? '' : '%s') + words[i].replace(/([\\'"`$&|;<>()!*?[\]{}])/g, '\\$1');
    await execFileAsync(adb, ['-s', serial, 'shell', 'input', 'text', chunk]);
    await sleep(95);
  }
}

export function startAndroidRecording(adb, serial, outLocalMp4) {
  try { adbRun(adb, ['-s', serial, 'shell', 'rm', '-f', REMOTE_MP4], { stdio: 'ignore' }); } catch {}
  const proc = spawn(
    adb,
    ['-s', serial, 'shell', 'screenrecord', '--bit-rate', '8000000', '--time-limit', '120', REMOTE_MP4],
    { stdio: 'ignore' },
  );
  let stopped = false;
  return {
    async stop() {
      if (stopped) return;
      stopped = true;
      try { adbRun(adb, ['-s', serial, 'shell', 'pkill', '-2', 'screenrecord'], { stdio: 'ignore' }); } catch {}
      await new Promise((resolve) => {
        const timer = setTimeout(() => { try { proc.kill('SIGTERM'); } catch {} resolve(); }, 6000);
        proc.once('exit', () => { clearTimeout(timer); resolve(); });
      });
      await sleep(700);
      adbRun(adb, ['-s', serial, 'pull', REMOTE_MP4, outLocalMp4]);
      try { adbRun(adb, ['-s', serial, 'shell', 'rm', '-f', REMOTE_MP4, '/sdcard/rs-ui.xml'], { stdio: 'ignore' }); } catch {}
    },
  };
}

export function cleanupAndroidDemo(adb, serial, { wsPort, gpuPort }) {
  setDemoStatusBar(adb, serial, false);
  try { adbRun(adb, ['-s', serial, 'reverse', '--remove', `tcp:${wsPort}`], { stdio: 'ignore' }); } catch {}
  try { adbRun(adb, ['-s', serial, 'reverse', '--remove', `tcp:${gpuPort}`], { stdio: 'ignore' }); } catch {}
}

function probeDurationSec(mp4Path) {
  const out = execFileSync(
    'ffprobe',
    ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=noprint_wrappers=1:nokey=1', mp4Path],
    { encoding: 'utf8' },
  ).trim();
  const val = Number.parseFloat(out);
  return Number.isFinite(val) ? val : 0;
}

export function compositeSideBySide(webMp4, androidMp4, outMp4) {
  // Both recorders stop simultaneously; Android `screenrecord` only emits its first frame on the
  // first surface update, so cloning the opening frame by `max(0, webDur - andDur)` locks both
  // streams end-to-end without clipping the final scene.
  const webDur = probeDurationSec(webMp4);
  const andDur = probeDurationSec(androidMp4);
  const padStart = Math.max(0, webDur - andDur);
  const tpad = `tpad=start_mode=clone:start_duration=${padStart.toFixed(3)}:stop_mode=clone:stop_duration=1`;

  // 1920x1080 studio canvas (#0d1016): Desktop Web (1360x850) on left + Android phone (410x912) on right.
  const filter = [
    'color=c=0x0d1016:s=1920x1080:r=30[bg]',
    '[0:v]fps=30,scale=1360:850:flags=lanczos,pad=1364:854:2:2:color=0x2a3140[web]',
    `[1:v]fps=30,${tpad},scale=410:912:flags=lanczos,pad=416:918:3:3:color=0x2a3140[phone]`,
    '[bg][web]overlay=44:113:shortest=1[left]',
    '[left][phone]overlay=1456:81:shortest=1[out]',
  ].join(';');
  execFileSync(
    'ffmpeg',
    [
      '-y', '-loglevel', 'error',
      '-i', webMp4,
      '-i', androidMp4,
      '-filter_complex', filter,
      '-map', '[out]',
      '-c:v', 'libx264', '-preset', 'medium', '-crf', '18',
      '-pix_fmt', 'yuv420p', '-movflags', '+faststart',
      outMp4,
    ],
    { stdio: 'inherit' },
  );
}
