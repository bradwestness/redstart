import { assertStrictEqual } from './assert.ts';
import {
  appendLiveDeltaItems,
  extractAnchoredEphemerals,
  reinsertAnchoredDividers,
  reinsertAnchoredSubagents,
  shouldApplySilentSnapshotItems,
} from '@rs/snapshot_merge';
import type { TimelineItem } from '@rs/types';

Deno.test('silent snapshot refresh does not re-inject completed subagents at the bottom when replay toolCallIds differ', () => {
  const current: TimelineItem[] = [
    { type: 'user', body: 'Migrate all sites' },
    {
      type: 'subagent',
      subagentId: 'live-sa-1',
      role: 'VerifiedMark Slipform Migrator',
      agentType: 'self',
      model: '',
      status: 'completed',
      summary: 'Migrated VerifiedMark',
      toolCount: 4,
    },
    {
      type: 'subagent',
      subagentId: 'live-sa-2',
      role: 'Storeypole Slipform Migrator',
      agentType: 'self',
      model: '',
      status: 'completed',
      summary: 'Migrated Storeypole',
      toolCount: 3,
    },
    { type: 'agent', thought: '', body: 'All sites migrated.' },
    { type: 'user', body: 'Now check CI' },
    { type: 'agent', thought: '', body: 'CI is green.' },
  ];

  // Snapshot replay uses different toolCallIds for the earlier invoke_subagent tool calls.
  const snapItems: TimelineItem[] = [
    { type: 'user', body: 'Migrate all sites' },
    {
      type: 'tool',
      toolCallId: 'replay-step-10',
      title: 'invoke_subagent',
      kind: '',
      status: 'completed',
      detail: '',
      rawObj: { Role: 'VerifiedMark Slipform Migrator', TypeName: 'self' },
      uiCard: { cardType: 'subagent', pills: ['VerifiedMark Slipform Migrator', 'self'] },
    },
    {
      type: 'tool',
      toolCallId: 'replay-step-11',
      title: 'invoke_subagent',
      kind: '',
      status: 'completed',
      detail: '',
      rawObj: { Role: 'Storeypole Slipform Migrator', TypeName: 'self' },
      uiCard: { cardType: 'subagent', pills: ['Storeypole Slipform Migrator', 'self'] },
    },
    { type: 'agent', thought: '', body: 'All sites migrated.' },
    { type: 'user', body: 'Now check CI' },
    { type: 'agent', thought: '', body: 'CI is green.' },
  ];

  const eph = extractAnchoredEphemerals(current);
  const withSubagents = reinsertAnchoredSubagents(snapItems, eph.subagents);
  const merged = reinsertAnchoredDividers(
    appendLiveDeltaItems(withSubagents, eph.others),
    eph.dividers,
  );

  assertStrictEqual(merged.length, 6);
  assertStrictEqual(merged[1]?.type, 'subagent');
  assertStrictEqual(merged[2]?.type, 'subagent');
  assertStrictEqual(merged[5]?.type, 'agent');
  assertStrictEqual(shouldApplySilentSnapshotItems(current, merged), false);
});

Deno.test('unmatched subagents omitted by snapshot remain anchored inside their original turn and never leak to the bottom', () => {
  const current: TimelineItem[] = [
    { type: 'user', body: 'Turn 1: run batch' },
    {
      type: 'subagent',
      subagentId: 'sa-batch-1',
      role: 'Batch 1 Upgrader',
      agentType: 'self',
      model: '',
      status: 'completed',
      summary: 'Upgraded batch 1',
      toolCount: 2,
    },
    { type: 'agent', thought: '', body: 'Batch 1 complete.' },
    { type: 'user', body: 'Turn 2: follow up' },
    { type: 'agent', thought: '', body: 'Follow-up complete.' },
  ];

  // Snapshot omitted the invoke_subagent tool call (e.g. hideFromTimeline or native subagent_update).
  const snapItems: TimelineItem[] = [
    { type: 'user', body: 'Turn 1: run batch' },
    { type: 'agent', thought: '', body: 'Batch 1 complete.' },
    { type: 'user', body: 'Turn 2: follow up' },
    { type: 'agent', thought: '', body: 'Follow-up complete.' },
  ];

  const eph = extractAnchoredEphemerals(current);
  const merged = reinsertAnchoredSubagents(snapItems, eph.subagents);

  assertStrictEqual(
    merged.map((i) => i.type).join(','),
    'user,subagent,agent,user,agent',
  );
  assertStrictEqual(merged[1]?.type === 'subagent' ? merged[1].role : '', 'Batch 1 Upgrader');
});

Deno.test('terminal subagents from turns evicted out of the snapshot window are dropped instead of resurrected at the bottom', () => {
  const current: TimelineItem[] = [
    { type: 'user', body: 'Old turn 1 (evicted)' },
    {
      type: 'subagent',
      subagentId: 'sa-old-1',
      role: 'Old Migrator',
      agentType: 'self',
      model: '',
      status: 'completed',
      summary: 'Done long ago',
      toolCount: 5,
    },
    { type: 'agent', thought: '', body: 'Old reply' },
    { type: 'user', body: 'Recent turn 20' },
    {
      type: 'subagent',
      subagentId: 'sa-live-20',
      role: 'Active Runner',
      agentType: 'self',
      model: '',
      status: 'running',
      summary: 'Still working',
      toolCount: 1,
    },
  ];

  // Bounded snapshot window only starts at Recent turn 20.
  const snapItems: TimelineItem[] = [
    { type: 'user', body: 'Recent turn 20' },
    { type: 'agent', thought: '', body: 'Streaming...' },
  ];

  const eph = extractAnchoredEphemerals(current);
  const merged = reinsertAnchoredSubagents(snapItems, eph.subagents);

  assertStrictEqual(
    merged.some((i) => i.type === 'subagent' && i.subagentId === 'sa-old-1'),
    false,
  );
  assertStrictEqual(
    merged.some((i) => i.type === 'subagent' && i.subagentId === 'sa-live-20'),
    true,
  );
});
