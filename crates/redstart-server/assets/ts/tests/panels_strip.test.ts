/// <reference lib="deno.ns" />
import { bindDynamicPanelsEvents, resetDynamicPanelsForTest } from '@rs/dynamic_panels';
import {
  extractPanelStripItemsFromDeck,
  extractPanelStripItemsFromJson,
  renderPanelsStrip,
} from '@rs/panels_strip';
import { state } from '@rs/state';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

Deno.test(
  'collapsible panels strip renders chips, toggles collapse, and jumps to clicked panel card',
  async () => {
    resetAllClientState();
    resetDynamicPanelsForTest();
    state.sessionId = 'sess-strip';
    state.cwd = '/tmp/repo';
    state.inspectorTab = 'changes';

    const panelsEl = makeMockEl('div', 'rs-inspector-panel-panels');
    const card = makeMockEl('article');
    card.classList.add('rs-panel-card');
    card.dataset.panelId = 'live-git-status';
    card.dataset.panelTitle = 'Live Git';
    card.dataset.panelIcon = 'git_branch';
    card.dataset.panelLive = 'true';
    panelsEl.appendChild(card);

    const deckItems = extractPanelStripItemsFromDeck(panelsEl);
    assert.strictEqual(deckItems.length, 1);
    assert.strictEqual(deckItems[0]?.isLive, true);

    const strip = makeMockEl('div', 'rs-panels-strip');
    strip.hidden = true;
    const doc = makeMockDocument({
      'rs-inspector-panel-panels': panelsEl,
      'rs-panels-strip': strip,
    });
    const docWithCreate = Object.assign(doc, {
      createElement: (tag: string) => makeMockEl(tag),
    });

    const items = extractPanelStripItemsFromJson({
      panels: [
        { panel_id: 'feature-showcase', title: 'Showcase', icon: 'sparkles' },
        {
          panel_id: 'live-git-status',
          title: 'Live Git',
          icon: 'git_branch',
          live_binding: { source: 'git_status' },
        },
      ],
    });
    assert.strictEqual(items.length, 2);
    assert.strictEqual(items[1]?.isLive, true);

    let openedInspector = false;
    let switchedTab = '';

    await withBrowserEnv({ document: docWithCreate }, async () => {
      await withAppHooks(
        {
          openWorkspaceInspector: () => {
            openedInspector = true;
          },
          switchInspectorTab: (tab: string) => {
            switchedTab = tab;
          },
        },
        () => {
          bindDynamicPanelsEvents();
          renderPanelsStrip(items);
          assert.strictEqual(strip.hidden, false);
          assert.strictEqual(strip.querySelectorAll('button.rs-panels-strip-chip').length, 2);

          // Clicking the header collapses chips and keeps header toggle visible.
          const hdr = strip.querySelector('button.rs-panels-strip-hdr')!;
          strip.dispatchEvent({ type: 'click', target: hdr });
          assert.strictEqual(strip.classList.contains('is-collapsed'), true);
          assert.strictEqual(strip.querySelectorAll('button.rs-panels-strip-chip').length, 0);

          // Clicking header again expands chips.
          const hdr2 = strip.querySelector('button.rs-panels-strip-hdr')!;
          strip.dispatchEvent({ type: 'click', target: hdr2 });
          assert.strictEqual(strip.classList.contains('is-collapsed'), false);
          assert.strictEqual(strip.querySelectorAll('button.rs-panels-strip-chip').length, 2);

          // Clicking a panel chip opens inspector, switches to panels, and highlights card.
          const targetChip = strip.querySelectorAll('button.rs-panels-strip-chip')[1]!;
          strip.dispatchEvent({ type: 'click', target: targetChip });
          assert.strictEqual(openedInspector, true);
          assert.strictEqual(switchedTab, 'panels');
          assert.strictEqual(card.classList.contains('is-highlighted'), true);

          // Empty list hides the strip cleanly.
          renderPanelsStrip([]);
          assert.strictEqual(strip.hidden, true);
        },
      );
    });
  },
);
