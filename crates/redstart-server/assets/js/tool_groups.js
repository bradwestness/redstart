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

function isCollapsibleWebItem(item, idx, lastIdx, isGenerating, lastUserIdx) {
  if (item.type === 'user' || item.type === 'permission') return false;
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

function groupWebTimelineEntries(items, isGenerating, lastUserIdx) {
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
      const lastId = run[run.length - 1].item.toolCallId || run[run.length - 1].idx;
      const key = `grp:${firstId}:${lastId}`;
      const sig = `${count}:${summary}:${run.map((e) => timelineItemKeyAndSig(e.item, e.idx, lastUserIdx)[1]).join('|')}`;
      out.push({ kind: 'group', key, sig, summary, toolCount: count, entries: run.slice() });
    } else {
      for (const e of run) out.push({ kind: 'single', item: e.item, idx: e.idx });
    }
    run.length = 0;
  };

  items.forEach((item, idx) => {
    if (isCollapsibleWebItem(item, idx, lastIdx, isGenerating, lastUserIdx)) {
      run.push({ item, idx });
    } else {
      flushRun();
      out.push({ kind: 'single', item, idx });
    }
  });
  flushRun();
  return out;
}
