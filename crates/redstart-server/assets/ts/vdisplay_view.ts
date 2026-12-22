/**
 * Canvas rendering, reticle animation, mode/empty UI updates, and pointer/keyboard binding
 * helpers for Redstart's Sandboxed Virtual Browser viewport.
 */
import { $ } from '@rs/dom';
import { showTransientNotice } from '@rs/state';
import {
  type DisplayReticle,
  mapClientPointToViewport,
  type VirtualDisplayFrame,
  type VirtualDisplaySessionSummary,
} from '@rs/vdisplay_crypto';
import { fitVdisplayCanvasToStage } from '@rs/vdisplay_pane';

let reticleTimer: ReturnType<typeof setTimeout> | null = null;

export function canvasEl(): HTMLCanvasElement | null {
  return $<HTMLCanvasElement>('rs-vdisplay-canvas');
}

export function setEmptyState(
  visible: boolean,
  title?: string,
  msg?: string,
  allowLaunch = true,
): void {
  const empty = $('rs-vdisplay-empty');
  if (empty) empty.hidden = !visible;
  if (title) {
    const t = $('rs-vdisplay-empty-title');
    if (t) t.textContent = title;
  }
  if (msg) {
    const m = $('rs-vdisplay-empty-msg');
    if (m) m.textContent = msg;
  }
  const cta = $<HTMLButtonElement>('rs-vdisplay-launch-cta');
  if (cta) {
    cta.hidden = !allowLaunch;
    cta.disabled = !allowLaunch;
  }
  const newBtn = $<HTMLButtonElement>('rs-vdisplay-new-btn');
  if (newBtn) newBtn.disabled = !allowLaunch;
}

export function updateModeUi(summary: VirtualDisplaySessionSummary | null): void {
  const pill = $('rs-vdisplay-mode-pill');
  const takeBtn = $<HTMLButtonElement>('rs-vdisplay-take-btn');
  const pauseBtn = $<HTMLButtonElement>('rs-vdisplay-pause-btn');
  const handbackBtn = $<HTMLButtonElement>('rs-vdisplay-handback-btn');
  const killBtn = $<HTMLButtonElement>('rs-vdisplay-kill-btn');
  const banner = $('rs-vdisplay-takeover-banner');
  const urlInp = $<HTMLInputElement>('rs-vdisplay-url');
  const dims = $('rs-vdisplay-dims');

  if (!summary) {
    if (pill) {
      pill.textContent = 'Disconnected';
      pill.dataset.mode = 'disconnected';
    }
    if (takeBtn) takeBtn.disabled = true;
    if (pauseBtn) pauseBtn.disabled = true;
    if (handbackBtn) handbackBtn.hidden = true;
    if (killBtn) killBtn.disabled = true;
    if (banner) banner.hidden = true;
    if (dims) dims.textContent = '';
    return;
  }

  const mode = summary.control_mode;
  if (pill) {
    pill.dataset.mode = mode;
    pill.textContent = mode === 'human_control'
      ? 'You are in control'
      : mode === 'paused'
      ? 'Paused'
      : 'Agent controlling';
  }
  if (takeBtn) {
    takeBtn.disabled = mode === 'human_control';
    takeBtn.hidden = mode === 'human_control';
  }
  if (pauseBtn) pauseBtn.disabled = mode === 'paused';
  if (handbackBtn) {
    handbackBtn.hidden = !summary.computer_use_enabled || mode === 'agent_autonomous';
  }
  if (killBtn) killBtn.disabled = false;
  if (urlInp && document.activeElement !== urlInp) urlInp.value = summary.url;
  if (dims) dims.textContent = `${summary.width}×${summary.height}`;
  if (banner) {
    if (summary.takeover_reason && mode === 'human_control') {
      banner.textContent = `Agent requested your help: ${summary.takeover_reason}`;
      banner.hidden = false;
    } else {
      banner.hidden = true;
    }
  }
}

export function populateSelector(
  sessions: VirtualDisplaySessionSummary[],
  selectedId?: string,
): void {
  const sel = $<HTMLSelectElement>('rs-vdisplay-select');
  if (!sel) return;
  while (sel.firstElementChild) sel.removeChild(sel.firstElementChild);
  sel.hidden = sessions.length <= 1;
  for (const s of sessions) {
    const opt = document.createElement('option');
    opt.value = s.id;
    opt.textContent = s.title || s.url || s.id;
    if (s.id === selectedId) opt.selected = true;
    sel.appendChild(opt);
  }
}

export function clearReticle(): void {
  if (reticleTimer !== null) {
    clearTimeout(reticleTimer);
    reticleTimer = null;
  }
  const el = $('rs-vdisplay-reticle');
  if (el) el.hidden = true;
}

export function showReticle(
  reticle: DisplayReticle,
  summary: VirtualDisplaySessionSummary | null,
): void {
  const el = $('rs-vdisplay-reticle');
  const lbl = $('rs-vdisplay-reticle-label');
  if (!el || !summary) return;
  const rx = Math.max(0, Math.min(1, reticle.x / Math.max(1, summary.width)));
  const ry = Math.max(0, Math.min(1, reticle.y / Math.max(1, summary.height)));
  const stage = $('rs-vdisplay-stage');
  const canvas = canvasEl();
  const sRect = stage?.getBoundingClientRect();
  const cRect = canvas?.getBoundingClientRect();
  if (
    sRect && cRect && cRect.width > 0 && cRect.height > 0 && sRect.width > 0 && sRect.height > 0
  ) {
    el.style.left = `${(cRect.left - sRect.left) + rx * cRect.width}px`;
    el.style.top = `${(cRect.top - sRect.top) + ry * cRect.height}px`;
  } else {
    el.style.left = `${rx * 100}%`;
    el.style.top = `${ry * 100}%`;
  }
  if (lbl) lbl.textContent = reticle.label || reticle.action;
  el.hidden = false;
  if (reticleTimer !== null) clearTimeout(reticleTimer);
  reticleTimer = setTimeout(() => {
    el.hidden = true;
    reticleTimer = null;
  }, Math.max(400, Math.min(4000, reticle.expires_ms || 1200)));
}

export interface PendingVideoFrame {
  width: number;
  height: number;
  mime: string;
  seq: number;
  payload: Uint8Array;
}

export interface VideoFrameCoalescer {
  enqueue(frame: PendingVideoFrame): void;
  clear(): void;
}

export async function drawVideoFrame(
  width: number,
  height: number,
  mime: string,
  payload: Uint8Array,
  isCurrent: () => boolean = () => true,
): Promise<void> {
  const canvas = canvasEl();
  if (!canvas || !isCurrent()) return;
  const copy = new Uint8Array(payload.byteLength);
  copy.set(payload);
  const blob = new Blob([copy.buffer], { type: mime });
  const bitmap = await createImageBitmap(blob);
  try {
    if (!isCurrent()) return;
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    canvas.getContext('2d')?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    fitVdisplayCanvasToStage();
    setEmptyState(false);
  } finally {
    bitmap.close();
  }
}

export function createVideoFrameCoalescer(
  isCurrent: () => boolean,
): VideoFrameCoalescer {
  let pending: PendingVideoFrame | null = null;
  let rendering = false;
  let lastRenderedSeq = -1;

  const drain = async (): Promise<void> => {
    if (rendering) return;
    rendering = true;
    try {
      while (pending && isCurrent()) {
        const next = pending;
        pending = null;
        if (next.seq < lastRenderedSeq) continue;
        try {
          await drawVideoFrame(next.width, next.height, next.mime, next.payload, isCurrent);
          if (isCurrent()) lastRenderedSeq = next.seq;
        } catch {
          /* ignore individual decode errors without desyncing E2EE stream */
        }
      }
    } finally {
      rendering = false;
      if (!isCurrent()) {
        pending = null;
      } else if (pending) {
        void drain();
      }
    }
  };

  return {
    enqueue(frame: PendingVideoFrame): void {
      if (!isCurrent()) return;
      if (frame.seq < lastRenderedSeq) return;
      if (pending && frame.seq < pending.seq) return;
      pending = frame;
      if (!rendering) void drain();
    },
    clear(): void {
      pending = null;
    },
  };
}

export function bindCanvasInteraction(
  getSummary: () => VirtualDisplaySessionSummary | null,
  sendFrame: (frame: VirtualDisplayFrame) => void,
): void {
  const canvas = canvasEl();
  if (!canvas) return;
  const mapEvt = (ev: MouseEvent): { x: number; y: number } => {
    const summary = getSummary();
    return mapClientPointToViewport(
      ev.clientX,
      ev.clientY,
      canvas.getBoundingClientRect(),
      summary?.width ?? canvas.width,
      summary?.height ?? canvas.height,
    );
  };
  const mouseButton = (b: number): 'left' | 'middle' | 'right' =>
    b === 1 ? 'middle' : b === 2 ? 'right' : 'left';
  const ensureHumanControl = (): boolean => {
    const summary = getSummary();
    if (!summary) return false;
    if (summary.control_mode !== 'human_control') {
      showTransientNotice('Click "Take Control" to interact with the virtual browser.');
      return false;
    }
    return true;
  };

  canvas.addEventListener('click', (ev) => {
    canvas.focus();
    if (!ensureHumanControl()) return;
    const pt = mapEvt(ev);
    sendFrame({
      kind: 'input',
      event: { kind: 'pointer', action: 'click', x: pt.x, y: pt.y, button: mouseButton(ev.button) },
    });
  });

  canvas.addEventListener('dblclick', (ev) => {
    if (!ensureHumanControl()) return;
    const pt = mapEvt(ev);
    sendFrame({
      kind: 'input',
      event: { kind: 'pointer', action: 'double_click', x: pt.x, y: pt.y, button: 'left' },
    });
  });

  canvas.addEventListener(
    'wheel',
    (ev) => {
      if (getSummary()?.control_mode !== 'human_control') return;
      ev.preventDefault();
      const pt = mapEvt(ev);
      sendFrame({
        kind: 'input',
        event: { kind: 'wheel', x: pt.x, y: pt.y, delta_x: ev.deltaX, delta_y: ev.deltaY },
      });
    },
    { passive: false },
  );

  for (const [evName, down] of [['keydown', true], ['keyup', false]] as const) {
    canvas.addEventListener(evName, (ev) => {
      if (getSummary()?.control_mode !== 'human_control' || ev.key === 'Escape') return;
      ev.preventDefault();
      ev.stopPropagation();
      sendFrame({
        kind: 'input',
        event: {
          kind: 'key',
          key: ev.key,
          down,
          shift: ev.shiftKey,
          ctrl: ev.ctrlKey,
          alt: ev.altKey,
          meta: ev.metaKey,
        },
      });
    });
  }
}
