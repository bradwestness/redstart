function classifyWebTool(item) {
  const kind = String(item.kind || '').trim().toLowerCase();
  const title = String(item.title || '').trim().toLowerCase();
  if (
    kind === 'edit' || kind === 'write' || kind === 'delete'
    || title.startsWith('edit ') || title.startsWith('write ')
    || title.startsWith('create ') || title.startsWith('patch ')
    || title.startsWith('modify ') || title.startsWith('delete ')
  ) return 'edit';
  if (
    kind === 'read' || kind === 'search' || kind === 'list'
    || title.startsWith('file ') || title.startsWith('read ')
    || title.startsWith('view ') || title.startsWith('list ')
    || title.startsWith('find ') || title.startsWith('search ')
  ) return 'read';
  if (
    kind === 'execute' || kind === 'bash' || kind === 'shell' || kind === 'command'
    || title.startsWith('run ') || title.startsWith('exec ')
    || title.startsWith('grep ') || title.startsWith('git ')
    || title.startsWith('cargo ') || title.startsWith('bash ')
    || title.startsWith('./') || title.startsWith('sh ')
  ) return 'cmd';
  return 'other';
}

function isWebToolDoneStatus(status) {
  const norm = String(status || 'in_progress').trim().toLowerCase();
  return norm === 'completed' || norm === 'cancelled' || norm === 'canceled' || norm === 'failed' || norm === 'error';
}

function isWebToolFailedStatus(status) {
  const norm = String(status || '').trim().toLowerCase();
  return norm === 'failed' || norm === 'error';
}

function summarizeWebToolGroup(entries, isGenerating = false, lastIdx = -1) {
  let reads = 0; let edits = 0; let cmds = 0; let others = 0;
  let failed = 0; let thoughts = 0;
  let activeTool = null;
  for (const e of entries) {
    if (e.item.type === 'tool') {
      if (isWebToolFailedStatus(e.item.status)) failed++;
      if (!isWebToolDoneStatus(e.item.status)) {
        activeTool = e.item;
        continue;
      }
      const cat = classifyWebTool(e.item);
      if (cat === 'read') reads++;
      else if (cat === 'edit') edits++;
      else if (cat === 'cmd') cmds++;
      else others++;
    } else if (e.item.type === 'agent' && e.item.thought && String(e.item.thought).trim()) {
      thoughts++;
    }
  }
  const lastEntry = entries.length ? entries[entries.length - 1] : null;
  const isThinking = Boolean(
    isGenerating
    && !activeTool
    && lastEntry
    && !lastEntry.splitThought
    && lastEntry.item.type === 'agent'
    && lastEntry.idx === lastIdx,
  );
  const completedTools = reads + edits + cmds + others;
  const totalTools = entries.filter((e) => e.item.type === 'tool').length;
  const parts = [];
  if (reads > 0) parts.push(reads === 1 ? 'Read 1 file' : `Read ${reads} files`);
  if (edits > 0) parts.push(edits === 1 ? 'Edited 1 file' : `Edited ${edits} files`);
  if (cmds > 0) parts.push(cmds === 1 ? 'Ran 1 command' : `Ran ${cmds} commands`);
  if (others > 0) parts.push(others === 1 ? '1 tool' : `${others} tools`);
  if (activeTool) {
    const activeTitle = formatCompactWebToolTitle(activeTool.title || 'Running tool…');
    parts.push(activeTitle || 'Running tool…');
  } else if (isThinking) {
    parts.push('Thinking…');
  }
  if (failed > 0 && !activeTool) {
    parts.push(`${failed} failed`);
  }
  let summary;
  if (parts.length) {
    summary = parts.join(' · ');
  } else if (thoughts > 0) {
    summary = thoughts === 1 ? 'Thought' : `Thought (${thoughts})`;
  } else {
    summary = `${entries.length} steps`;
  }
  const status = (activeTool || isThinking) ? 'active' : (failed > 0 ? 'error' : 'done');
  return {
    summary,
    toolCount: totalTools,
    status,
    isActive: status === 'active',
    hasError: failed > 0,
    completedTools,
  };
}

function formatCompactWebToolTitle(rawTitle) {
  const trimmed = String(rawTitle || '').trim();
  if (!trimmed.includes('/') && !trimmed.includes('\\')) return trimmed;
  const verbs = ['File ', 'Read ', 'Edit ', 'Write ', 'Create ', 'View ', 'Delete ', 'Patch '];
  const lower = trimmed.toLowerCase();
  const prefix = verbs.find((v) => lower.startsWith(v.toLowerCase())) || '';
  const candidate = trimmed.slice(prefix.length).trim();
  if (candidate.includes(' ') && !candidate.startsWith('/') && !candidate.startsWith('~')) {
    return trimmed;
  }
  const parts = candidate.replace(/\\/g, '/').replace(/\/+$/, '').split('/').filter(Boolean);
  if (parts.length < 2) return trimmed;
  const fileName = parts[parts.length - 1];
  const parent = parts[parts.length - 2];
  const hint = parts.length > 2 ? `…/${parent}` : parent;
  return prefix ? `${prefix}${fileName} · ${hint}` : `${fileName} · ${hint}`;
}

function webItemDetailKey(item, idx) {
  if (!item) return null;
  if (item.type === 'tool') return `tool:${item.toolCallId || idx}`;
  if (item.type === 'agent') return `thought:${idx}`;
  return null;
}

function getAskQuestionToolState(item, idx, lastUserIdx) {
  if (!item || item.type !== 'tool') {
    return { qList: null, answered: false, suppressedByElicitation: false, interactive: false };
  }
  const qList = parseAskQuestionTool(item.title, item.rawObj, item.uiCard);
  if (!qList) {
    return { qList: null, answered: false, suppressedByElicitation: false, interactive: false };
  }
  const norm = String(item.status || 'in_progress').toLowerCase();
  const answered = idx < lastUserIdx || norm === 'completed';
  const suppressedByElicitation = !answered
    && typeof getActivePendingElicitation === 'function'
    && Boolean(getActivePendingElicitation());
  return { qList, answered, suppressedByElicitation, interactive: !answered && !suppressedByElicitation };
}

function isUnansweredAskQuestionWebTool(item, idx, lastUserIdx) {
  return getAskQuestionToolState(item, idx, lastUserIdx).interactive;
}

function groupWebTimelineEntries(items, isGenerating, lastUserIdx) {
  if (!items || !items.length) return [];
  const out = [];
  const run = [];
  const lastIdx = items.length - 1;

  const flushRun = () => {
    if (!run.length) return;
    const { summary, toolCount: count, status } = summarizeWebToolGroup(run, isGenerating, lastIdx);
    const first = run[0];
    const firstKeyPart = first.item.type === 'tool'
      ? `t:${first.item.toolCallId || first.idx}`
      : `th:${first.idx}`;
    // Anchor group identity to its first work step so thoughts/tools start grouped and never flicker.
    const key = `grp:${firstKeyPart}`;
    const sig = `${status}:${count}:${summary}:${run.map((e) => timelineItemKeyAndSig(e.item, e.idx, lastUserIdx)[1]).join('|')}`;
    out.push({ kind: 'group', key, sig, summary, toolCount: count, status, entries: run.slice() });
    run.length = 0;
  };

  items.forEach((item, idx) => {
    if (item.type === 'user' || item.type === 'permission') {
      flushRun();
      out.push({ kind: 'single', item, idx });
      return;
    }
    if (item.type === 'tool') {
      if (isUnansweredAskQuestionWebTool(item, idx, lastUserIdx)) {
        flushRun();
        out.push({ kind: 'single', item, idx });
      } else {
        run.push({ item, idx });
      }
      return;
    }
    if (item.type === 'agent') {
      const hasThought = Boolean(item.thought && String(item.thought).trim());
      const hasBody = Boolean(item.body && String(item.body).trim());
      if (hasThought && !hasBody) {
        run.push({ item, idx });
        return;
      }
      if (hasThought && hasBody) {
        run.push({ item: { ...item, body: '' }, idx, splitThought: true });
        flushRun();
        out.push({ kind: 'single', item: { ...item, thought: '' }, idx });
        return;
      }
      flushRun();
      out.push({ kind: 'single', item, idx });
      return;
    }
    flushRun();
    out.push({ kind: 'single', item, idx });
  });
  flushRun();
  return out;
}

function captureTimelineAnchor(el) {
  if (!el || !el.children.length) return null;
  const elRect = el.getBoundingClientRect();
  for (const child of el.children) {
    const key = child.dataset && child.dataset.rsKey;
    if (!key) continue;
    const rect = child.getBoundingClientRect();
    if (rect.bottom > elRect.top + 1) {
      if (child.classList.contains('rs-tool-group') && child.open) {
        const body = child.querySelector(':scope > .rs-tool-group-body');
        if (body) {
          for (const sub of body.children) {
            const subKey = sub.dataset && sub.dataset.rsKey;
            if (!subKey) continue;
            const subRect = sub.getBoundingClientRect();
            if (subRect.bottom > elRect.top + 1) {
              return { key: subKey, groupKey: key, offset: subRect.top - elRect.top };
            }
          }
        }
      }
      return { key, groupKey: null, offset: rect.top - elRect.top };
    }
  }
  return null;
}

function findTimelineAnchorEl(el, key) {
  if (!el || !key) return null;
  for (const child of el.children) {
    if (child.dataset && child.dataset.rsKey === key) return child;
    if (child.classList.contains('rs-tool-group') && child.open) {
      const body = child.querySelector(':scope > .rs-tool-group-body');
      if (body) {
        for (const sub of body.children) {
          if (sub.dataset && sub.dataset.rsKey === key) return sub;
        }
      }
    }
  }
  return null;
}

function restoreTimelineAnchor(el, anchor, fallbackScrollTop) {
  if (!el) return;
  if (anchor) {
    const target = findTimelineAnchorEl(el, anchor.key) || findTimelineAnchorEl(el, anchor.groupKey);
    if (target) {
      const elRect = el.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      const delta = (targetRect.top - elRect.top) - anchor.offset;
      if (Math.abs(delta) > 0.5) el.scrollTop += delta;
      return;
    }
  }
  el.scrollTop = fallbackScrollTop;
}

function bindDetailsToggle(detailsEl, key, isTopLevel, onOpenOnce) {
  const triggerLoad = () => {
    if (typeof onOpenOnce === 'function') onOpenOnce();
  };
  const shouldOpen = state.expandedDetails.has(key);
  detailsEl._rsIsTopLevel = Boolean(isTopLevel);
  detailsEl._rsExpectedOpen = shouldOpen;
  detailsEl.open = shouldOpen;
  if (shouldOpen) triggerLoad();
  detailsEl.addEventListener('toggle', () => {
    if (detailsEl._rsExpectedOpen !== undefined && detailsEl.open === detailsEl._rsExpectedOpen) {
      detailsEl._rsExpectedOpen = undefined;
      if (detailsEl.open) triggerLoad();
      return;
    }
    detailsEl._rsExpectedOpen = undefined;
    if (detailsEl.open) {
      state.expandedDetails.add(key);
      if (detailsEl._rsIsTopLevel) state.expandedTopLevelDetails.add(key);
      triggerLoad();
      const tl = $('rs-timeline');
      if (state.isGenerating || (tl && (tl.scrollHeight - tl.scrollTop - tl.clientHeight) > 48)) {
        state.isPinnedToBottom = false;
        updateJumpLatestBtn();
      }
    } else {
      state.expandedDetails.delete(key);
      if (detailsEl._rsIsTopLevel && state.expandedTopLevelDetails.delete(key)) {
        scheduleRenderTimeline();
      }
    }
  });
}
