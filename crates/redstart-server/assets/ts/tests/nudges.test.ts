/// <reference lib="deno.ns" />
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';
import { appHooks, state } from '@rs/state';
import {
  ALL_NUDGE_IDS,
  applySyncedNudgePrefs,
  areFeatureTipsEnabled,
  canShowNudgeNow,
  dismissNudge,
  evaluateNudgesNow,
  getActiveNudgeId,
  getNudgeState,
  hideActiveNudge,
  initNudges,
  markNudgeUsed,
  resetAllNudges,
  setFeatureTipsEnabled,
  setNudgePrefPusher,
  syncActiveNudge,
} from '@rs/nudges';
import { renderTimeline } from '@rs/timeline';
import { startPtt } from '@rs/voice';

interface NudgeTestDom {
  doc: ReturnType<typeof makeMockDocument>;
  shell: MockElement;
  storage: Map<string, string>;
  pushedPatches: Array<Record<string, string>>;
  hostBtn: MockElement;
  promptInput: MockElement;
  sendBtn: MockElement;
  branchPill: MockElement;
  wsToggleBtn: MockElement;
  timelineEl: MockElement;
  svgCard: MockElement;
  svgExportBtn: MockElement;
  dialog: MockElement;
  tipsToggle: MockElement;
  usagePopover: MockElement;
  attentionPopover: MockElement;
  configPopover: MockElement;
  slashPopup: MockElement;
  dropOverlay: MockElement;
  svgCards: MockElement[];
  svgExportBtns: MockElement[];
}

function makeVisibleBox(
  el: MockElement,
  left: number,
  top: number,
  width = 80,
  height = 32,
): void {
  el.getBoundingClientRect = () => ({
    left,
    top,
    right: left + width,
    bottom: top + height,
    width,
    height,
  });
}

function createNudgeFixture(
  opts: { withSvgCard?: boolean; openDialog?: boolean } = {},
): NudgeTestDom {
  const shell = makeMockEl('div');
  shell.className = 'rs-shell';
  const hostBtn = makeMockEl('button', 'rs-host-switcher-btn');
  const promptInput = makeMockEl('textarea', 'rs-prompt-input');
  const sendBtn = makeMockEl('button', 'rs-send-btn');
  const branchPill = makeMockEl('button', 'rs-branch-pill');
  const wsToggleBtn = makeMockEl('button', 'rs-ws-toggle-btn');
  const timelineEl = makeMockEl('div', 'rs-timeline');
  const svgCard = makeMockEl('div');
  svgCard.className = 'rs-svg-card';
  svgCard.setAttribute('data-svg-ready', '1');
  const svgExportBtn = makeMockEl('button');
  svgExportBtn.className = 'rs-mini-icon-btn rs-svg-dl';
  svgCard.appendChild(svgExportBtn);
  const dialog = makeMockEl('dialog', 'rs-prefs-dialog');
  const tipsToggle = makeMockEl('input', 'rs-pref-tips-enabled');
  const usagePopover = makeMockEl('div', 'rs-usage-popover');
  usagePopover.hidden = true;
  const attentionPopover = makeMockEl('div', 'rs-attention-popover');
  attentionPopover.hidden = true;
  const configPopover = makeMockEl('div', 'rs-config-popover');
  configPopover.hidden = true;
  const slashPopup = makeMockEl('div', 'rs-slash-popup');
  slashPopup.hidden = true;
  const dropOverlay = makeMockEl('div', 'rs-drop-overlay');
  dropOverlay.hidden = true;

  makeVisibleBox(hostBtn, 20, 12, 140, 32);
  makeVisibleBox(promptInput, 20, 620, 500, 44);
  makeVisibleBox(sendBtn, 530, 620, 44, 44);
  makeVisibleBox(branchPill, 200, 12, 96, 28);
  makeVisibleBox(wsToggleBtn, 320, 12, 96, 28);
  makeVisibleBox(svgCard, 40, 220, 320, 180);
  makeVisibleBox(svgExportBtn, 280, 226, 64, 24);

  const svgCards: MockElement[] = opts.withSvgCard ? [svgCard] : [];
  const svgExportBtns: MockElement[] = opts.withSvgCard ? [svgExportBtn] : [];
  let dialogOpen = Boolean(opts.openDialog);
  Object.defineProperty(dialog, 'open', {
    get: () => dialogOpen,
    set: (v: boolean) => {
      dialogOpen = Boolean(v);
    },
    configurable: true,
  });

  const doc = makeMockDocument({
    'rs-host-switcher-btn': hostBtn,
    'rs-prompt-input': promptInput,
    'rs-send-btn': sendBtn,
    'rs-branch-pill': branchPill,
    'rs-ws-toggle-btn': wsToggleBtn,
    'rs-timeline': timelineEl,
    'rs-pref-tips-enabled': tipsToggle,
    'rs-prefs-dialog': dialog,
    'rs-usage-popover': usagePopover,
    'rs-attention-popover': attentionPopover,
    'rs-config-popover': configPopover,
    'rs-slash-popup': slashPopup,
    'rs-drop-overlay': dropOverlay,
  }, shell);

  const origQuery = doc.querySelector.bind(doc);
  const origQueryAll = doc.querySelectorAll.bind(doc);
  doc.querySelectorAll = (sel: string) => {
    if (sel.includes('.rs-svg-dl')) {
      return svgExportBtns.filter((b) => !b.hidden);
    }
    if (sel.startsWith('.rs-svg-card[data-svg-ready="1"]')) {
      return svgCards.filter((c) => c.dataset.svgReady === '1');
    }
    if (sel === '.rs-svg-card') return svgCards;
    if (sel.includes('#rs-branch-pill')) return branchPill.hidden ? [] : [branchPill];
    if (sel === '#rs-ws-toggle-btn') return [wsToggleBtn];
    if (sel === '#rs-host-switcher-btn') return [hostBtn];
    if (sel === '#rs-prompt-input') return [promptInput];
    if (sel === '#rs-send-btn') return [sendBtn];
    return origQueryAll(sel);
  };
  doc.querySelector = (sel: string) => {
    if (sel === 'dialog[open]') return dialogOpen ? dialog : null;
    if (sel === '.rs-shell') return shell;
    if (sel === '.rs-svg-card[data-svg-ready="1"]') {
      return svgCards.find((c) => c.dataset.svgReady === '1') ?? null;
    }
    if (sel.includes('.rs-svg-dl')) {
      return svgExportBtns.find((b) => !b.hidden) ?? null;
    }
    if (sel === '.rs-svg-card') return svgCards[0] ?? null;
    if (sel.includes('#rs-branch-pill')) return branchPill.hidden ? wsToggleBtn : branchPill;
    if (sel === '#rs-host-switcher-btn') return hostBtn;
    if (sel === '#rs-prompt-input') return promptInput;
    if (sel === '#rs-send-btn') return sendBtn;
    if (sel === '.rs-perm-card:not(.resolved)' || sel === '.rs-elicit-card:not(.resolved)') {
      return null;
    }
    return origQuery(sel);
  };

  const storage = new Map<string, string>();
  const pushedPatches: Array<Record<string, string>> = [];
  return {
    doc,
    shell,
    storage,
    pushedPatches,
    hostBtn,
    promptInput,
    sendBtn,
    branchPill,
    wsToggleBtn,
    timelineEl,
    svgCard,
    svgExportBtn,
    dialog,
    tipsToggle,
    usagePopover,
    attentionPopover,
    configPopover,
    slashPopup,
    dropOverlay,
    svgCards,
    svgExportBtns,
  };
}

function makeStorageMock(map: Map<string, string>) {
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, v);
    },
    removeItem: (k: string) => {
      map.delete(k);
    },
  };
}

function makeBrowserOverrides(fixture: NudgeTestDom) {
  return {
    document: fixture.doc,
    localStorage: makeStorageMock(fixture.storage),
    window: { innerWidth: 1024, innerHeight: 768 },
    WebSocket: { OPEN: 1 },
  };
}

function markWsConnected(): void {
  state.ws = { readyState: 1 } as unknown as WebSocket;
}

Deno.test('nudges: waits for synced prefs before showing, then picks single highest-priority contextual tip', async () => {
  resetAllClientState();
  const fixture = createNudgeFixture({ withSvgCard: true });
  await withBrowserEnv(makeBrowserOverrides(fixture), () => {
    markWsConnected();
    state.gitStatus = {
      branch: 'main',
      files: [{ path: 'src/lib.rs', status: 'M' }],
    };
    state.wsFiles = ['src/lib.rs'];
    setNudgePrefPusher((patch) => {
      fixture.pushedPatches.push(patch);
    });

    // Before host prefs sync arrives, do not flash any tip.
    assertStrictEqual(evaluateNudgesNow(10_000), null);

    // Sync arrives with empty prefs -> diagram_export has highest contextual priority.
    applySyncedNudgePrefs({});
    const shown = evaluateNudgesNow(10_000);
    assertStrictEqual(shown, 'diagram_export');
    assert(fixture.svgExportBtn.classList.contains('rs-nudge-anchor-ring'));

    // Dismissing hides the popover, records local cache + pushes synced pref, and enforces cooldown.
    dismissNudge('diagram_export', 10_000);
    assertStrictEqual(getNudgeState('diagram_export'), 'dismissed');
    assertStrictEqual(fixture.pushedPatches.length, 1);
    assertDeepEqual(fixture.pushedPatches[0], { tip_diagram_export: 'dismissed' });
    assert(!fixture.svgExportBtn.classList.contains('rs-nudge-anchor-ring'));

    // Still inside 25s cooldown -> no second tip immediately.
    assertStrictEqual(evaluateNudgesNow(15_000), null);

    // After cooldown expires -> git_actions surfaces next because dirty files exist.
    assertStrictEqual(evaluateNudgesNow(40_000), 'git_actions');
    hideActiveNudge();
  });
});

Deno.test('nudges: never interrupts active turns, open dialogs, or non-empty drafts and hides immediately when turn starts', async () => {
  resetAllClientState();
  const fixture = createNudgeFixture();
  await withBrowserEnv(makeBrowserOverrides(fixture), () => {
    markWsConnected();
    // Single-host setup does not show host_switcher nudge.
    applySyncedNudgePrefs({}, { hasMultipleHosts: false });
    assertStrictEqual(evaluateNudgesNow(10_000), null);

    // Multi-host setup enables host_switcher when idle.
    applySyncedNudgePrefs({}, { hasMultipleHosts: true });

    // Blocked while generating.
    state.isGenerating = true;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    assertStrictEqual(evaluateNudgesNow(10_000), null);

    // Idle -> host_switcher can show.
    state.isGenerating = false;
    assertStrictEqual(evaluateNudgesNow(10_000), 'host_switcher');

    // Turn starts -> active tip hides immediately.
    state.isGenerating = true;
    assertStrictEqual(evaluateNudgesNow(10_500), null);
    assert(!fixture.hostBtn.classList.contains('rs-nudge-anchor-ring'));

    // Non-empty composer draft blocks nudges.
    state.isGenerating = false;
    fixture.promptInput.value = 'Draft message';
    assertStrictEqual(canShowNudgeNow(11_000), false);
    fixture.promptInput.value = '';
    assertStrictEqual(canShowNudgeNow(11_000), true);
  });

  // Open <dialog open> blocks nudges.
  resetAllClientState();
  const dialogFixture = createNudgeFixture({ openDialog: true });
  await withBrowserEnv(makeBrowserOverrides(dialogFixture), () => {
    markWsConnected();
    applySyncedNudgePrefs({});
    assertStrictEqual(canShowNudgeNow(10_000), false);
    hideActiveNudge();
  });
});

Deno.test('nudges: markNudgeUsed, disable toggle, and resetAllNudges sync all keys cleanly', async () => {
  resetAllClientState();
  const fixture = createNudgeFixture();
  await withBrowserEnv(makeBrowserOverrides(fixture), () => {
    markWsConnected();
    setNudgePrefPusher((patch) => {
      fixture.pushedPatches.push(patch);
    });
    applySyncedNudgePrefs({
      tips_enabled: 'true',
      tip_host_switcher: 'used',
    });

    assertStrictEqual(getNudgeState('host_switcher'), 'used');
    assertStrictEqual(areFeatureTipsEnabled(), true);

    // Marking file_mentions used pushes once and is idempotent.
    markNudgeUsed('file_mentions');
    markNudgeUsed('file_mentions');
    assertStrictEqual(getNudgeState('file_mentions'), 'used');
    assertStrictEqual(fixture.pushedPatches.length, 1);
    assertDeepEqual(fixture.pushedPatches[0], { tip_file_mentions: 'used' });

    // Disabling tips turns off UI and pushes tips_enabled = "false".
    setFeatureTipsEnabled(false);
    assertStrictEqual(areFeatureTipsEnabled(), false);
    assertStrictEqual(canShowNudgeNow(50_000), false);
    assertDeepEqual(fixture.pushedPatches[1], { tips_enabled: 'false' });

    // Reset tips re-enables and pushes "active" for every cross-platform tip key.
    resetAllNudges();
    assertStrictEqual(areFeatureTipsEnabled(), true);
    for (const id of ALL_NUDGE_IDS) {
      assertStrictEqual(getNudgeState(id), 'active');
    }
    const resetPatch = fixture.pushedPatches[2];
    assert(resetPatch !== undefined, 'expected reset patch to be pushed');
    assertStrictEqual(resetPatch.tips_enabled, 'true');
    for (const id of ALL_NUDGE_IDS) {
      assertStrictEqual(resetPatch[`tip_${id}`], 'active');
    }
    hideActiveNudge();
  });
});

Deno.test('nudges: diagram_export targets .rs-svg-dl and finds later visible card when earlier card is off-screen', async () => {
  resetAllClientState();
  const fixture = createNudgeFixture({ withSvgCard: true });
  const offscreenBtn = makeMockEl('button');
  offscreenBtn.className = 'rs-mini-icon-btn rs-svg-dl';
  makeVisibleBox(offscreenBtn, 280, -180, 64, 24);
  fixture.svgExportBtns.unshift(offscreenBtn);

  await withBrowserEnv(makeBrowserOverrides(fixture), () => {
    markWsConnected();
    applySyncedNudgePrefs({});
    const shown = evaluateNudgesNow(10_000);
    assertStrictEqual(shown, 'diagram_export');
    assert(!offscreenBtn.classList.contains('rs-nudge-anchor-ring'));
    assert(fixture.svgExportBtn.classList.contains('rs-nudge-anchor-ring'));
    hideActiveNudge();
  });
});

Deno.test('nudges: blocks on replay, pending permissions, attachments, mobile drawers, popovers, and guards Escape/scroll/timeline reset/PTT', async () => {
  resetAllClientState();
  const fixture = createNudgeFixture({ withSvgCard: true });
  await withBrowserEnv(makeBrowserOverrides(fixture), () => {
    markWsConnected();
    state.sessionId = 'sess-1';
    setNudgePrefPusher((patch) => {
      fixture.pushedPatches.push(patch);
    });
    initNudges();
    applySyncedNudgePrefs({});

    // Blocked while replaying.
    state.isReplaying = true;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    state.isReplaying = false;

    // Blocked on standard tool approval permission (without questions).
    state.pendingPermissions.set('sess-1', [{
      type: 'permission',
      sessionId: 'sess-1',
      requestId: 1,
      title: 'Run shell command',
      options: [],
      questions: [],
    }]);
    assertStrictEqual(canShowNudgeNow(10_000), false);
    state.pendingPermissions.clear();

    // Blocked on pending image/file attachments.
    state.pendingImages = [{ mimeType: 'image/png', data: 'abc', name: 'shot.png' }];
    assertStrictEqual(canShowNudgeNow(10_000), false);
    state.pendingImages = [];
    state.pendingFiles = [{ kind: 'text', name: 'a.txt', text: 'hi' }];
    assertStrictEqual(canShowNudgeNow(10_000), false);
    state.pendingFiles = [];

    // Blocked on mobile drawers and non-dialog popovers.
    fixture.shell.classList.add('show-mobile-sidebar');
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.shell.classList.remove('show-mobile-sidebar');

    fixture.shell.classList.add('show-mobile-inspector');
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.shell.classList.remove('show-mobile-inspector');

    fixture.usagePopover.hidden = false;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.usagePopover.hidden = true;

    fixture.configPopover.hidden = false;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.configPopover.hidden = true;

    fixture.slashPopup.hidden = false;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.slashPopup.hidden = true;

    fixture.attentionPopover.hidden = false;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.attentionPopover.hidden = true;

    fixture.dropOverlay.hidden = false;
    assertStrictEqual(canShowNudgeNow(10_000), false);
    fixture.dropOverlay.hidden = true;

    // Show diagram_export; Escape while a modal dialog is open hides WITHOUT permanently dismissing.
    assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
    fixture.dialog.open = true;
    fixture.doc.dispatchEvent({ type: 'keydown', key: 'Escape' });
    assertStrictEqual(getActiveNudgeId(), null);
    assertStrictEqual(getNudgeState('diagram_export'), 'active');
    assertStrictEqual(fixture.pushedPatches.length, 0);
    fixture.dialog.open = false;

    // Scroll hides active nudge when its anchor moves out of viewport.
    assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
    makeVisibleBox(fixture.svgExportBtn, 280, -120, 64, 24);
    syncActiveNudge();
    assertStrictEqual(getActiveNudgeId(), null);
    assert(!fixture.svgExportBtn.classList.contains('rs-nudge-anchor-ring'));
    makeVisibleBox(fixture.svgExportBtn, 280, 226, 64, 24);

    // Session switch (renderTimeline(true)) hides active nudge and detaches anchor ring.
    assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
    renderTimeline(true);
    assertStrictEqual(getActiveNudgeId(), null);
    assert(!fixture.svgExportBtn.classList.contains('rs-nudge-anchor-ring'));

    // Starting PTT hides active nudge immediately.
    assertStrictEqual(evaluateNudgesNow(10_000), 'diagram_export');
    const prevHide = appHooks.hideActiveNudge;
    assert(typeof prevHide === 'function');
    startPtt();
    assertStrictEqual(getActiveNudgeId(), null);
  });
});
