function resetScheduleForm() {
  $('rs-sched-id').value = '';
  $('rs-sched-form-title').textContent = 'New Scheduled Task';
  $('rs-sched-name').value = '';
  $('rs-sched-cron').value = '0 8 * * 1-5';
  $('rs-sched-cwd').value = state.cwd || shell.dataset.defaultCwd || '';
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
$('rs-sched-presets').querySelectorAll('button[data-cron]').forEach((btn) => {
  btn.onclick = () => { $('rs-sched-cron').value = btn.dataset.cron; };
});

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
      $('rs-sched-cron').value = task.cron_expr || '';
      $('rs-sched-cwd').value = task.cwd || '';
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
