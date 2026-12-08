/** Cron expression builder, parser, formatter, and builder DOM controller for Scheduled Tasks. */
import { $ } from '@rs/dom';

export const SCHED_DAY_NAMES: readonly string[] = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

export const SCHED_INTERVAL_MAP: Readonly<Record<string, string>> = {
  '*/5 * * * *': 'Every 5 minutes',
  '*/15 * * * *': 'Every 15 minutes',
  '*/30 * * * *': 'Every 30 minutes',
  '0 * * * *': 'Every hour',
  '0 */2 * * *': 'Every 2 hours',
  '0 */4 * * *': 'Every 4 hours',
  '0 */6 * * *': 'Every 6 hours',
  '0 */12 * * *': 'Every 12 hours',
};

const CRON_ALIAS_MAP: Readonly<Record<string, string>> = {
  '@hourly': '0 * * * *',
  '@daily': '0 0 * * *',
  '@midnight': '0 0 * * *',
  '@weekly': '0 0 * * 0',
  '@monthly': '0 0 1 * *',
};

export type ScheduleBuilderMode = 'interval' | 'daily' | 'weekly' | 'monthly' | 'custom';

export interface ScheduleBuilderState {
  mode: ScheduleBuilderMode;
  intervalCron: string;
  hour: number;
  minute: number;
  days: Set<number>;
  dayOfMonth: number;
  customCron: string;
}

export const schedBuilder: ScheduleBuilderState = {
  mode: 'weekly',
  intervalCron: '*/30 * * * *',
  hour: 8,
  minute: 0,
  days: new Set([1, 2, 3, 4, 5]),
  dayOfMonth: 1,
  customCron: '0 8 * * 1-5',
};

export const isScheduleBuilderMode = (v: string | undefined): v is ScheduleBuilderMode =>
  v === 'interval' || v === 'daily' || v === 'weekly' || v === 'monthly' || v === 'custom';

export function formatSchedClock12(h: number, m: number): string {
  return `${(h % 12) || 12}:${String(m).padStart(2, '0')} ${h >= 12 ? 'PM' : 'AM'}`;
}

export function ordinalDayNum(d: number): string {
  const mod100 = d % 100;
  if (mod100 >= 11 && mod100 <= 13) return `${d}th`;
  const mod10 = d % 10;
  return mod10 === 1 ? `${d}st` : mod10 === 2 ? `${d}nd` : mod10 === 3 ? `${d}rd` : `${d}th`;
}

export function encodeDowField(daysSet: Iterable<number>): string {
  const sorted = [...daysSet].sort((a, b) => a - b);
  const first = sorted[0];
  if (first === undefined || sorted.length === 7) return '*';
  const ranges: string[] = [];
  let start = first;
  let prev = first;
  for (const cur of sorted.slice(1)) {
    if (cur === prev + 1) {
      prev = cur;
    } else {
      ranges.push(start === prev ? `${start}` : `${start}-${prev}`);
      start = cur;
      prev = cur;
    }
  }
  ranges.push(start === prev ? `${start}` : `${start}-${prev}`);
  return ranges.join(',');
}

export function parseDowFieldToSet(raw: string | null | undefined): Set<number> | null {
  const out = new Set<number>();
  for (const seg of String(raw || '').split(',')) {
    const trimmed = seg.trim();
    const mRange = /^([0-7])-([0-7])$/.exec(trimmed);
    if (mRange) {
      const a = Number(mRange[1]);
      const b = Number(mRange[2]);
      if (a > b) return null;
      for (let d = a; d <= b; d += 1) out.add(d === 7 ? 0 : d);
    } else if (/^[0-7]$/.test(trimmed)) {
      const d = Number(trimmed);
      out.add(d === 7 ? 0 : d);
    } else {
      return null;
    }
  }
  return out.size ? out : null;
}

export function buildCronFromBuilder(): string {
  if (schedBuilder.mode === 'interval') return schedBuilder.intervalCron;
  if (schedBuilder.mode === 'daily') return `${schedBuilder.minute} ${schedBuilder.hour} * * *`;
  if (schedBuilder.mode === 'weekly') {
    return `${schedBuilder.minute} ${schedBuilder.hour} * * ${encodeDowField(schedBuilder.days)}`;
  }
  if (schedBuilder.mode === 'monthly') {
    return `${schedBuilder.minute} ${schedBuilder.hour} ${schedBuilder.dayOfMonth} * *`;
  }
  return (schedBuilder.customCron || '').trim();
}

export function describeBuilderHuman(): string {
  if (schedBuilder.mode === 'interval') {
    return SCHED_INTERVAL_MAP[schedBuilder.intervalCron] || schedBuilder.intervalCron;
  }
  const clock = formatSchedClock12(schedBuilder.hour, schedBuilder.minute);
  if (schedBuilder.mode === 'daily') return `Every day at ${clock}`;
  if (schedBuilder.mode === 'weekly') {
    const sorted = [...schedBuilder.days].sort((a, b) => a - b);
    const key = sorted.join(',');
    const label = key === '1,2,3,4,5'
      ? 'Weekdays'
      : key === '0,6'
      ? 'Weekends'
      : sorted.length > 0 && sorted.length < 7
      ? sorted.map((d) => SCHED_DAY_NAMES[d] ?? String(d)).join(', ')
      : 'Every day';
    return `${label} at ${clock}`;
  }
  if (schedBuilder.mode === 'monthly') {
    return `Monthly on the ${ordinalDayNum(schedBuilder.dayOfMonth)} at ${clock}`;
  }
  return 'Custom cron expression (local time)';
}

export function parseCronIntoBuilder(rawExpr: string | null | undefined): void {
  const trimmed = String(rawExpr || '').trim();
  const expr = CRON_ALIAS_MAP[trimmed.toLowerCase()] || trimmed;
  const finish = (mode: ScheduleBuilderMode, custom = expr): void => {
    schedBuilder.mode = mode;
    schedBuilder.customCron = custom;
  };
  if (SCHED_INTERVAL_MAP[expr]) {
    schedBuilder.intervalCron = expr;
    return finish('interval');
  }
  const parts = expr.split(/\s+/);
  const [pMin, pHour, pDom, pMon, pDow] = parts;
  if (
    parts.length === 5 && pMin !== undefined && pHour !== undefined && pDom !== undefined &&
    pMon === '*' && pDow !== undefined && /^\d+$/.test(pMin) && /^\d+$/.test(pHour)
  ) {
    const m = Number(pMin);
    const h = Number(pHour);
    if (m >= 0 && m <= 59 && h >= 0 && h <= 23) {
      schedBuilder.hour = h;
      schedBuilder.minute = m;
      if (pDom === '*' && pDow === '*') return finish('daily');
      if (pDom === '*' && pDow !== '*') {
        const dows = parseDowFieldToSet(pDow);
        if (dows) {
          schedBuilder.days = dows;
          return finish('weekly');
        }
      }
      if (pDow === '*' && /^\d+$/.test(pDom)) {
        const dom = Number(pDom);
        if (dom >= 1 && dom <= 31) {
          schedBuilder.dayOfMonth = dom;
          return finish('monthly');
        }
      }
    }
  }
  finish('custom', trimmed || '0 8 * * 1-5');
}

const toggleBtns = (
  parentId: string,
  sel: string,
  pred: (b: HTMLButtonElement) => boolean,
): void => {
  $(parentId)?.querySelectorAll<HTMLButtonElement>(sel).forEach((b) =>
    b.classList.toggle('active', pred(b))
  );
};

const closestBuilderBtn = (ev: Event, sel: string): HTMLButtonElement | null =>
  ev.target instanceof Element ? ev.target.closest<HTMLButtonElement>(sel) : null;

export function syncScheduleBuilderDom(onChange?: () => void): void {
  const mode = schedBuilder.mode;
  const cronExpr = buildCronFromBuilder();
  if (mode !== 'custom') schedBuilder.customCron = cronExpr;

  const activeEl = typeof document !== 'undefined' ? document.activeElement : null;
  const cronInp = $<HTMLInputElement>('rs-sched-cron');
  if (cronInp) cronInp.value = cronExpr;
  const customInp = $<HTMLInputElement>('rs-sched-cron-custom');
  if (customInp && activeEl !== customInp) customInp.value = schedBuilder.customCron;
  const summaryEl = $('rs-sched-summary');
  if (summaryEl) summaryEl.textContent = describeBuilderHuman();
  const previewEl = $('rs-sched-cron-preview');
  if (previewEl) previewEl.textContent = cronExpr || '—';

  toggleBtns('rs-sched-modes', 'button[data-sched-mode]', (b) => b.dataset.schedMode === mode);
  const showTime = mode === 'daily' || mode === 'weekly' || mode === 'monthly';
  const panes: ReadonlyArray<[string, boolean]> = [
    ['rs-sched-pane-interval', mode !== 'interval'],
    ['rs-sched-pane-time', !showTime],
    ['rs-sched-pane-weekly', mode !== 'weekly'],
    ['rs-sched-pane-monthly', mode !== 'monthly'],
    ['rs-sched-pane-custom', mode !== 'custom'],
  ];
  for (const [id, hidden] of panes) {
    const el = $(id);
    if (el) el.hidden = hidden;
  }

  const timeStr = `${String(schedBuilder.hour).padStart(2, '0')}:${
    String(schedBuilder.minute).padStart(2, '0')
  }`;
  const timeInp = $<HTMLInputElement>('rs-sched-time');
  if (timeInp && activeEl !== timeInp) timeInp.value = timeStr;
  toggleBtns('rs-sched-time-presets', 'button[data-time]', (b) => b.dataset.time === timeStr);
  toggleBtns(
    'rs-sched-interval-chips',
    'button[data-interval-cron]',
    (b) => b.dataset.intervalCron === schedBuilder.intervalCron,
  );
  $('rs-sched-dow-row')?.querySelectorAll<HTMLButtonElement>('button[data-dow]').forEach((b) => {
    const on = schedBuilder.days.has(Number(b.dataset.dow));
    b.classList.toggle('active', on);
    b.setAttribute('aria-pressed', on ? 'true' : 'false');
  });
  const dowKey = [...schedBuilder.days].sort((a, b) => a - b).join(',');
  toggleBtns('rs-sched-dow-shortcuts', 'button[data-dow-set]', (b) => b.dataset.dowSet === dowKey);
  toggleBtns(
    'rs-sched-dom-grid',
    'button[data-dom]',
    (b) => Number(b.dataset.dom) === schedBuilder.dayOfMonth,
  );
  onChange?.();
}

export function bindScheduleBuilderEvents(
  bindOnce: (
    target: EventTarget | null,
    evName: string,
    fn: (ev: Event) => void,
    capture?: boolean,
  ) => void,
  onSync: () => void,
): void {
  const applyTime = (raw: string): void => {
    const [h, m] = raw.split(':').map(Number);
    if (h !== undefined && m !== undefined && Number.isInteger(h) && Number.isInteger(m)) {
      schedBuilder.hour = h;
      schedBuilder.minute = m;
      onSync();
    }
  };
  bindOnce($('rs-sched-modes'), 'click', (ev: Event) => {
    const mode = closestBuilderBtn(ev, 'button[data-sched-mode]')?.dataset.schedMode;
    if (!isScheduleBuilderMode(mode)) return;
    schedBuilder.mode = mode;
    onSync();
  });
  bindOnce($('rs-sched-interval-chips'), 'click', (ev: Event) => {
    const cron = closestBuilderBtn(ev, 'button[data-interval-cron]')?.dataset.intervalCron;
    if (!cron) return;
    schedBuilder.intervalCron = cron;
    onSync();
  });
  const timeEl = $<HTMLInputElement>('rs-sched-time');
  bindOnce(timeEl, 'input', () => applyTime(timeEl?.value || '08:00'));
  bindOnce($('rs-sched-time-presets'), 'click', (ev: Event) => {
    const raw = closestBuilderBtn(ev, 'button[data-time]')?.dataset.time;
    if (raw) applyTime(raw);
  });
  bindOnce($('rs-sched-dow-row'), 'click', (ev: Event) => {
    const raw = closestBuilderBtn(ev, 'button[data-dow]')?.dataset.dow;
    const d = raw === undefined ? NaN : Number(raw);
    if (!Number.isInteger(d)) return;
    if (schedBuilder.days.has(d)) {
      if (schedBuilder.days.size > 1) schedBuilder.days.delete(d);
    } else {
      schedBuilder.days.add(d);
    }
    onSync();
  });
  bindOnce($('rs-sched-dow-shortcuts'), 'click', (ev: Event) => {
    const raw = closestBuilderBtn(ev, 'button[data-dow-set]')?.dataset.dowSet;
    if (!raw) return;
    schedBuilder.days = new Set(raw.split(',').map(Number));
    onSync();
  });
  bindOnce($('rs-sched-dom-grid'), 'click', (ev: Event) => {
    const raw = closestBuilderBtn(ev, 'button[data-dom]')?.dataset.dom;
    const dom = raw === undefined ? NaN : Number(raw);
    if (!Number.isInteger(dom)) return;
    schedBuilder.dayOfMonth = dom;
    onSync();
  });
  const customInp = $<HTMLInputElement>('rs-sched-cron-custom');
  bindOnce(customInp, 'input', () => {
    if (!customInp) return;
    schedBuilder.customCron = customInp.value;
    onSync();
  });
}
