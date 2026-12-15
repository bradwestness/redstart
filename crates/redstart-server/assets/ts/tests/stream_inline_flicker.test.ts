import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl, withBrowserEnv } from './test_env.ts';
import {
  createTokenFadeSpan,
  hydrateMarkdownImages,
  patchStreamingInlineElement,
  replaceInnerHtmlPreservingInlineMedia,
  unwrapTokenFadeSpansInPlace,
} from '@rs/markdown_inline_patch';
import { type PatchedHtmlElement, patchListInPlace, patchTableInPlace } from '@rs/markdown_patch';
import {
  getSmoothedStreamBody,
  resetStreamSmoother,
  tryFeedActiveStreamTarget,
} from '@rs/stream_smooth';

interface MockChildNode {
  nodeType: number;
  nodeValue?: string;
  textContent?: string;
  tagName?: string;
  className?: string;
  dataset?: Record<string, string>;
  outerHTML?: string;
  innerHTML?: string;
  childNodes?: MockChildNode[];
  children?: MockChildNode[];
  previousSibling?: MockChildNode | null;
  lastChild?: MockChildNode | null;
  parentNode?: MockChildNode | null;
  parentElement?: MockChildNode | null;
  firstElementChild?: MockChildNode | null;
  classList?: {
    add: (...c: string[]) => void;
    remove: (...c: string[]) => void;
    contains: (c: string) => boolean;
  };
  cloneNode?: (deep?: boolean) => MockChildNode;
  remove?: () => void;
  replaceWith?: (n: MockChildNode) => void;
}

function makeRichEl(tag: string, inner = '', outer?: string): ReturnType<typeof makeMockEl> {
  const el = makeMockEl(tag);
  el.nodeType = 1;
  el.innerHTML = inner;
  el.outerHTML = outer ?? `<${tag}>${inner}</${tag}>`;
  el.textContent = inner.replace(/<[^>]+>/g, '');
  const nodes: MockChildNode[] = [];
  el.childNodes = nodes;
  Object.defineProperty(el, 'lastChild', {
    get: () => nodes[nodes.length - 1] ?? null,
    configurable: true,
  });
  Object.defineProperty(el, 'firstElementChild', {
    get: () => nodes.find((n) => n.nodeType === 1) ?? null,
    configurable: true,
  });
  const syncSiblings = () => {
    for (let i = 0; i < nodes.length; i += 1) {
      const n = nodes[i]!;
      n.previousSibling = i > 0 ? nodes[i - 1]! : null;
      n.parentNode = el as unknown as MockChildNode;
    }
  };
  const detachNode = (target: MockChildNode) => {
    const idx = nodes.indexOf(target);
    if (idx >= 0) nodes.splice(idx, 1);
    const cIdx = el.children.indexOf(target as unknown as ReturnType<typeof makeMockEl>);
    if (cIdx >= 0) el.children.splice(cIdx, 1);
    syncSiblings();
  };
  const attachChild = (child: MockChildNode) => {
    child.remove = () => detachNode(child);
    child.replaceWith = (replacement: MockChildNode) => {
      const idx = nodes.indexOf(child);
      if (idx >= 0) {
        nodes.splice(idx, 1, replacement);
        attachChild(replacement);
        // Remove duplicate pushed at end if attachChild appended.
        if (
          nodes[nodes.length - 1] === replacement && nodes.indexOf(replacement) !== nodes.length - 1
        ) {
          nodes.pop();
        }
      }
      const cIdx = el.children.indexOf(child as unknown as ReturnType<typeof makeMockEl>);
      if (cIdx >= 0) {
        if (replacement.nodeType === 1) {
          el.children.splice(cIdx, 1, replacement as unknown as ReturnType<typeof makeMockEl>);
        } else {
          el.children.splice(cIdx, 1);
        }
      }
      syncSiblings();
    };
  };
  el.appendChild = <E extends ReturnType<typeof makeMockEl>>(child: E): E => {
    const node = child as unknown as MockChildNode;
    nodes.push(node);
    if (node.nodeType === 1) el.children.push(child);
    attachChild(node);
    syncSiblings();
    return child;
  };
  el.cloneNode = () => {
    const cloned = makeRichEl(tag, el.innerHTML, String(el.outerHTML ?? ''));
    cloned.className = el.className;
    cloned.dataset = { ...el.dataset };
    for (const child of nodes) {
      if (child.cloneNode) {
        cloned.appendChild(child.cloneNode(true) as unknown as ReturnType<typeof makeMockEl>);
      }
    }
    return cloned;
  };
  return el;
}

function makeRichText(val: string): MockChildNode & { nodeType: 3; textContent: string } {
  const txt: MockChildNode & { nodeType: 3; textContent: string } = {
    nodeType: 3,
    nodeValue: val,
    get textContent() {
      return this.nodeValue ?? '';
    },
    cloneNode() {
      return makeRichText(this.nodeValue ?? '');
    },
    remove() {},
  };
  return txt;
}

function makeRichDoc() {
  const doc = makeMockDocument();
  doc.createElement = (tag: string) => makeRichEl(tag);
  doc.createTextNode = (val: string) => makeRichText(val);
  return doc;
}

Deno.test('patchStreamingInlineElement preserves prior <code> chips and fade-wrapped text when new inline <code> arrives', async () => {
  const doc = makeRichDoc();

  await withBrowserEnv({ document: doc }, () => {
    // Reproduces the exact blockquote from the bug report:
    // Compare `display: inline` vs `display: inline-block` on `code`
    const cur = makeRichEl(
      'blockquote',
      'Compare <code>display: inline</code> vs <code>display: inline-block</code> on ',
    );
    const code1 = makeRichEl('code', 'display: inline', '<code>display: inline</code>');
    code1.appendChild(makeRichText('display: inline') as unknown as ReturnType<typeof makeMockEl>);
    const fadeVs = createTokenFadeSpan(' vs ');
    const code2 = makeRichEl('code', 'display: inline-block', '<code>display: inline-block</code>');
    code2.appendChild(
      makeRichText('display: inline-block') as unknown as ReturnType<typeof makeMockEl>,
    );
    (code2 as unknown as PatchedHtmlElement)._rsHtml = '<code>display: inline-block</code>';
    const fadeOn = createTokenFadeSpan(' on ');

    cur.appendChild(makeRichText('Compare ') as unknown as ReturnType<typeof makeMockEl>);
    cur.appendChild(code1);
    cur.appendChild(fadeVs as unknown as ReturnType<typeof makeMockEl>);
    cur.appendChild(code2);
    cur.appendChild(fadeOn as unknown as ReturnType<typeof makeMockEl>);
    (cur as unknown as PatchedHtmlElement)._rsPlainHtml = cur.innerHTML;
    (cur as unknown as PatchedHtmlElement)._rsHtml = String(cur.outerHTML ?? '');

    // Next frame: newly streamed `code` chip arrives (plus " elements").
    const next = makeRichEl(
      'blockquote',
      'Compare <code>display: inline</code> vs <code>display: inline-block</code> on <code>code</code>',
    );
    const nextCode1 = makeRichEl('code', 'display: inline', '<code>display: inline</code>');
    const nextCode2 = makeRichEl(
      'code',
      'display: inline-block',
      '<code>display: inline-block</code>',
    );
    const nextCode3 = makeRichEl('code', 'code', '<code>code</code>');
    next.appendChild(makeRichText('Compare ') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(nextCode1);
    next.appendChild(makeRichText(' vs ') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(nextCode2);
    next.appendChild(makeRichText(' on ') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(nextCode3);

    patchStreamingInlineElement(
      cur as unknown as PatchedHtmlElement,
      next as unknown as PatchedHtmlElement,
      true,
    );

    const nodes = cur.childNodes as MockChildNode[];
    assertStrictEqual(
      nodes[1],
      code1 as unknown as MockChildNode,
      'first <code> must stay mounted',
    );
    assertStrictEqual(
      nodes[2],
      fadeVs as unknown as MockChildNode,
      'fade-wrapped " vs " must stay mounted and not be re-created',
    );
    assertStrictEqual(
      nodes[3],
      code2 as unknown as MockChildNode,
      'second <code> must stay mounted without blinking invisible',
    );
    assertStrictEqual(
      nodes[4],
      fadeOn as unknown as MockChildNode,
      'fade-wrapped " on " must stay mounted',
    );
    assertStrictEqual(nodes.length, 6, 'only the single new <code> chip should be appended');
    assertStrictEqual(nodes[5]?.tagName, 'CODE');
    assert(nodes[5]?.classList?.contains('rs-token-fade'), 'new <code> chip should fade in');
  });
});

Deno.test('patchStreamingInlineElement preserves text prefix across trailing-space trim before <code>', async () => {
  const doc = makeRichDoc();

  await withBrowserEnv({ document: doc }, () => {
    const cur = makeRichEl('p', 'Inside');
    const txt = makeRichText('Inside');
    cur.appendChild(txt as unknown as ReturnType<typeof makeMockEl>);
    (cur as unknown as PatchedHtmlElement)._rsPlainHtml = 'Inside';
    (cur as unknown as PatchedHtmlElement)._rsHtml = '<p>Inside</p>';

    const next = makeRichEl('p', 'Inside <code>timeline.ts</code>');
    const code = makeRichEl('code', 'timeline.ts', '<code>timeline.ts</code>');
    next.appendChild(makeRichText('Inside ') as unknown as ReturnType<typeof makeMockEl>);
    next.appendChild(code);

    patchStreamingInlineElement(
      cur as unknown as PatchedHtmlElement,
      next as unknown as PatchedHtmlElement,
      true,
    );

    const nodes = cur.childNodes as MockChildNode[];
    assertStrictEqual(nodes[0], txt, 'existing Text("Inside") node must stay untouched');
    assertStrictEqual(nodes[1]?.textContent, ' ', 'only the newly revealed space should fade in');
    assertStrictEqual(nodes[2]?.tagName, 'CODE', 'new <code> should be appended cleanly');
  });
});

Deno.test('patchListInPlace patches nested <ul> inside <li> recursively without replacing or re-fading prior sub-bullets', async () => {
  const doc = makeRichDoc();

  await withBrowserEnv({ document: doc }, () => {
    const curOl = makeRichEl('ol', '');
    const curOuterLi = makeRichEl(
      'li',
      '<strong>1. Regex:</strong><ul><li><code>a</code></li></ul>',
    );
    const curStrong = makeRichEl('strong', '1. Regex:', '<strong>1. Regex:</strong>');
    const curNestedUl = makeRichEl(
      'ul',
      '<li><code>a</code></li>',
      '<ul><li><code>a</code></li></ul>',
    );
    const curSubLi1 = makeRichEl('li', '<code>a</code>', '<li><code>a</code></li>');
    const curSubCode1 = makeRichEl('code', 'a', '<code>a</code>');
    curSubLi1.appendChild(curSubCode1);
    (curSubLi1 as unknown as PatchedHtmlElement)._rsPlainHtml = '<code>a</code>';
    (curSubLi1 as unknown as PatchedHtmlElement)._rsHtml = '<li><code>a</code></li>';
    curNestedUl.appendChild(curSubLi1);
    curOuterLi.appendChild(curStrong);
    curOuterLi.appendChild(curNestedUl);
    (curOuterLi as unknown as PatchedHtmlElement)._rsPlainHtml = curOuterLi.innerHTML;
    (curOuterLi as unknown as PatchedHtmlElement)._rsHtml = String(curOuterLi.outerHTML ?? '');
    curOl.appendChild(curOuterLi);

    const nextOl = makeRichEl('ol', '');
    const nextOuterLi = makeRichEl(
      'li',
      '<strong>1. Regex:</strong><ul><li><code>a</code></li><li><code>b</code></li></ul>',
    );
    const nextStrong = makeRichEl('strong', '1. Regex:', '<strong>1. Regex:</strong>');
    const nextNestedUl = makeRichEl(
      'ul',
      '<li><code>a</code></li><li><code>b</code></li>',
      '<ul><li><code>a</code></li><li><code>b</code></li></ul>',
    );
    const nextSubLi1 = makeRichEl('li', '<code>a</code>', '<li><code>a</code></li>');
    const nextSubLi2 = makeRichEl('li', '<code>b</code>', '<li><code>b</code></li>');
    nextNestedUl.appendChild(nextSubLi1);
    nextNestedUl.appendChild(nextSubLi2);
    nextOuterLi.appendChild(nextStrong);
    nextOuterLi.appendChild(nextNestedUl);
    nextOl.appendChild(nextOuterLi);

    patchListInPlace(
      curOl as unknown as PatchedHtmlElement,
      nextOl as unknown as PatchedHtmlElement,
      true,
      true,
    );

    assertStrictEqual(
      curOuterLi.children[1],
      curNestedUl,
      'nested <ul> must stay mounted in place instead of being replaced',
    );
    assert(
      !curNestedUl.classList.contains('rs-token-fade'),
      'nested <ul> must NOT receive rs-token-fade on sub-bullet updates',
    );
    assertStrictEqual(
      curNestedUl.children[0],
      curSubLi1,
      'existing first sub-bullet <li> must remain untouched',
    );
    assertStrictEqual(curNestedUl.children.length, 2, 'second sub-bullet should be appended');
    assert(
      curNestedUl.children[1]?.classList.contains('rs-stream-block-in'),
      'newly added sub-bullet should animate cleanly',
    );
  });
});

Deno.test('patchTableInPlace streams cell deltas in place, uses rs-table-row-in, and unwraps fades on finalize', async () => {
  const doc = makeRichDoc();

  const makeTable = (rows: string[][]) => {
    const wrap = makeRichEl('div', '');
    wrap.className = 'rs-table-wrap';
    const table = makeRichEl('table', '');
    const thead = makeRichEl('thead', '<tr><th>Col</th></tr>');
    const tbody = makeRichEl('tbody', '');
    for (const r of rows) {
      const tr = makeRichEl('tr', r.map((c) => `<td>${c}</td>`).join(''));
      for (const c of r) {
        const td = makeRichEl('td', c, `<td>${c}</td>`);
        td.appendChild(makeRichText(c) as unknown as ReturnType<typeof makeMockEl>);
        tr.appendChild(td);
      }
      tbody.appendChild(tr);
    }
    table.appendChild(thead);
    table.appendChild(tbody);
    wrap.appendChild(table);
    return { wrap, tbody };
  };

  await withBrowserEnv({ document: doc }, () => {
    const cur = makeTable([['Alpha']]);
    const next1 = makeTable([['Alpha beta'], ['Gamma']]);
    const ok = patchTableInPlace(
      cur.wrap as unknown as PatchedHtmlElement,
      next1.wrap as unknown as PatchedHtmlElement,
      true,
      true,
    );
    assert(ok, 'patchTableInPlace should succeed');
    const cell0 = cur.tbody.children[0]!.children[0]!;
    const fades = (cell0.childNodes as MockChildNode[]).filter((n) =>
      n.dataset?.rsFadeWrap === '1'
    );
    assertStrictEqual(fades.length, 1, 'cell delta should append a token-fade span');
    assertStrictEqual(fades[0]?.innerHTML, ' beta');
    const row1 = cur.tbody.children[1]!;
    assert(
      row1.classList.contains('rs-table-row-in'),
      'new table row should use pure opacity rs-table-row-in',
    );
    assert(
      !row1.classList.contains('rs-stream-block-in'),
      'new table row must not use translateY rs-stream-block-in',
    );

    // Finalizing (isStreaming=false) unwraps fade spans cleanly in place.
    const next2 = makeTable([['Alpha beta'], ['Gamma']]);
    patchTableInPlace(
      cur.wrap as unknown as PatchedHtmlElement,
      next2.wrap as unknown as PatchedHtmlElement,
      false,
      false,
    );
    const remainingFades = (cell0.childNodes as MockChildNode[]).filter(
      (n) => n.dataset?.rsFadeWrap === '1',
    );
    assertStrictEqual(remainingFades.length, 0, 'finalize should unwrap all cell fade spans');
  });
});

Deno.test('markdown image hydration, unwrapTokenFadeSpansInPlace, and replaceInnerHtmlPreservingInlineMedia preserve live <img> nodes', async () => {
  const doc = makeRichDoc();

  await withBrowserEnv({ document: doc }, () => {
    const standaloneP = makeRichEl('p', '');
    const img = makeRichEl('img', '') as unknown as ReturnType<typeof makeMockEl> & {
      src: string;
      loading: string;
      decoding: string;
      complete: boolean;
      naturalWidth: number;
    };
    img.src = 'https://westness.cc/images/terrane.png';
    img.setAttribute('src', 'https://westness.cc/images/terrane.png');
    img.complete = false;
    img.naturalWidth = 0;
    standaloneP.appendChild(img);

    hydrateMarkdownImages(standaloneP as unknown as Element, true);
    assertStrictEqual(img.loading, 'eager', 'streaming image should load eagerly');
    assertStrictEqual(img.decoding, 'async');
    assert(
      img.classList.contains('rs-md-img-standalone'),
      'standalone image should reserve layout',
    );
    assert(img.classList.contains('rs-img-pending'), 'unloaded image should carry rs-img-pending');

    // Inline image inside prose must NOT get standalone placeholder class.
    const inlineP = makeRichEl('p', '');
    inlineP.appendChild(makeRichText('Badge: ') as unknown as ReturnType<typeof makeMockEl>);
    const badgeImg = makeRichEl('img', '') as unknown as ReturnType<typeof makeMockEl> & {
      complete: boolean;
      naturalWidth: number;
    };
    badgeImg.setAttribute('src', 'https://example.com/badge.svg');
    badgeImg.complete = false;
    badgeImg.naturalWidth = 0;
    inlineP.appendChild(badgeImg);
    hydrateMarkdownImages(inlineP as unknown as Element, true);
    assert(
      !badgeImg.classList.contains('rs-md-img-standalone'),
      'inline badge image must not get standalone min-height class',
    );

    // unwrapTokenFadeSpansInPlace preserves sibling <img> while unwrapping text fade wrappers.
    const wrapP = makeRichEl('p', '');
    wrapP.appendChild(makeRichText('Hello ') as unknown as ReturnType<typeof makeMockEl>);
    wrapP.appendChild(createTokenFadeSpan('world') as unknown as ReturnType<typeof makeMockEl>);
    wrapP.appendChild(badgeImg);
    const unwrapped = unwrapTokenFadeSpansInPlace(wrapP as unknown as Element);
    assert(unwrapped, 'unwrapTokenFadeSpansInPlace should succeed');
    assertStrictEqual((wrapP.childNodes as MockChildNode[])[0]?.nodeValue, 'Hello world');
    assertStrictEqual(
      (wrapP.childNodes as MockChildNode[])[1],
      badgeImg as unknown as MockChildNode,
    );

    // replaceInnerHtmlPreservingInlineMedia reuses live <img> by src.
    let replacedWith: unknown = null;
    const host = makeRichEl('div', '');
    const existingImg = makeRichEl('img', '');
    existingImg.setAttribute('src', 'https://westness.cc/images/redstart.png');
    const nextImg = makeRichEl('img', '');
    nextImg.setAttribute('src', 'https://westness.cc/images/redstart.png');
    nextImg.replaceWith = (n: unknown) => {
      replacedWith = n;
    };
    let swapped = false;
    host.querySelectorAll = (sel: string) => {
      if (sel === 'img') return swapped ? [nextImg] : [existingImg];
      return [];
    };
    Object.defineProperty(host, 'innerHTML', {
      get: () => '',
      set: () => {
        swapped = true;
      },
      configurable: true,
    });
    replaceInnerHtmlPreservingInlineMedia(
      host as unknown as Element,
      '<img src="https://westness.cc/images/redstart.png">',
      true,
    );
    assertStrictEqual(replacedWith, existingImg, 'live <img> with matching src must be preserved');
  });
});

Deno.test('tryFeedActiveStreamTarget updates active smoother target without resetting displayedLen', async () => {
  const rafQueue: Array<(ts: number) => void> = [];
  await withBrowserEnv(
    {
      requestAnimationFrame: (cb: FrameRequestCallback) => rafQueue.push(cb),
      cancelAnimationFrame: () => {},
    },
    () => {
      resetStreamSmoother();
      const first = getSmoothedStreamBody(
        'sess:agent-1',
        'Hello world from Redstart',
        true,
        () => {},
      );
      assert(first.length > 0 && first.length < 25);
      assert(tryFeedActiveStreamTarget('sess:agent-1', 'Hello world from Redstart streaming'));
      assert(!tryFeedActiveStreamTarget('sess:other', 'different'));
      resetStreamSmoother();
    },
  );
});
