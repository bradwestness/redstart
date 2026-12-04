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

function summarizeWebToolGroup(entries) {
  let reads = 0; let edits = 0; let cmds = 0; let others = 0;
  for (const e of entries) {
    if (e.item.type !== 'tool') continue;
    const cat = classifyWebTool(e.item);
    if (cat === 'read') reads++;
    else if (cat === 'edit') edits++;
    else if (cat === 'cmd') cmds++;
    else others++;
  }
  const parts = [];
  if (reads > 0) parts.push(reads === 1 ? 'Read 1 file' : `Read ${reads} files`);
  if (edits > 0) parts.push(edits === 1 ? 'Edited 1 file' : `Edited ${edits} files`);
  if (cmds > 0) parts.push(cmds === 1 ? 'Ran 1 command' : `Ran ${cmds} commands`);
  if (others > 0) parts.push(others === 1 ? '1 tool' : `${others} tools`);
  const total = reads + edits + cmds + others;
  return {
    summary: parts.length ? parts.join(' · ') : `${entries.length} steps`,
    toolCount: total,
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

function isCollapsibleWebItem(item, idx, lastIdx, isGenerating, lastUserIdx, expandedTopLevel) {
  if (item.type === 'user' || item.type === 'permission') return false;
  if (expandedTopLevel && expandedTopLevel.size > 0) {
    const dk = webItemDetailKey(item, idx);
    if (dk && expandedTopLevel.has(dk)) return false;
  }
  if (item.type === 'agent') {
    const hasBody = Boolean(item.body && String(item.body).trim());
    const hasThought = Boolean(item.thought && String(item.thought).trim());
    return !hasBody && hasThought && !(isGenerating && idx === lastIdx);
  }
  if (item.type === 'tool') {
    const norm = String(item.status || 'in_progress').toLowerCase();
    const done = norm === 'completed' || norm === 'cancelled' || norm === 'canceled';
    if (!done) return false;
    const qList = parseAskQuestionTool(item.title, item.rawObj);
    const unanswered = Boolean(qList && idx >= lastUserIdx && norm !== 'completed');
    return !unanswered;
  }
  return false;
}

function groupWebTimelineEntries(items, isGenerating, lastUserIdx, expandedTopLevel) {
  if (!items || !items.length) return [];
  const out = [];
  const run = [];
  const lastIdx = items.length - 1;

  const flushRun = () => {
    if (!run.length) return;
    const toolCount = run.filter((e) => e.item.type === 'tool').length;
    if (toolCount >= 2) {
      const { summary, toolCount: count } = summarizeWebToolGroup(run);
      const firstId = run[0].item.toolCallId || run[0].idx;
      // Anchor group identity to its first item so appending new tools never collapses an open group.
      const key = `grp:${firstId}`;
      const sig = `${count}:${summary}:${run.map((e) => timelineItemKeyAndSig(e.item, e.idx, lastUserIdx)[1]).join('|')}`;
      out.push({ kind: 'group', key, sig, summary, toolCount: count, entries: run.slice() });
    } else {
      for (const e of run) out.push({ kind: 'single', item: e.item, idx: e.idx });
    }
    run.length = 0;
  };

  items.forEach((item, idx) => {
    if (isCollapsibleWebItem(item, idx, lastIdx, isGenerating, lastUserIdx, expandedTopLevel)) {
      run.push({ item, idx });
    } else {
      flushRun();
      out.push({ kind: 'single', item, idx });
    }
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
  let loaded = false;
  const triggerLoad = () => {
    if (!loaded && typeof onOpenOnce === 'function') {
      loaded = true;
      onOpenOnce();
    }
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
