/// <reference lib="deno.ns" />
import { $ } from '@rs/dom';
import { selectSession } from '@rs/history';
import { patchMarkdownBlocksInPlace } from '@rs/markdown_patch';
import { dispatchSessionAction } from '@rs/session_store';
import { type AppHooks, state } from '@rs/state';
import { renderTimeline } from '@rs/timeline';
import { clearWorkspaceMediaCaches } from '@rs/workspace_media';
import { assertCompat as assert } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';

interface TrackedVideoCounts {
  paused: number;
  removedSrc: number;
  loaded: number;
}

interface TreeNodeOptions {
  id?: string;
  classes?: string[];
  inner?: string;
  children?: MockElement[];
  scrollTop?: number;
  scrollHeight?: number;
  clientHeight?: number;
  querySelector?: (sel: string) => MockElement | null;
}

const NOOP = (): void => {};
const TEARDOWN_APP_HOOKS: Partial<AppHooks> = {
  apiPost: () => Promise.resolve(null),
  renderSessions: NOOP,
  renderPlanBar: NOOP,
  renderUsagePill: NOOP,
  syncPromptQueueView: NOOP,
  updateJumpLatestBtn: NOOP,
  syncTabStatus: NOOP,
  updateTopbarCwd: NOOP,
  saveCurrentDraft: NOOP,
  restoreDraft: NOOP,
  saveSessionCache: NOOP,
  ttsStop: NOOP,
  fetchSessionQueue: NOOP,
  refreshInspector: NOOP,
  syncComposerActionButton: NOOP,
  renderPendingAttachments: NOOP,
  renderSlashPopup: NOOP,
  renderPromptQueue: NOOP,
};

function matchesSelectorPart(el: MockElement, rawPart: string): boolean {
  const part = rawPart.trim().replace(/^:scope\s*>\s*/, '');
  if (!part) return false;
  const tokens = part.split(/\s+/);
  const last = tokens[tokens.length - 1] ?? '';
  if (last.startsWith('#')) return el.id === last.slice(1);
  if (last.startsWith('.')) return el.classList.contains(last.slice(1).split('[')[0] ?? '');
  return el.tagName.toLowerCase() === last.toLowerCase();
}

function queryTreeAll(root: MockElement, selector: string): MockElement[] {
  const parts = selector.split(',').map((s) => s.trim()).filter(Boolean);
  const out: MockElement[] = [];
  const walk = (node: MockElement): void => {
    for (const ch of node.children) {
      if (parts.some((p) => matchesSelectorPart(ch, p))) out.push(ch);
      walk(ch);
    }
  };
  walk(root);
  return out;
}

function makeTreeNode(tag: string, opts: TreeNodeOptions = {}): MockElement {
  const el = makeMockEl(tag, opts.id ?? '');
  for (const cls of opts.classes ?? []) el.classList.add(cls);
  if (opts.inner !== undefined) el.innerHTML = opts.inner;
  if (opts.scrollTop !== undefined) el.scrollTop = opts.scrollTop;
  if (opts.scrollHeight !== undefined) el.scrollHeight = opts.scrollHeight;
  if (opts.clientHeight !== undefined) el.clientHeight = opts.clientHeight;
  Object.defineProperty(el, 'outerHTML', {
    get: () =>
      `<${tag.toLowerCase()} class="${el.className}">${el.innerHTML}</${tag.toLowerCase()}>`,
    configurable: true,
  });
  Object.defineProperty(el, 'lastChild', {
    get: () => el.children[el.children.length - 1] ?? null,
    configurable: true,
  });
  el.querySelectorAll = (sel: string) => queryTreeAll(el, sel);
  el.querySelector = (sel: string) => opts.querySelector?.(sel) ?? queryTreeAll(el, sel)[0] ?? null;
  for (const child of opts.children ?? []) el.appendChild(child);
  return el;
}

function attachTrackedVideo(parent: MockElement, onTeardown: () => void): TrackedVideoCounts {
  const counts: TrackedVideoCounts = { paused: 0, removedSrc: 0, loaded: 0 };
  const video = makeTreeNode('video');
  video.src = '/workspace/raw?cwd=%2Frepo&path=c.mp4';
  video.pause = () => {
    counts.paused += 1;
    onTeardown();
  };
  const origRemoveAttr = video.removeAttribute;
  video.removeAttribute = (k: string) => {
    if (k === 'src') counts.removedSrc += 1;
    origRemoveAttr(k);
  };
  video.load = () => {
    counts.loaded += 1;
  };
  parent.appendChild(video);
  return counts;
}

function assertVideoStopped(counts: TrackedVideoCounts): void {
  assert.strictEqual(counts.paused, 1);
  assert.strictEqual(counts.removedSrc, 1);
  assert.strictEqual(counts.loaded, 1);
}

Deno.test(
  'workspace_media teardown: uncached selectSession and timeline/tool-group trim tear down media',
  async () => {
    resetAllClientState({ basePrefix: '', defaultCwd: '/repo', token: '' });
    clearWorkspaceMediaCaches();

    const teardownCalls: MockElement[] = [];
    const innerHtmlSetOrder: string[] = [];
    const tl = makeTreeNode('div', {
      id: 'rs-timeline',
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
    });
    const tlVideoCounts = attachTrackedVideo(tl, () => {
      innerHtmlSetOrder.push('teardown');
      teardownCalls.push(tl);
    });

    let tlHtml = '';
    Object.defineProperty(tl, 'innerHTML', {
      get: () => tlHtml,
      set: (v: string) => {
        innerHtmlSetOrder.push('set_innerHTML');
        tlHtml = v;
        tl.children = [];
      },
      configurable: true,
    });

    const mockDoc = makeMockDocument({ 'rs-timeline': tl });
    mockDoc.createElement = (tag: string) => makeTreeNode(tag);
    let resolveOpen: ((v: null) => void) | null = null;

    const run = async (): Promise<void> => {
      state.sessionId = 'sess-A';
      state.cwd = '/repo';
      state.activeAgentId = 'agy';
      state.isPinnedToBottom = true;

      // Uncached session switch must teardown media inside #rs-timeline BEFORE innerHTML reset.
      const selPromise = selectSession({
        sessionId: 'sess-uncached',
        cwd: '/repo',
        agentId: 'agy',
      });
      assert.strictEqual(
        teardownCalls[0],
        tl,
        'selectSession uncached path must teardown #rs-timeline',
      );
      assert.strictEqual(
        innerHtmlSetOrder[0],
        'teardown',
        'teardown must run before innerHTML reset',
      );
      assert.strictEqual(innerHtmlSetOrder[1], 'set_innerHTML');
      assertVideoStopped(tlVideoCounts);

      dispatchSessionAction({ type: 'session_transition_started' });
      resolveOpen?.(null);
      await selPromise;

      // Top-level timeline tail trimming must teardown removed nodes.
      teardownCalls.length = 0;
      state.isReplaying = false;
      const keepNode = makeTreeNode('div');
      keepNode.dataset.rsKey = 'u:0';
      keepNode.dataset.rsSig = '2:hi';
      const trailingMediaNode = makeTreeNode('div');
      trailingMediaNode.dataset.rsKey = 'a:1';
      const trailingCounts = attachTrackedVideo(trailingMediaNode, () => {
        teardownCalls.push(trailingMediaNode);
      });
      tl.children = [];
      tl.append(keepNode, trailingMediaNode);
      state.items = [{ type: 'user', body: 'hi' }];
      renderTimeline(false);
      assert.ok(
        teardownCalls.includes(trailingMediaNode),
        'top-level tail trim must teardown removed node',
      );
      assertVideoStopped(trailingCounts);
      assert.strictEqual(tl.children.length, 1);

      // Tool group body trimming must teardown removed child nodes.
      teardownCalls.length = 0;
      const grpBody = makeTreeNode('div', { classes: ['rs-tool-group-body'] });
      const grpChildKeep = makeTreeNode('div');
      grpChildKeep.dataset.rsKey = 't:t1';
      grpChildKeep.dataset.rsSig = 'completed:4:0:0:0';
      const grpChildDrop = makeTreeNode('div');
      grpChildDrop.dataset.rsKey = 'a:1';
      const dropCounts = attachTrackedVideo(grpChildDrop, () => {
        teardownCalls.push(grpChildDrop);
      });
      grpBody.append(grpChildKeep, grpChildDrop);
      const grpNode = makeTreeNode('details', {
        classes: ['rs-tool-group'],
        children: [grpBody],
        querySelector: (sel) => (sel === ':scope > .rs-tool-group-body' ? grpBody : null),
      });
      grpNode.dataset.rsKey = 'grp:t:t1';
      grpNode.dataset.rsSig = 'old-sig';
      tl.children = [];
      tl.appendChild(grpNode);
      state.items = [{
        type: 'tool',
        toolCallId: 't1',
        kind: 'read',
        title: 'Read',
        status: 'completed',
        detail: '',
      }];
      renderTimeline(false);
      assert.ok(
        teardownCalls.includes(grpChildDrop),
        'tool-group body trim must teardown removed child node',
      );
      assertVideoStopped(dropCounts);
      assert.strictEqual(grpBody.children.length, 1);
    };

    try {
      await withBrowserEnv(
        {
          document: mockDoc,
          location: { hostname: '127.0.0.1', origin: 'http://127.0.0.1:9123', search: '' },
        },
        () =>
          withAppHooks(TEARDOWN_APP_HOOKS, () =>
            withApiClient(
              {
                post: () =>
                  new Promise((resolve) => {
                    resolveOpen = resolve;
                  }),
              },
              run,
            )),
      );
    } finally {
      clearWorkspaceMediaCaches();
      resetAllClientState();
    }
  },
);

Deno.test(
  'workspace_media streaming: tables, callouts, and lists preserve hydrated media cards',
  async () => {
    resetAllClientState({ basePrefix: '', defaultCwd: '/repo', token: '' });
    clearWorkspaceMediaCaches();

    const encodedKey = encodeURIComponent('video\0/repo\0c.mp4');
    const mediaCellPlain =
      `<span class="rs-ws-media-card" data-media-key="${encodedKey}">Loading…</span>`;
    const teardowns: MockElement[] = [];

    function makeMediaCard(): MockElement {
      const stage = makeTreeNode('span', { classes: ['rs-ws-media-stage'], inner: 'Loading…' });
      const card = makeTreeNode('span', { classes: ['rs-ws-media-card'], children: [stage] });
      Object.assign(card.dataset, {
        mediaKey: encodedKey,
        mediaKind: 'video',
        mediaCwd: encodeURIComponent('/repo'),
        mediaPath: encodeURIComponent('c.mp4'),
        mediaName: 'c.mp4',
        mediaBadge: 'MP4',
        mediaAlt: 'C',
      });
      return card;
    }

    function makeTableWrap(headHtml: string, notesText: string): MockElement {
      const thead = makeTreeNode('thead', { inner: headHtml });
      const mediaTd = makeTreeNode('td', { inner: mediaCellPlain, children: [makeMediaCard()] });
      const notesTd = makeTreeNode('td', { inner: notesText });
      const tr = makeTreeNode('tr', {
        inner: `<td>${mediaCellPlain}</td><td>${notesText}</td>`,
        children: [mediaTd, notesTd],
      });
      const tbody = makeTreeNode('tbody', { inner: tr.outerHTML as string, children: [tr] });
      const table = makeTreeNode('table', { children: [thead, tbody] });
      return makeTreeNode('div', {
        classes: ['rs-table-wrap'],
        inner: `<table><thead>${headHtml}</thead><tbody>${tbody.innerHTML}</tbody></table>`,
        children: [table],
      });
    }

    function makeCallout(bodyHtml: string): MockElement {
      const bodyEl = makeTreeNode('div', {
        classes: ['rs-callout-body'],
        children: [makeMediaCard()],
      });
      let htmlBuf = bodyHtml;
      Object.defineProperty(bodyEl, 'innerHTML', {
        get: () => htmlBuf,
        set: (v: string) => {
          htmlBuf = v;
          bodyEl.children = [];
          if (v.includes('rs-ws-media-card')) bodyEl.appendChild(makeMediaCard());
        },
        configurable: true,
      });
      return makeTreeNode('div', {
        classes: ['rs-callout', 'rs-callout-note'],
        inner: `<div class="rs-callout-title">Note</div>${bodyEl.outerHTML as string}`,
        children: [bodyEl],
      });
    }

    let nextTemplateChildren: MockElement[] = [];
    const tableHost = makeTreeNode('div', { id: 'test-table-host' });
    const calloutHost = makeTreeNode('div', { id: 'test-callout-host' });
    const listHost = makeTreeNode('div', { id: 'test-list-host' });
    const mockDoc = makeMockDocument({
      'test-table-host': tableHost,
      'test-callout-host': calloutHost,
      'test-list-host': listHost,
    });
    mockDoc.createElement = (tag: string) => {
      if (tag === 'template') {
        const tpl = makeTreeNode('template');
        tpl.content = { children: nextTemplateChildren };
        return tpl;
      }
      const el = makeTreeNode(tag);
      if (tag === 'video' || tag === 'audio') {
        el.pause = () => {
          teardowns.push(el);
        };
        el.load = NOOP;
      }
      return el;
    };

    try {
      await withBrowserEnv({ document: mockDoc }, () => {
        state.cwd = '/repo';

        // A. Table with hydrated media cell in col 0 + streaming text in col 1.
        const bodyEl = $('test-table-host')!;
        const tbl1 = makeTableWrap('<tr><th>Clip</th><th>Notes</th></tr>', 'Frame 1');
        nextTemplateChildren = [tbl1];
        patchMarkdownBlocksInPlace(
          bodyEl,
          '| Clip | Notes |\n| --- | --- |\n| ![C](c.mp4) | Frame 1 |',
          true,
          false,
        );
        const mountedTbl = tableHost.children[0]!;
        const mountedTbody = mountedTbl.querySelector('tbody')!;
        const mountedMediaTd = mountedTbody.children[0]!.children[0]!;
        const mountedTableVideo = mountedMediaTd.querySelector('video');
        assert.ok(mountedTableVideo !== null, 'initial mount should hydrate media cell');
        assert.ok(mountedTableVideo.src.includes('/workspace/raw'));

        const tbl2 = makeTableWrap('<tr><th>Clip</th><th>Notes</th></tr>', 'Frame 1 looks great');
        nextTemplateChildren = [tbl2];
        patchMarkdownBlocksInPlace(
          bodyEl,
          '| Clip | Notes |\n| --- | --- |\n| ![C](c.mp4) | Frame 1 looks great |',
          true,
          false,
        );
        assert.strictEqual(teardowns.length, 0, 'streaming table cell must never teardown sibling');
        assert.strictEqual(tableHost.children[0], mountedTbl, 'table wrapper must stay mounted');
        assert.strictEqual(mountedTbody.children[0]!.children[0], mountedMediaTd);
        assert.strictEqual(mountedMediaTd.querySelector('video'), mountedTableVideo);
        const notesTd = mountedTbody.children[0]!.children[1]! as unknown as {
          innerHTML: string;
          _rsPlainHtml?: string;
          children: Array<{ innerHTML: string; classList?: { contains: (c: string) => boolean } }>;
        };
        assert.strictEqual(notesTd._rsPlainHtml, 'Frame 1 looks great');
        assert.ok(
          notesTd.innerHTML === 'Frame 1 looks great' ||
            notesTd.children.some((c) => c.innerHTML === ' looks great'),
          'streaming table cell should append or set delta text',
        );

        // B. Callout with inline media + streaming follow-up text.
        const calloutEl = $('test-callout-host')!;
        nextTemplateChildren = [makeCallout(mediaCellPlain)];
        patchMarkdownBlocksInPlace(calloutEl, '> [!NOTE]\n> ![C](c.mp4)', true, false);
        const mountedCallout = calloutHost.children[0]!;
        const mountedCalloutBody = mountedCallout.querySelector('.rs-callout-body')!;
        const mountedCalloutCard = mountedCalloutBody.querySelector('.rs-ws-media-card')!;
        const mountedCalloutVideo = mountedCalloutCard.querySelector('video');
        assert.ok(mountedCalloutVideo !== null, 'callout initial mount should hydrate video');

        nextTemplateChildren = [makeCallout(`${mediaCellPlain}<br>Streaming explanation`)];
        patchMarkdownBlocksInPlace(
          calloutEl,
          '> [!NOTE]\n> ![C](c.mp4)\n> Streaming explanation',
          true,
          false,
        );
        assert.strictEqual(teardowns.length, 0, 'streaming callout must never teardown wrapper');
        assert.strictEqual(calloutHost.children[0], mountedCallout);
        assert.strictEqual(
          mountedCalloutBody.querySelector('.rs-ws-media-card'),
          mountedCalloutCard,
          'callout body must preserve hydrated media card across swap',
        );
        assert.strictEqual(mountedCalloutCard.querySelector('video'), mountedCalloutVideo);
        assert.ok(mountedCalloutBody.innerHTML.includes('Streaming explanation'));

        // C. List whose initial <li> has hydrated media stays untouched when second <li> streams in.
        const listEl = $('test-list-host')!;
        nextTemplateChildren = [
          makeTreeNode('ul', {
            inner: `<li>${mediaCellPlain}</li>`,
            children: [makeTreeNode('li', { inner: mediaCellPlain, children: [makeMediaCard()] })],
          }),
        ];
        patchMarkdownBlocksInPlace(listEl, '- ![C](c.mp4)', true, false);
        const mountedUl = listHost.children[0]!;
        const firstLi = mountedUl.children[0]!;
        const mountedListVideo = firstLi.querySelector('video');
        assert.ok(mountedListVideo !== null, 'initial list item should hydrate video');

        let firstLiInnerSets = 0;
        let firstLiHtml = firstLi.innerHTML;
        Object.defineProperty(firstLi, 'innerHTML', {
          get: () => firstLiHtml,
          set: (v: string) => {
            firstLiInnerSets += 1;
            firstLiHtml = v;
          },
          configurable: true,
        });

        nextTemplateChildren = [
          makeTreeNode('ul', {
            inner: `<li>${mediaCellPlain}</li><li>Second item</li>`,
            children: [
              makeTreeNode('li', { inner: mediaCellPlain, children: [makeMediaCard()] }),
              makeTreeNode('li', { inner: 'Second item' }),
            ],
          }),
        ];
        patchMarkdownBlocksInPlace(listEl, '- ![C](c.mp4)\n- Second item', true, false);
        assert.strictEqual(teardowns.length, 0, 'appending list item must not teardown media');
        assert.strictEqual(firstLiInnerSets, 0, 'unchanged hydrated first <li> must not re-patch');
        assert.strictEqual(firstLi.querySelector('video'), mountedListVideo);
        assert.strictEqual(mountedUl.children.length, 2);
      });
    } finally {
      clearWorkspaceMediaCaches();
      resetAllClientState();
    }
  },
);
