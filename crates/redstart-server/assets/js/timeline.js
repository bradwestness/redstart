function timelineItemKeyAndSig(item, idx, lastUserIdx) {
  if (item.type === 'user') {
    const b = item.body || '';
    return [`u:${idx}`, `${b.length}:${b.slice(-24)}`];
  }
  if (item.type === 'tool') {
    const qState = typeof getAskQuestionToolState === 'function'
      ? getAskQuestionToolState(item, idx, lastUserIdx)
      : { qList: parseAskQuestionTool(item.title, item.rawObj, item.uiCard), answered: false, suppressedByElicitation: false };
    const qMode = qState.qList ? (qState.answered ? 2 : (qState.suppressedByElicitation ? 1 : 0)) : 0;
    const k = `t:${item.toolCallId || idx}`;
    return [k, `${item.status || ''}:${(item.title || '').length}:${(item.detail || '').length}:${qMode}:${item.rawObj ? 1 : 0}`];
  }
  if (item.type === 'permission') {
    return [`p:${item.requestId ?? ''}:${idx}`, `${item.resolved || ''}:${(item.options || []).length}`];
  }
  if (item.type === 'elicitation') return [`e:${item.requestId ?? ''}:${idx}`, `${item.resolved || ''}:${item.mode || ''}:${(item.fields || []).length}`];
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
    if (staleBody) {
      if (typeof teardownMediaElements === 'function') teardownMediaElements(staleBody);
      staleBody.remove();
    }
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
    if (staleBody) {
      if (typeof teardownMediaElements === 'function') teardownMediaElements(staleBody);
      staleBody.remove();
    }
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
    if (typeof teardownMediaElements === 'function') teardownMediaElements(el);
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
    if (existing) {
      if (typeof teardownMediaElements === 'function') teardownMediaElements(existing);
      existing.replaceWith(node);
    } else container.appendChild(node);
  };

  const buildSingleNode = (item, idx, isTopLevel = true, groupHasTools = false, isStreaming = false) => {
    if (item.type === 'user') {
      const div = document.createElement('div');
      div.className = 'rs-user-msg';
      div.innerHTML = `<span class="rs-user-chev">${lucideSvg('chevronRight', 15)}</span><span>${escapeHtml(item.body)}</span>`;
      return div;
    }
    const buildQuestionSection = (q, groupName, qIdx, defaultFirst) => {
      const fs = document.createElement('div');
      fs.className = 'rs-q-section';
      const promptRow = document.createElement('div');
      promptRow.className = 'rs-q-prompt-row';
      if (q.header) {
        const pill = document.createElement('span');
        pill.className = 'rs-branch-pill rs-mono';
        pill.textContent = q.header;
        promptRow.appendChild(pill);
      }
      const promptEl = document.createElement('div');
      promptEl.className = 'rs-q-prompt';
      promptEl.textContent = q.question || '';
      promptRow.appendChild(promptEl);
      fs.appendChild(promptRow);

      const optsWrap = document.createElement('div');
      optsWrap.className = 'rs-q-options';
      const inputType = q.multiSelect ? 'checkbox' : 'radio';
      (q.options || []).forEach((opt, oIdx) => {
        const lbl = document.createElement('label');
        lbl.className = 'rs-q-option';
        const inp = document.createElement('input');
        inp.type = inputType;
        inp.name = groupName;
        inp.value = opt.label;
        if (defaultFirst && !q.multiSelect && oIdx === 0) inp.checked = true;
        const body = document.createElement('span');
        body.className = 'rs-q-option-body';
        body.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''}`;
        const keyBadge = document.createElement('span');
        keyBadge.className = 'rs-q-key';
        keyBadge.textContent = String(oIdx + 1);
        lbl.append(inp, body, keyBadge);
        optsWrap.appendChild(lbl);
      });

      const otherLbl = document.createElement('label');
      otherLbl.className = 'rs-q-option rs-q-other';
      const otherToggle = document.createElement('input');
      otherToggle.type = inputType;
      otherToggle.name = groupName;
      otherToggle.value = '__other__';
      const otherInput = document.createElement('input');
      otherInput.type = 'text';
      otherInput.className = 'rs-q-other-input';
      otherInput.dataset.other = String(qIdx);
      otherInput.placeholder = 'Other (type custom answer)…';
      otherInput.onfocus = () => { otherToggle.checked = true; };
      otherInput.oninput = () => { if (otherInput.value.trim()) otherToggle.checked = true; };
      otherLbl.append(otherToggle, otherInput);
      optsWrap.appendChild(otherLbl);
      fs.appendChild(optsWrap);
      return fs;
    };

    if (item.type === 'tool') {
      const qState = typeof getAskQuestionToolState === 'function'
        ? getAskQuestionToolState(item, idx, lastUserIdx)
        : { qList: parseAskQuestionTool(item.title, item.rawObj, item.uiCard), answered: false, suppressedByElicitation: false, interactive: false };
      const { qList } = qState;
      if (qList && qState.interactive) {
        const div = document.createElement('div');
        div.className = 'rs-perm-card';
        div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${lucideSvg('helpCircle', 14)}${qList.length === 1 ? 'Question' : `Questions (${qList.length})`}</span></div>`;
        const form = document.createElement('form');
        form.className = 'rs-q-form';
        qList.forEach((q, qIdx) => form.appendChild(buildQuestionSection(q, `rs-tq-${idx}-${qIdx}`, qIdx, true)));
        const actions = document.createElement('div');
        actions.className = 'rs-q-actions';
        const submitBtn = document.createElement('button');
        submitBtn.type = 'submit';
        submitBtn.className = 'rs-q-submit';
        submitBtn.innerHTML = `${lucideSvg('send', 13)}<span>Send Answer</span>`;
        actions.appendChild(submitBtn);
        form.appendChild(actions);
        form.onsubmit = (e) => {
          e.preventDefault();
          const parts = [];
          qList.forEach((q, qIdx) => {
            const groupName = `rs-tq-${idx}-${qIdx}`;
            const checked = [...form.querySelectorAll(`input[name="${groupName}"]:checked`)];
            const vals = checked.map((c) => (c.value === '__other__'
              ? (form.querySelector(`input[data-other="${qIdx}"]`).value || '').trim()
              : c.value)).filter(Boolean);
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
      patchToolDetailsNode(d, item, idx, qList, qState.answered, isTopLevel, qState.suppressedByElicitation);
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
        div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${lucideSvg('helpCircle', 14)}${qs.length === 1 ? 'Question' : `Questions (${qs.length})`}</span></div>`;
        if (item.resolved) {
          div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>Answered: ${escapeHtml(item.resolved)}</span></div>`;
        } else {
          const form = document.createElement('form');
          form.className = 'rs-q-form';
          qs.forEach((q, qIdx) => form.appendChild(buildQuestionSection(q, `q_${qIdx}`, qIdx, true)));
          const row = document.createElement('div');
          row.className = 'rs-q-actions';
          const submitOpt = (item.options || []).find((o) => String(o.kind || '').includes('allow')) || (item.options || [])[0];
          const cancelOpt = (item.options || []).find((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel') || null;
          const cancelBtn = document.createElement('button');
          cancelBtn.type = 'button'; cancelBtn.className = 'outline secondary rs-q-cancel'; cancelBtn.textContent = (cancelOpt && cancelOpt.name) || 'Cancel';
          cancelBtn.onclick = () => respondPermission(item, cancelOpt);
          const submitBtn = document.createElement('button');
          submitBtn.type = 'submit'; submitBtn.className = 'rs-q-submit'; submitBtn.innerHTML = `${lucideSvg('check', 14)}<span>${escapeHtml((submitOpt && submitOpt.name) || 'Submit')}</span>`;
          row.append(cancelBtn, submitBtn);
          form.appendChild(row);
          form.onsubmit = (ev) => {
            ev.preventDefault();
            const answers = {};
            qs.forEach((q, qIdx) => {
              const checked = Array.from(form.querySelectorAll(`input[name="q_${qIdx}"]:checked`)).map((el) => (
                el.value === '__other__' ? (form.querySelector(`input[data-other="${qIdx}"]`).value || '').trim() : el.value
              )).filter(Boolean);
              if (checked.length) answers[String(qIdx)] = q.multiSelect ? checked.join(', ') : checked[checked.length - 1];
            });
            respondPermission(item, submitOpt, answers);
          };
          div.appendChild(form);
        }
      } else {
        div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${lucideSvg('shieldCheck', 14)}Permission Requested</span></div><div class="rs-mono" style="font-size:0.86rem;">${escapeHtml(item.title)}</div>`;
        if (item.resolved) {
          div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>Decision: ${escapeHtml(item.resolved)}</span></div>`;
        } else {
          const row = document.createElement('div');
          row.className = 'rs-q-actions';
          const hasReject = (item.options || []).some((o) => String(o.kind || '').includes('reject') || o.optionId === 'cancel');
          if (!hasReject) {
            const deny = document.createElement('button');
            deny.type = 'button'; deny.className = 'outline secondary rs-q-cancel'; deny.textContent = 'Deny';
            deny.onclick = () => respondPermission(item, null);
            row.appendChild(deny);
          }
          for (const opt of item.options || []) {
            const b = document.createElement('button');
            const isReject = String(opt.kind || '').includes('reject') || opt.optionId === 'cancel';
            b.type = 'button'; b.className = isReject ? 'outline secondary rs-q-cancel' : 'rs-q-submit'; b.textContent = opt.name;
            b.onclick = () => respondPermission(item, opt);
            row.appendChild(b);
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
        const qState = typeof getAskQuestionToolState === 'function'
          ? getAskQuestionToolState(item, idx, lastUserIdx)
          : { qList: parseAskQuestionTool(item.title, item.rawObj, item.uiCard), answered: false, suppressedByElicitation: false, interactive: false };
        if (!qState.interactive) {
          patchToolDetailsNode(existing, item, idx, qState.qList, qState.answered, isTopLevel, qState.suppressedByElicitation);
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
          while (body.children.length > entry.entries.length) {
            if (typeof teardownMediaElements === 'function') teardownMediaElements(body.lastElementChild);
            body.lastElementChild.remove();
          }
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
    if (typeof teardownMediaElements === 'function') teardownMediaElements(el.lastElementChild);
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
  if (typeof syncComposerActionButton === 'function') syncComposerActionButton();
  if (pill) {
    if (nextLabel) {
      clearTimeout(pill._rsNoticeTimer);
      if (pill.dataset) delete pill.dataset.rsNotice;
      pill.hidden = false;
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
    } else if (changed || !(pill.dataset && pill.dataset.rsNotice === '1')) {
      clearTimeout(pill._rsNoticeTimer);
      if (pill.dataset) delete pill.dataset.rsNotice;
      pill.hidden = true;
      pill.textContent = '';
    }
  }
  if (changed && !state.isReplaying) {
    scheduleRenderTimeline();
    if (typeof renderPlanBar === 'function') renderPlanBar();
    if (!nextGen && typeof scheduleActiveTurnsPoll === 'function') scheduleActiveTurnsPoll();
  }
  if (typeof syncTabStatus === 'function') syncTabStatus();
}
