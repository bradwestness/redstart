function timelineItemKeyAndSig(item, idx, lastUserIdx) {
  if (item.type === 'user') {
    const b = item.body || '';
    return [`u:${idx}`, `${b.length}:${b.slice(-24)}`];
  }
  if (item.type === 'tool') {
    const qList = parseAskQuestionTool(item.title, item.rawObj);
    const qAns = qList && (idx < lastUserIdx || item.status === 'completed');
    const k = `t:${item.toolCallId || idx}`;
    return [k, `${item.status || ''}:${(item.title || '').length}:${(item.detail || '').length}:${qAns ? 1 : 0}:${item.rawObj ? 1 : 0}`];
  }
  if (item.type === 'permission') {
    return [`p:${item.requestId || idx}`, `${item.resolved || ''}:${(item.options || []).length}`];
  }
  const th = item.thought || '';
  const bd = item.body || '';
  return [`a:${idx}`, `${th.length}:${bd.length}:${bd.slice(-24)}`];
}

function patchAgentNode(div, item, idx) {
  if (item.thought) {
    const thoughtKey = `thought:${idx}`;
    let td = div.querySelector(':scope > details.rs-thought');
    if (!td) {
      td = document.createElement('details');
      td.className = 'rs-thought';
      td.open = state.expandedDetails.has(thoughtKey);
      const sum = document.createElement('summary');
      sum.textContent = 'Thought';
      const contentDiv = document.createElement('div');
      td.append(sum, contentDiv);
      td.addEventListener('toggle', () => {
        if (td.open) state.expandedDetails.add(thoughtKey);
        else state.expandedDetails.delete(thoughtKey);
      });
      div.prepend(td);
    }
    const contentDiv = td.querySelector(':scope > div');
    if (contentDiv && contentDiv.textContent !== item.thought) {
      contentDiv.textContent = item.thought;
    }
  }
  if (item.body) {
    let body = div.querySelector(':scope > .rs-agent-body');
    if (!body) {
      body = document.createElement('div');
      body.className = 'rs-agent-body';
      div.appendChild(body);
    }
    body.innerHTML = renderMarkdown(item.body);
    body.querySelectorAll('.rs-copy-code').forEach((btn) => {
      btn.onclick = () => {
        navigator.clipboard.writeText(decodeURIComponent(btn.dataset.code || ''));
        btn.innerHTML = lucideSvg('check', 13);
        setTimeout(() => { btn.innerHTML = lucideSvg('copy', 13); }, 1200);
      };
    });
    let footer = div.querySelector(':scope > .rs-agent-footer');
    if (!footer) {
      footer = document.createElement('div');
      footer.className = 'rs-agent-footer';
      const tokSpan = document.createElement('span');
      tokSpan.className = 'rs-mono rs-tok-span';
      const copyBtn = document.createElement('button');
      copyBtn.type = 'button'; copyBtn.className = 'rs-mini-icon-btn'; copyBtn.title = 'Copy reply'; copyBtn.innerHTML = lucideSvg('copy', 14);
      footer.append(tokSpan, copyBtn);
      div.appendChild(footer);
    }
    const tokSpan = footer.querySelector('.rs-tok-span');
    if (tokSpan) tokSpan.textContent = `~${Math.max(1, Math.floor(item.body.length / 4))} out`;
    const copyBtn = footer.querySelector('button');
    if (copyBtn) {
      copyBtn.onclick = () => {
        navigator.clipboard.writeText(item.body);
        copyBtn.innerHTML = lucideSvg('check', 14);
        setTimeout(() => { copyBtn.innerHTML = lucideSvg('copy', 14); }, 1200);
      };
    }
  }
}

function renderTimeline(forceReset = false) {
  const el = $('rs-timeline');
  const prevScrollTop = el.scrollTop;
  if (forceReset) el.innerHTML = '';
  const loadingStub = el.querySelector(':scope > .rs-loading-stub');
  if (loadingStub) loadingStub.remove();

  let workingEl = el.querySelector(':scope > .rs-working-row');
  if (workingEl) workingEl.remove();

  let lastUserIdx = -1;
  state.items.forEach((it, idx) => { if (it.type === 'user') lastUserIdx = idx; });

  const commitNode = (idx, key, sig, node) => {
    node.dataset.rsKey = key;
    node.dataset.rsSig = sig;
    const existing = el.children[idx];
    if (existing) existing.replaceWith(node);
    else el.appendChild(node);
  };

  const buildSingleNode = (item, idx) => {
    if (item.type === 'user') {
      const div = document.createElement('div');
      div.className = 'rs-user-msg';
      div.innerHTML = `<span class="rs-user-chev">${lucideSvg('chevronRight', 15)}</span><span>${escapeHtml(item.body)}</span>`;
      return div;
    }
    if (item.type === 'tool') {
      const qList = parseAskQuestionTool(item.title, item.rawObj);
      const qAnswered = qList && (idx < lastUserIdx || item.status === 'completed');
      if (qList && !qAnswered) {
        const div = document.createElement('div');
        div.className = 'rs-perm-card';
        div.innerHTML = `<strong>${qList.length === 1 ? 'Question' : `Questions (${qList.length})`}</strong>`;
        const form = document.createElement('form');
        form.style.cssText = 'display:flex;flex-direction:column;gap:0.65rem;margin:0;';
        qList.forEach((q, qIdx) => {
          const fs = document.createElement('div');
          fs.style.cssText = 'display:flex;flex-direction:column;gap:0.35rem;';
          const headerHtml = q.header ? `<span class="rs-branch-pill rs-mono" style="align-self:flex-start">${escapeHtml(q.header)}</span>` : '';
          fs.innerHTML = `${headerHtml}<div><strong>${escapeHtml(q.question)}</strong></div>`;
          const inputType = q.multiSelect ? 'checkbox' : 'radio';
          const groupName = `rs-tq-${idx}-${qIdx}`;
          (q.options || []).forEach((opt, oIdx) => {
            const lbl = document.createElement('label');
            lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.45rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
            const inp = document.createElement('input');
            inp.type = inputType;
            inp.name = groupName;
            inp.value = opt.label;
            inp.style.margin = '0.2rem 0 0 0';
            if (!q.multiSelect && oIdx === 0) inp.checked = true;
            const txt = document.createElement('span');
            txt.innerHTML = `<span>${escapeHtml(opt.label)}</span>${opt.description ? `<div class="rs-muted" style="font-size:0.78rem">${escapeHtml(opt.description)}</div>` : ''}`;
            lbl.appendChild(inp);
            lbl.appendChild(txt);
            fs.appendChild(lbl);
          });
          const otherLbl = document.createElement('label');
          otherLbl.style.cssText = 'display:flex;align-items:center;gap:0.45rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:8px;cursor:pointer;margin:0;';
          const otherInp = document.createElement('input');
          otherInp.type = inputType;
          otherInp.name = groupName;
          otherInp.value = '__other__';
          otherInp.style.margin = '0';
          const otherText = document.createElement('input');
          otherText.type = 'text';
          otherText.placeholder = 'Other…';
          otherText.style.cssText = 'margin:0;padding:0.2rem 0.45rem;font-size:0.84rem;height:auto;flex:1;';
          otherText.onfocus = () => { otherInp.checked = true; };
          otherLbl.appendChild(otherInp);
          otherLbl.appendChild(otherText);
          fs.appendChild(otherLbl);
          form.appendChild(fs);
        });
        const actions = document.createElement('div');
        actions.style.cssText = 'display:flex;gap:0.5rem;';
        const submitBtn = document.createElement('button');
        submitBtn.type = 'submit';
        submitBtn.textContent = 'Send Answer';
        actions.appendChild(submitBtn);
        form.appendChild(actions);
        form.onsubmit = (e) => {
          e.preventDefault();
          const parts = [];
          qList.forEach((q, qIdx) => {
            const groupName = `rs-tq-${idx}-${qIdx}`;
            const checked = [...form.querySelectorAll(`input[name="${groupName}"]:checked`)];
            const vals = [];
            for (const c of checked) {
              if (c.value === '__other__') {
                const custom = c.parentElement.querySelector('input[type="text"]').value.trim();
                if (custom) vals.push(custom);
              } else {
                vals.push(c.value);
              }
            }
            if (vals.length) {
              const ans = q.multiSelect ? vals.join(', ') : vals[vals.length - 1];
              parts.push(qList.length === 1 ? ans : `${qIdx + 1}. ${ans}`);
            }
          });
          const reply = parts.join('\n').trim();
          if (!reply) return;
          $('rs-prompt-input').value = reply;
          $('rs-composer-form').requestSubmit();
        };
        div.appendChild(form);
        return div;
      }
      const d = document.createElement('details');
      d.className = 'rs-tool-card';
      const detailKey = `tool:${item.toolCallId || idx}`;
      const normStatus = String(item.status || 'in_progress').toLowerCase();
      const effectiveDone = normStatus === 'completed' || Boolean(qAnswered);
      const isFailed = normStatus === 'failed' || normStatus === 'error';
      const isCancelled = normStatus === 'cancelled' || normStatus === 'canceled';
      const icon = effectiveDone
        ? `<span style="color:#4ade80">${lucideSvg('checkCircle', 14)}</span>`
        : (isFailed
          ? `<span style="color:#f87171">${lucideSvg('x', 14)}</span>`
          : (isCancelled
            ? `<span class="rs-muted">${lucideSvg('x', 14)}</span>`
            : `<span style="color:var(--rs-accent)">${lucideSvg('chevronRight', 14)}</span>`));
      const statusPill = isCancelled
        ? '<span class="rs-mono rs-muted" style="font-size:0.7rem;">Cancelled</span>'
        : (isFailed ? '<span class="rs-mono" style="font-size:0.7rem;color:#f87171;">Failed</span>' : '');
      const mediaTarget = resolveToolMediaTarget(item.title, item.kind, item.detail, state.cwd);
      if (mediaTarget) {
        const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:var(--rs-accent);">${escapeHtml(mediaTarget.badgeLabel)}</span>`;
        d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;" title="${escapeHtml(item.title)}">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(`File ${mediaTarget.fileName}`)}</span>${statusPill}${badgeHtml}</summary><div class="rs-tool-media-slot" style="padding:0.45rem 0.65rem;font-size:0.82rem;"><span class="rs-muted">Expand to load preview…</span></div>`;
        let loaded = false;
        d.addEventListener('toggle', () => {
          if (d.open) state.expandedDetails.add(detailKey);
          else state.expandedDetails.delete(detailKey);
          if (!d.open || loaded) return;
          loaded = true;
          const slot = d.querySelector('.rs-tool-media-slot');
          if (slot) loadToolMediaPreview(slot, mediaTarget, item.detail || '');
        });
        if (state.expandedDetails.has(detailKey)) d.open = true;
      } else if (qList) {
        const badgeHtml = `<span class="rs-mono" style="font-size:0.72rem;color:#4ade80;">Answered</span>`;
        const summaryTitle = qList[0].question || item.title;
        const bodyHtml = `<div style="padding:0.45rem 0.65rem;font-size:0.82rem;">${qList.map((q) => `<div><strong>${escapeHtml(q.question)}</strong></div>${(q.options || []).map((o) => `<div class="rs-muted">• ${escapeHtml(o.label)}</div>`).join('')}`).join('')}</div>`;
        d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(summaryTitle)}</span>${badgeHtml}</summary>${bodyHtml}`;
        d.open = state.expandedDetails.has(detailKey);
        d.addEventListener('toggle', () => {
          if (d.open) state.expandedDetails.add(detailKey);
          else state.expandedDetails.delete(detailKey);
        });
      } else {
        const { badgeHtml, bodyHtml } = renderWellKnownOrDetail(item.title, item.detail, item.rawObj);
        const compactTitle = typeof formatCompactWebToolTitle === 'function'
          ? formatCompactWebToolTitle(item.title)
          : item.title;
        d.innerHTML = `<summary style="display:flex;align-items:center;gap:0.4rem;" title="${escapeHtml(item.title)}">${icon}<span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escapeHtml(compactTitle)}</span>${statusPill}${badgeHtml}</summary>${bodyHtml}`;
        d.open = state.expandedDetails.has(detailKey);
        d.addEventListener('toggle', () => {
          if (d.open) state.expandedDetails.add(detailKey);
          else state.expandedDetails.delete(detailKey);
        });
      }
      return d;
    }
    if (item.type === 'permission') {
      const div = document.createElement('div');
      div.className = 'rs-perm-card';
      const qs = Array.isArray(item.questions) ? item.questions : [];
      if (qs.length > 0) {
        div.innerHTML = `<strong>${qs.length === 1 ? 'Question' : `Questions (${qs.length})`}</strong>`;
        if (item.resolved) {
          div.innerHTML += `<div class="rs-muted">Answered: ${escapeHtml(item.resolved)}</div>`;
        } else {
          const form = document.createElement('form');
          form.style.cssText = 'display:flex;flex-direction:column;gap:0.65rem;margin:0;';
          qs.forEach((q, qIdx) => {
            const fs = document.createElement('div');
            fs.style.cssText = 'display:flex;flex-direction:column;gap:0.35rem;';
            const headerHtml = q.header ? `<span class="rs-branch-pill rs-mono" style="align-self:flex-start">${escapeHtml(q.header)}</span>` : '';
            fs.innerHTML = `${headerHtml}<div><strong>${escapeHtml(q.question)}</strong></div>`;
            const inputType = q.multiSelect ? 'checkbox' : 'radio';
            const fieldName = `q_${qIdx}`;
            (q.options || []).forEach((opt, oIdx) => {
              const lbl = document.createElement('label');
              lbl.style.cssText = 'display:flex;align-items:flex-start;gap:0.5rem;padding:0.4rem 0.55rem;border:1px solid var(--rs-border);border-radius:0.5rem;cursor:pointer;margin:0;';
              lbl.innerHTML = `<input type="${inputType}" name="${fieldName}" value="${escapeHtml(opt.label)}" ${!q.multiSelect && oIdx === 0 ? 'checked' : ''} style="margin-top:0.2rem"><span><strong>${escapeHtml(opt.label)}</strong>${opt.description ? `<br><small class="rs-muted">${escapeHtml(opt.description)}</small>` : ''}</span>`;
              fs.appendChild(lbl);
            });
            const otherWrap = document.createElement('div');
            otherWrap.style.cssText = 'display:flex;align-items:center;gap:0.5rem;';
            otherWrap.innerHTML = `<input type="${inputType}" name="${fieldName}" value="__other__" style="margin:0"><input type="text" data-other="${qIdx}" placeholder="Other (type custom answer)…" style="margin:0;padding:0.3rem 0.5rem;font-size:0.85rem;">`;
            const otherInput = otherWrap.querySelector('input[type="text"]');
            const otherToggle = otherWrap.querySelector(`input[type="${inputType}"]`);
            otherInput.onfocus = () => { otherToggle.checked = true; };
            fs.appendChild(otherWrap);
            form.appendChild(fs);
          });
          const row = document.createElement('div');
          row.className = 'rs-chips';
          const submitOpt = (item.options || []).find((o) => String(o.kind || '').includes('allow')) || (item.options || [])[0];
          const cancelOpt = (item.options || []).find((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel') || null;
          const submitBtn = document.createElement('button');
          submitBtn.type = 'submit'; submitBtn.className = 'rs-sm-btn'; submitBtn.textContent = (submitOpt && submitOpt.name) || 'Submit';
          const cancelBtn = document.createElement('button');
          cancelBtn.type = 'button'; cancelBtn.className = 'outline secondary rs-sm-btn'; cancelBtn.textContent = (cancelOpt && cancelOpt.name) || 'Cancel';
          cancelBtn.onclick = () => respondPermission(item, cancelOpt);
          row.appendChild(submitBtn);
          row.appendChild(cancelBtn);
          form.appendChild(row);
          form.onsubmit = (ev) => {
            ev.preventDefault();
            const answers = {};
            qs.forEach((q, qIdx) => {
              const fieldName = `q_${qIdx}`;
              const checked = Array.from(form.querySelectorAll(`input[name="${fieldName}"]:checked`)).map((el) => {
                if (el.value === '__other__') {
                  return (form.querySelector(`input[data-other="${qIdx}"]`).value || '').trim();
                }
                return el.value;
              }).filter(Boolean);
              if (checked.length) answers[String(qIdx)] = q.multiSelect ? checked.join(', ') : checked[checked.length - 1];
            });
            respondPermission(item, submitOpt, answers);
          };
          div.appendChild(form);
        }
      } else {
        div.innerHTML = `<strong>Permission Requested</strong><div class="rs-mono">${escapeHtml(item.title)}</div>`;
        if (item.resolved) {
          div.innerHTML += `<div class="rs-muted">Decision: ${escapeHtml(item.resolved)}</div>`;
        } else {
          const row = document.createElement('div');
          row.className = 'rs-chips';
          const hasReject = (item.options || []).some((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel');
          for (const opt of item.options || []) {
            const b = document.createElement('button');
            const isReject = String(opt.kind || '').includes('reject') || opt.optionId === 'cancel';
            b.type = 'button'; b.className = isReject ? 'outline secondary rs-sm-btn' : 'rs-sm-btn'; b.textContent = opt.name;
            b.onclick = () => respondPermission(item, opt);
            row.appendChild(b);
          }
          if (!hasReject) {
            const deny = document.createElement('button');
            deny.type = 'button'; deny.className = 'outline secondary rs-sm-btn'; deny.textContent = 'Deny';
            deny.onclick = () => respondPermission(item, null);
            row.appendChild(deny);
          }
          div.appendChild(row);
        }
      }
      return div;
    }
    const div = document.createElement('div');
    div.className = 'rs-agent-msg';
    patchAgentNode(div, item, idx);
    return div;
  };

  const displayEntries = typeof groupWebTimelineEntries === 'function'
    ? groupWebTimelineEntries(state.items, state.isGenerating, lastUserIdx)
    : state.items.map((item, idx) => ({ kind: 'single', item, idx }));

  displayEntries.forEach((entry, renderIdx) => {
    if (entry.kind === 'group') {
      const existing = el.children[renderIdx];
      if (existing && existing.dataset.rsKey === entry.key && existing.dataset.rsSig === entry.sig) {
        return;
      }
      const grp = document.createElement('details');
      grp.className = 'rs-tool-group';
      grp.open = state.expandedDetails.has(entry.key);
      const sum = document.createElement('summary');
      sum.className = 'rs-tool-group-sum';
      sum.innerHTML = `<span style="color:#4ade80;display:inline-flex">${lucideSvg('checkCircle', 14)}</span><span class="rs-tool-group-label rs-mono">${escapeHtml(entry.summary)}</span><span class="rs-tool-group-count rs-mono">${entry.toolCount}</span>`;
      const body = document.createElement('div');
      body.className = 'rs-tool-group-body';
      for (const child of entry.entries) {
        body.appendChild(buildSingleNode(child.item, child.idx));
      }
      grp.append(sum, body);
      grp.addEventListener('toggle', () => {
        if (grp.open) state.expandedDetails.add(entry.key);
        else state.expandedDetails.delete(entry.key);
      });
      commitNode(renderIdx, entry.key, entry.sig, grp);
      return;
    }
    const { item, idx } = entry;
    const [key, sig] = timelineItemKeyAndSig(item, idx, lastUserIdx);
    const existing = el.children[renderIdx];
    if (existing && existing.dataset.rsKey === key) {
      if (existing.dataset.rsSig === sig) return;
      if (item.type === 'agent' && existing.classList.contains('rs-agent-msg')) {
        patchAgentNode(existing, item, idx);
        existing.dataset.rsSig = sig;
        return;
      }
    }
    commitNode(renderIdx, key, sig, buildSingleNode(item, idx));
  });
  while (el.children.length > displayEntries.length) {
    el.lastElementChild.remove();
  }
  if (state.isGenerating && state.activityLabel) {
    if (!workingEl) {
      workingEl = document.createElement('div');
      workingEl.className = 'rs-working-row';
    }
    const nextHtml = `<span class="rs-working-spinner" aria-hidden="true"></span><span>${escapeHtml(state.activityLabel)}</span>`;
    if (workingEl.innerHTML !== nextHtml) workingEl.innerHTML = nextHtml;
    el.appendChild(workingEl);
  }
  if (state.isPinnedToBottom) {
    el.scrollTop = el.scrollHeight;
  } else {
    el.scrollTop = prevScrollTop;
  }
  updateJumpLatestBtn();
}

function setLiveActivity(label) {
  const nextLabel = label ? String(label) : null;
  const nextGen = Boolean(nextLabel);
  const changed = state.isGenerating !== nextGen || state.activityLabel !== nextLabel;
  state.isGenerating = nextGen;
  state.activityLabel = nextLabel;
  const stopBtn = $('rs-stop-btn');
  const pill = $('rs-activity-pill');
  const bar = $('rs-live-progress');
  if (stopBtn) stopBtn.hidden = !nextGen;
  if (bar) bar.hidden = !nextGen;
  const promptInp = $('rs-prompt-input');
  if (promptInp) {
    promptInp.placeholder = nextGen
      ? 'Queue a follow-up message…'
      : ((typeof prefs !== 'undefined' && !prefs.enterToSend)
        ? 'Message, /command, or @file… (Ctrl/Cmd+Enter to send)'
        : 'Message, /command, or @file…');
  }
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (pill) {
    pill.hidden = !nextGen;
    if (nextLabel) {
      pill.innerHTML = `<span class="rs-live-dot" aria-hidden="true"></span><span>${escapeHtml(nextLabel)}</span>`;
    } else {
      pill.textContent = '';
    }
  }
  if (changed && !state.isReplaying) {
    scheduleRenderTimeline();
    if (typeof renderPlanBar === 'function') renderPlanBar();
  }
}
