const SCHED_DAY_NAMES = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const SCHED_INTERVAL_MAP = {
  '*/5 * * * *': 'Every 5 minutes',
  '*/15 * * * *': 'Every 15 minutes',
  '*/30 * * * *': 'Every 30 minutes',
  '0 * * * *': 'Every hour',
  '0 */2 * * *': 'Every 2 hours',
  '0 */4 * * *': 'Every 4 hours',
  '0 */6 * * *': 'Every 6 hours',
  '0 */12 * * *': 'Every 12 hours',
};

const schedBuilder = {
  mode: 'weekly',
  intervalCron: '*/30 * * * *',
  hour: 8,
  minute: 0,
  days: new Set([1, 2, 3, 4, 5]),
  dayOfMonth: 1,
  customCron: '0 8 * * 1-5',
};

function formatSchedClock12(h, m) {
  const suffix = h >= 12 ? 'PM' : 'AM';
  const h12 = (h % 12) || 12;
  return `${h12}:${String(m).padStart(2, '0')} ${suffix}`;
}

function ordinalDayNum(d) {
  const mod100 = d % 100;
  if (mod100 >= 11 && mod100 <= 13) return `${d}th`;
  const mod10 = d % 10;
  if (mod10 === 1) return `${d}st`;
  if (mod10 === 2) return `${d}nd`;
  if (mod10 === 3) return `${d}rd`;
  return `${d}th`;
}

function encodeDowField(daysSet) {
  const sorted = [...daysSet].sort((a, b) => a - b);
  if (!sorted.length || sorted.length === 7) return '*';
  const ranges = [];
  let start = sorted[0];
  let prev = sorted[0];
  for (let i = 1; i < sorted.length; i += 1) {
    if (sorted[i] === prev + 1) {
      prev = sorted[i];
    } else {
      ranges.push(start === prev ? `${start}` : `${start}-${prev}`);
      start = sorted[i];
      prev = sorted[i];
    }
  }
  ranges.push(start === prev ? `${start}` : `${start}-${prev}`);
  return ranges.join(',');
}

function parseDowFieldToSet(raw) {
  const out = new Set();
  for (const seg of String(raw || '').split(',')) {
    const mRange = /^([0-7])-([0-7])$/.exec(seg.trim());
    if (mRange) {
      const a = Number(mRange[1]);
      const b = Number(mRange[2]);
      if (a > b) return null;
      for (let d = a; d <= b; d += 1) out.add(d === 7 ? 0 : d);
    } else if (/^[0-7]$/.test(seg.trim())) {
      const d = Number(seg.trim());
      out.add(d === 7 ? 0 : d);
    } else {
      return null;
    }
  }
  return out.size ? out : null;
}

function buildCronFromBuilder() {
  if (schedBuilder.mode === 'interval') return schedBuilder.intervalCron;
  if (schedBuilder.mode === 'daily') return `${schedBuilder.minute} ${schedBuilder.hour} * * *`;
  if (schedBuilder.mode === 'weekly') {
    const dow = encodeDowField(schedBuilder.days);
    return `${schedBuilder.minute} ${schedBuilder.hour} * * ${dow}`;
  }
  if (schedBuilder.mode === 'monthly') {
    return `${schedBuilder.minute} ${schedBuilder.hour} ${schedBuilder.dayOfMonth} * *`;
  }
  return (schedBuilder.customCron || '').trim();
}

function describeBuilderHuman() {
  if (schedBuilder.mode === 'interval') {
    return SCHED_INTERVAL_MAP[schedBuilder.intervalCron] || schedBuilder.intervalCron;
  }
  const clock = formatSchedClock12(schedBuilder.hour, schedBuilder.minute);
  if (schedBuilder.mode === 'daily') return `Every day at ${clock}`;
  if (schedBuilder.mode === 'weekly') {
    const sorted = [...schedBuilder.days].sort((a, b) => a - b);
    const key = sorted.join(',');
    let label = 'Every day';
    if (key === '1,2,3,4,5') label = 'Weekdays';
    else if (key === '0,6') label = 'Weekends';
    else if (sorted.length > 0 && sorted.length < 7) {
      label = sorted.map((d) => SCHED_DAY_NAMES[d]).join(', ');
    }
    return `${label} at ${clock}`;
  }
  if (schedBuilder.mode === 'monthly') {
    return `Monthly on the ${ordinalDayNum(schedBuilder.dayOfMonth)} at ${clock}`;
  }
  return 'Custom cron expression (local time)';
}

function parseCronIntoBuilder(rawExpr) {
  const trimmed = String(rawExpr || '').trim();
  const aliasMap = {
    '@hourly': '0 * * * *',
    '@daily': '0 0 * * *',
    '@midnight': '0 0 * * *',
    '@weekly': '0 0 * * 0',
    '@monthly': '0 0 1 * *',
  };
  const expr = aliasMap[trimmed.toLowerCase()] || trimmed;
  if (SCHED_INTERVAL_MAP[expr]) {
    schedBuilder.mode = 'interval';
    schedBuilder.intervalCron = expr;
    schedBuilder.customCron = expr;
    return;
  }
  const parts = expr.split(/\s+/);
  if (parts.length === 5 && parts[3] === '*' && /^\d+$/.test(parts[0]) && /^\d+$/.test(parts[1])) {
    const m = Number(parts[0]);
    const h = Number(parts[1]);
    if (m >= 0 && m <= 59 && h >= 0 && h <= 23) {
      schedBuilder.hour = h;
      schedBuilder.minute = m;
      if (parts[2] === '*' && parts[4] === '*') {
        schedBuilder.mode = 'daily';
        schedBuilder.customCron = expr;
        return;
      }
      if (parts[2] === '*' && parts[4] !== '*') {
        const dows = parseDowFieldToSet(parts[4]);
        if (dows) {
          schedBuilder.mode = 'weekly';
          schedBuilder.days = dows;
          schedBuilder.customCron = expr;
          return;
        }
      }
      if (parts[4] === '*' && /^\d+$/.test(parts[2])) {
        const dom = Number(parts[2]);
        if (dom >= 1 && dom <= 31) {
          schedBuilder.mode = 'monthly';
          schedBuilder.dayOfMonth = dom;
          schedBuilder.customCron = expr;
          return;
        }
      }
    }
  }
  schedBuilder.mode = 'custom';
  schedBuilder.customCron = trimmed || '0 8 * * 1-5';
}

function syncScheduleBuilderUI() {
  const mode = schedBuilder.mode;
  const cronExpr = buildCronFromBuilder();
  if (mode !== 'custom') schedBuilder.customCron = cronExpr;

  const hiddenCron = $('rs-sched-cron');
  if (hiddenCron) hiddenCron.value = cronExpr;
  const customInp = $('rs-sched-cron-custom');
  if (customInp && document.activeElement !== customInp) customInp.value = schedBuilder.customCron;
  const summaryEl = $('rs-sched-summary');
  if (summaryEl) summaryEl.textContent = describeBuilderHuman();
  const previewEl = $('rs-sched-cron-preview');
  if (previewEl) previewEl.textContent = cronExpr || '—';

  const modesEl = $('rs-sched-modes');
  if (modesEl) {
    modesEl.querySelectorAll('button[data-sched-mode]').forEach((b) => {
      b.classList.toggle('active', b.dataset.schedMode === mode);
    });
  }
  const showTime = mode === 'daily' || mode === 'weekly' || mode === 'monthly';
  if ($('rs-sched-pane-interval')) $('rs-sched-pane-interval').hidden = mode !== 'interval';
  if ($('rs-sched-pane-time')) $('rs-sched-pane-time').hidden = !showTime;
  if ($('rs-sched-pane-weekly')) $('rs-sched-pane-weekly').hidden = mode !== 'weekly';
  if ($('rs-sched-pane-monthly')) $('rs-sched-pane-monthly').hidden = mode !== 'monthly';
  if ($('rs-sched-pane-custom')) $('rs-sched-pane-custom').hidden = mode !== 'custom';

  const timeStr = `${String(schedBuilder.hour).padStart(2, '0')}:${String(schedBuilder.minute).padStart(2, '0')}`;
  const timeInp = $('rs-sched-time');
  if (timeInp && document.activeElement !== timeInp) timeInp.value = timeStr;
  const timePresets = $('rs-sched-time-presets');
  if (timePresets) {
    timePresets.querySelectorAll('button[data-time]').forEach((b) => {
      b.classList.toggle('active', b.dataset.time === timeStr);
    });
  }
  const intChips = $('rs-sched-interval-chips');
  if (intChips) {
    intChips.querySelectorAll('button[data-interval-cron]').forEach((b) => {
      b.classList.toggle('active', b.dataset.intervalCron === schedBuilder.intervalCron);
    });
  }
  const dowRow = $('rs-sched-dow-row');
  if (dowRow) {
    dowRow.querySelectorAll('button[data-dow]').forEach((b) => {
      const on = schedBuilder.days.has(Number(b.dataset.dow));
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
    });
  }
  const dowKey = [...schedBuilder.days].sort((a, b) => a - b).join(',');
  const dowShortcuts = $('rs-sched-dow-shortcuts');
  if (dowShortcuts) {
    dowShortcuts.querySelectorAll('button[data-dow-set]').forEach((b) => {
      b.classList.toggle('active', b.dataset.dowSet === dowKey);
    });
  }
  const domGrid = $('rs-sched-dom-grid');
  if (domGrid) {
    domGrid.querySelectorAll('button[data-dom]').forEach((b) => {
      b.classList.toggle('active', Number(b.dataset.dom) === schedBuilder.dayOfMonth);
    });
  }
}

function renderSchedRecentCwds() {
  const wrap = $('rs-sched-recent-cwds');
  if (!wrap) return;
  const seen = new Set();
  const dirs = [state.cwd, shell.dataset.defaultCwd, ...(state.sessions || []).map((s) => s.cwd)]
    .map((d) => (d || '').trim())
    .filter((d) => d && !seen.has(d) && (seen.add(d), true))
    .slice(0, 6);
  const cur = ($('rs-sched-cwd') && $('rs-sched-cwd').value.trim()) || '';
  wrap.innerHTML = '';
  wrap.hidden = dirs.length <= 1;
  for (const dir of dirs) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'rs-quiet-chip rs-mono' + (dir === cur ? ' active' : '');
    b.textContent = dir.split('/').filter(Boolean).slice(-1)[0] || dir;
    b.title = dir;
    b.onclick = () => {
      $('rs-sched-cwd').value = dir;
      renderSchedRecentCwds();
    };
    wrap.appendChild(b);
  }
}

function resetScheduleForm() {
  $('rs-sched-id').value = '';
  $('rs-sched-form-title').textContent = 'New Scheduled Task';
  $('rs-sched-name').value = '';
  parseCronIntoBuilder('0 8 * * 1-5');
  syncScheduleBuilderUI();
  $('rs-sched-cwd').value = state.cwd || shell.dataset.defaultCwd || '';
  renderSchedRecentCwds();
  $('rs-sched-prompt').value = '';
  $('rs-sched-reuse').checked = false;
  const errEl = $('rs-sched-error');
  if (errEl) {
    errEl.textContent = '';
    errEl.hidden = true;
  }
  const sel = $('rs-sched-agent');
  sel.innerHTML = '<option value="">Default agent</option>';
  for (const a of state.agents || []) {
    const opt = document.createElement('option');
    opt.value = a.id;
    opt.textContent = a.label || a.id;
    sel.appendChild(opt);
  }
  if (state.activeAgentId) sel.value = state.activeAgentId;
}

function refreshSchedules() {
  if (window.htmx) {
    window.htmx.ajax('GET', `${basePrefix}/partials/schedules`, {
      target: '#rs-schedules-list',
      swap: 'innerHTML',
    });
  }
}

const openSchedulesDialog = () => {
  shell.classList.remove('show-mobile-sidebar');
  resetScheduleForm();
  $('rs-schedules-dialog').showModal();
  refreshSchedules();
};

if ($('rs-side-schedules-btn')) $('rs-side-schedules-btn').onclick = openSchedulesDialog;
$('rs-schedules-close').onclick = () => $('rs-schedules-dialog').close();
$('rs-sched-reset-btn').onclick = resetScheduleForm;

if ($('rs-sched-modes')) {
  $('rs-sched-modes').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-sched-mode]');
    if (!btn) return;
    schedBuilder.mode = btn.dataset.schedMode;
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-interval-chips')) {
  $('rs-sched-interval-chips').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-interval-cron]');
    if (!btn) return;
    schedBuilder.intervalCron = btn.dataset.intervalCron;
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-time')) {
  $('rs-sched-time').addEventListener('input', (ev) => {
    const [h, m] = String(ev.target.value || '08:00').split(':').map(Number);
    if (Number.isInteger(h) && Number.isInteger(m)) {
      schedBuilder.hour = h;
      schedBuilder.minute = m;
      syncScheduleBuilderUI();
    }
  });
}
if ($('rs-sched-time-presets')) {
  $('rs-sched-time-presets').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-time]');
    if (!btn) return;
    const [h, m] = btn.dataset.time.split(':').map(Number);
    schedBuilder.hour = h;
    schedBuilder.minute = m;
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-dow-row')) {
  $('rs-sched-dow-row').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-dow]');
    if (!btn) return;
    const d = Number(btn.dataset.dow);
    if (schedBuilder.days.has(d)) {
      if (schedBuilder.days.size > 1) schedBuilder.days.delete(d);
    } else {
      schedBuilder.days.add(d);
    }
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-dow-shortcuts')) {
  $('rs-sched-dow-shortcuts').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-dow-set]');
    if (!btn) return;
    schedBuilder.days = new Set(btn.dataset.dowSet.split(',').map(Number));
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-dom-grid')) {
  $('rs-sched-dom-grid').addEventListener('click', (ev) => {
    const btn = ev.target.closest('button[data-dom]');
    if (!btn) return;
    schedBuilder.dayOfMonth = Number(btn.dataset.dom);
    syncScheduleBuilderUI();
  });
}
if ($('rs-sched-cron-custom')) {
  $('rs-sched-cron-custom').addEventListener('input', (ev) => {
    schedBuilder.customCron = ev.target.value;
    syncScheduleBuilderUI();
  });
}

// Delegated handlers for Edit / Open Run buttons inside the HTMX-rendered schedule list.
$('rs-schedules-list').addEventListener('click', (ev) => {
  const openBtn = ev.target.closest('button[data-open-session]');
  if (openBtn) {
    $('rs-schedules-dialog').close();
    selectSession({
      sessionId: openBtn.dataset.openSession,
      cwd: openBtn.dataset.openCwd || state.cwd,
      title: openBtn.dataset.openTitle || null,
    });
    return;
  }
  const editBtn = ev.target.closest('button[data-edit-schedule]');
  if (editBtn) {
    try {
      const task = JSON.parse(editBtn.dataset.editSchedule || '{}');
      resetScheduleForm();
      $('rs-sched-id').value = task.id || '';
      $('rs-sched-form-title').textContent = `Edit: ${task.name || ''}`;
      $('rs-sched-name').value = task.name || '';
      parseCronIntoBuilder(task.cron_expr || '0 8 * * 1-5');
      syncScheduleBuilderUI();
      $('rs-sched-cwd').value = task.cwd || '';
      renderSchedRecentCwds();
      $('rs-sched-prompt').value = task.prompt || '';
      $('rs-sched-reuse').checked = Boolean(task.reuse_session);
      $('rs-sched-agent').value = task.agent_id || '';
      $('rs-sched-name').focus();
    } catch {}
  }
});

// Reset the form when the HTMX POST /partials/schedules succeeds.
document.body.addEventListener('rsScheduleSaved', () => {
  resetScheduleForm();
});
