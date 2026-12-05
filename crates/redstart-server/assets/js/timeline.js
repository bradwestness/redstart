function timelineItemKeyAndSig(item, idx, lastUserIdx) {
  if (item.type === 'user') {
    const b = item.body || '';
    return [`u:${idx}`, `${b.length}:${b.slice(-24)}`];
  }
  if (item.type === 'tool') {
    const qList = parseAskQuestionTool(item.title, item.rawObj, item.uiCard);
    const qAns = qList && (idx < lastUserIdx || item.status === 'completed');
    const k = `t:${item.toolCallId || idx}`;
    return [k, `${item.status || ''}:${(item.title || '').length}:${(item.detail || '').length}:${qAns ? 1 : 0}:${item.rawObj ? 1 : 0}`];
  }
  if (item.type === 'permission') {
    return [`p:${item.requestId ?? idx}`, `${item.resolved || ''}:${(item.options || []).length}`];
  }
  if (item.type === 'elicitation') return [`e:${item.requestId ?? idx}`, `${item.resolved || ''}:${item.mode || ''}:${(item.fields || []).length}`];
  if (item.type === 'divider') return [`d:${idx}`, item.label || ''];
  if (item.type === 'subagent') return [`sa:${item.subagentId || idx}`, `${item.status || ''}:${item.toolCount || 0}:${item.role || ''}:${item.agentType || ''}:${item.model || ''}:${(item.summary || '').length}:${String(item.summary || '').slice(-24)}`];
  if (item.type === 'auth_required') return [`au:${item.id || idx}`, `${item.resolved || ''}:${item.errorNote || ''}:${(item.methods || []).length}`];
  const th = item.thought || '';
  const bd = item.body || '';
  return [`a:${idx}`, `${th.length}:${bd.length}:${bd.slice(-24)}`];
}

function patchAgentNode(div, item, idx, isTopLevel = true, groupHasTools = false, isStreaming = false, animateNewBlocks = false) {
  if (!isTopLevel && item.thought && !item.body) {
    div.classList.add('rs-group-thought');
    const staleThought = div.querySelector(':scope > details.rs-thought');
    if (staleThought) staleThought.remove();
    const staleBody = div.querySelector(':scope > .rs-agent-body');
    if (staleBody) staleBody.remove();
    const staleFooter = div.querySelector(':scope > .rs-agent-footer');
    if (staleFooter) staleFooter.remove();
    let labelEl = div.querySelector(':scope > .rs-group-thought-label');
    if (groupHasTools) {
      if (!labelEl) {
        labelEl = document.createElement('div');
        labelEl.className = 'rs-group-thought-label';
        labelEl.textContent = 'Thought';
        div.prepend(labelEl);
      }
    } else if (labelEl) {
      labelEl.remove();
    }
    let textEl = div.querySelector(':scope > .rs-group-thought-body');
    if (!textEl) {
      textEl = document.createElement('div');
      textEl.className = 'rs-group-thought-body';
      div.appendChild(textEl);
    }
    if (textEl.textContent !== item.thought) textEl.textContent = item.thought;
    return;
  }
  div.classList.remove('rs-group-thought');
  const staleGrpLbl = div.querySelector(':scope > .rs-group-thought-label');
  if (staleGrpLbl) staleGrpLbl.remove();
  const staleGrpBody = div.querySelector(':scope > .rs-group-thought-body');
  if (staleGrpBody) staleGrpBody.remove();
  if (item.thought) {
    const thoughtKey = `thought:${idx}`;
    let td = div.querySelector(':scope > details.rs-thought');
    if (!td) {
      td = document.createElement('details');
      td.className = 'rs-thought';
      const sum = document.createElement('summary');
      sum.textContent = 'Thought';
      const contentDiv = document.createElement('div');
      td.append(sum, contentDiv);
      bindDetailsToggle(td, thoughtKey, isTopLevel);
      div.prepend(td);
    } else {
      td._rsIsTopLevel = Boolean(isTopLevel);
    }
    const contentDiv = td.querySelector(':scope > div');
    if (contentDiv && contentDiv.textContent !== item.thought) {
      contentDiv.textContent = item.thought;
    }
  } else {
    const staleThought = div.querySelector(':scope > details.rs-thought');
    if (staleThought) staleThought.remove();
  }
  if (item.body) {
    let body = div.querySelector(':scope > .rs-agent-body');
    if (!body) {
      body = document.createElement('div');
      body.className = 'rs-agent-body';
      div.appendChild(body);
    }
    const wasStreaming = body.classList.contains('rs-streaming');
    body.classList.toggle('rs-streaming', Boolean(isStreaming));
    if (div._rsBody !== item.body || (wasStreaming && !isStreaming)) {
      div._rsBody = item.body;
      patchMarkdownBlocksInPlace(body, item.body, Boolean(isStreaming), animateNewBlocks);
    }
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
  } else {
    div._rsBody = '';
    const staleBody = div.querySelector(':scope > .rs-agent-body');
    if (staleBody) staleBody.remove();
    const staleFooter = div.querySelector(':scope > .rs-agent-footer');
    if (staleFooter) staleFooter.remove();
  }
}

function renderTimeline(forceReset = false) {
  const el = $('rs-timeline');
  const prevScrollTop = el.scrollTop;
  if (!forceReset && state.isPinnedToBottom && Date.now() >= state.autoScrollingUntil) {
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (dist > 56) state.isPinnedToBottom = false;
  }
  const anchor = (!forceReset && !state.isPinnedToBottom && typeof captureTimelineAnchor === 'function')
    ? captureTimelineAnchor(el)
    : null;
  if (!state.seenTimelineKeys) state.seenTimelineKeys = new Set();
  if (forceReset) {
    el.innerHTML = '';
    state.seenTimelineKeys.clear();
  }
  const loadingStub = el.querySelector(':scope > .rs-loading-stub');
  if (loadingStub) loadingStub.remove();

  let lastUserIdx = -1;
  state.items.forEach((it, idx) => { if (it.type === 'user') lastUserIdx = idx; });

  const animateNew = !forceReset && !state.isReplaying;

  const commitNode = (container, idx, key, sig, node, animateAppend = false) => {
    node.dataset.rsKey = key;
    node.dataset.rsSig = sig;
    const isFreshKey = !state.seenTimelineKeys.has(key);
    state.seenTimelineKeys.add(key);
    if (animateAppend && isFreshKey) {
      node.classList.add('rs-enter');
      node.addEventListener('animationend', () => node.classList.remove('rs-enter'), { once: true });
    }
    const existing = container.children[idx];
    if (existing) existing.replaceWith(node);
    else container.appendChild(node);
  };

  const buildSingleNode = (item, idx, isTopLevel = true, groupHasTools = false, isStreaming = false) => {
    if (item.type === 'user') {
      const div = document.createElement('div');
      div.className = 'rs-user-msg';
      div.innerHTML = `<span class="rs-user-chev">${lucideSvg('chevronRight', 15)}</span><span>${escapeHtml(item.body)}</span>`;
      return div;
    }
    if (item.type === 'tool') {
      const qList = parseAskQuestionTool(item.title, item.rawObj, item.uiCard);
      const hasLiveElicitation = typeof getActivePendingElicitation === 'function' && Boolean(getActivePendingElicitation());
      const qAnswered = qList && (idx < lastUserIdx || item.status === 'completed' || hasLiveElicitation);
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
      patchToolDetailsNode(d, item, idx, qList, qAnswered, isTopLevel);
      return d;
    }
    if (item.type === 'divider' && typeof buildDividerNode === 'function') return buildDividerNode(item);
    if (item.type === 'subagent' && typeof buildSubagentCardNode === 'function') return buildSubagentCardNode(item, idx);
    if (item.type === 'auth_required' && typeof buildAuthRequiredCardNode === 'function') return buildAuthRequiredCardNode(item);
    if (item.type === 'elicitation' && typeof buildElicitationCardNode === 'function') return buildElicitationCardNode(item, idx);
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
    patchAgentNode(div, item, idx, isTopLevel, groupHasTools, isStreaming, false);
    return div;
  };

  const reconcileSingleNode = (container, slotIdx, item, idx, isTopLevel, groupHasTools = false) => {
    const isStreaming = Boolean(state.isGenerating && isTopLevel && item.type === 'agent' && idx === state.items.length - 1);
    const [key, rawSig] = timelineItemKeyAndSig(item, idx, lastUserIdx);
    const sig = item.type === 'agent'
      ? `${rawSig}:${isTopLevel ? `st${isStreaming ? 1 : 0}` : `gt${groupHasTools ? 1 : 0}`}`
      : rawSig;
    const existing = container.children[slotIdx];
    if (existing && existing.dataset.rsKey === key) {
      if (existing.dataset.rsSig === sig) return;
      if (item.type === 'agent' && existing.classList.contains('rs-agent-msg')) {
        patchAgentNode(existing, item, idx, isTopLevel, groupHasTools, isStreaming, animateNew);
        existing.dataset.rsSig = sig;
        return;
      }
      if (item.type === 'tool' && existing.classList.contains('rs-tool-card')) {
        const qList = parseAskQuestionTool(item.title, item.rawObj, item.uiCard);
        const qAnswered = qList && (idx < lastUserIdx || item.status === 'completed');
        if (!qList || qAnswered) {
          patchToolDetailsNode(existing, item, idx, qList, qAnswered, isTopLevel);
          existing.dataset.rsSig = sig;
          return;
        }
      }
    }
    commitNode(container, slotIdx, key, sig, buildSingleNode(item, idx, isTopLevel, groupHasTools, isStreaming), animateNew);
  };

  const renderGroupStatusIconHtml = (status) => {
    if (status === 'active') return '<span class="rs-live-dot" aria-hidden="true"></span>';
    if (status === 'error') return `<span style="color:#f87171;display:inline-flex">${lucideSvg('alertCircle', 14)}</span>`;
    return `<span style="color:#4ade80;display:inline-flex">${lucideSvg('checkCircle', 14)}</span>`;
  };

  const displayEntries = typeof groupWebTimelineEntries === 'function'
    ? groupWebTimelineEntries(state.items, state.isGenerating, lastUserIdx)
    : state.items.map((item, idx) => ({ kind: 'single', item, idx }));

  displayEntries.forEach((entry, renderIdx) => {
    if (entry.kind === 'group') {
      const groupHasTools = entry.toolCount > 0;
      const existing = el.children[renderIdx];
      if (existing && existing.dataset.rsKey === entry.key && existing.classList.contains('rs-tool-group')) {
        state.seenTimelineKeys.add(entry.key);
        if (existing.dataset.rsSig === entry.sig) return;
        const iconWrap = existing.querySelector(':scope > summary .rs-tool-group-icon');
        const lbl = existing.querySelector(':scope > summary .rs-tool-group-label');
        const cnt = existing.querySelector(':scope > summary .rs-tool-group-count');
        const body = existing.querySelector(':scope > .rs-tool-group-body');
        if (iconWrap && iconWrap.dataset.status !== entry.status) {
          iconWrap.dataset.status = entry.status;
          iconWrap.innerHTML = renderGroupStatusIconHtml(entry.status);
        }
        if (lbl && lbl.textContent !== entry.summary) lbl.textContent = entry.summary;
        if (cnt) {
          cnt.hidden = !groupHasTools;
          if (groupHasTools && cnt.textContent !== String(entry.toolCount)) cnt.textContent = String(entry.toolCount);
        }
        if (body) {
          entry.entries.forEach((child, cIdx) => reconcileSingleNode(body, cIdx, child.item, child.idx, false, groupHasTools));
          while (body.children.length > entry.entries.length) body.lastElementChild.remove();
        }
        existing.dataset.rsSig = entry.sig;
        return;
      }
      const grp = document.createElement('details');
      grp.className = 'rs-tool-group';
      const sum = document.createElement('summary');
      sum.className = 'rs-tool-group-sum';
      sum.innerHTML = `<span class="rs-tool-group-icon" data-status="${escapeHtml(entry.status)}">${renderGroupStatusIconHtml(entry.status)}</span><span class="rs-tool-group-label rs-mono">${escapeHtml(entry.summary)}</span><span class="rs-tool-group-count rs-mono"${groupHasTools ? '' : ' hidden'}>${entry.toolCount}</span>`;
      const body = document.createElement('div');
      body.className = 'rs-tool-group-body';
      entry.entries.forEach((child, cIdx) => reconcileSingleNode(body, cIdx, child.item, child.idx, false, groupHasTools));
      grp.append(sum, body);
      bindDetailsToggle(grp, entry.key, false);
      commitNode(el, renderIdx, entry.key, entry.sig, grp, animateNew);
      return;
    }
    reconcileSingleNode(el, renderIdx, entry.item, entry.idx, true);
  });
  while (el.children.length > displayEntries.length) {
    el.lastElementChild.remove();
  }
  if (state.isPinnedToBottom) {
    el.scrollTop = el.scrollHeight;
  } else if (typeof restoreTimelineAnchor === 'function') {
    restoreTimelineAnchor(el, anchor, prevScrollTop);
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
  if (stopBtn) {
    stopBtn.classList.toggle('is-visible', nextGen);
    stopBtn.disabled = !nextGen;
    stopBtn.tabIndex = nextGen ? 0 : -1;
    stopBtn.setAttribute('aria-hidden', nextGen ? 'false' : 'true');
  }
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
      let textEl = pill.querySelector('.rs-activity-text');
      if (!textEl) {
        pill.innerHTML = '<span class="rs-live-dot" aria-hidden="true"></span><span class="rs-activity-text"></span>';
        textEl = pill.querySelector('.rs-activity-text');
      }
      if (textEl && textEl.textContent !== nextLabel) {
        textEl.textContent = nextLabel;
        textEl.classList.remove('is-swapping');
        void textEl.offsetWidth;
        textEl.classList.add('is-swapping');
      }
    } else {
      pill.textContent = '';
    }
  }
  if (changed && !state.isReplaying) {
    scheduleRenderTimeline();
    if (typeof renderPlanBar === 'function') renderPlanBar();
  }
  if (typeof syncTabStatus === 'function') syncTabStatus();
}
