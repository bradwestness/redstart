/// <reference lib="deno.ns" />
import { type AuthImageElement, loadAuthImageInto, wsUrlForAgent } from '@rs/api';
import { $ } from '@rs/dom';
import { patchMarkdownBlocksInPlace, renderMarkdown } from '@rs/markdown';
import { clearToolMediaBlobCache, fetchToolMediaBlobUrl, toolMediaBlobCache } from '@rs/tool_media';
import { assert, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

class SizedBlobResponse extends Response {
  readonly #size: number;
  constructor(size: number) {
    super('', { status: 200 });
    this.#size = size;
  }
  override blob(): Promise<Blob> {
    const b = new Blob([]);
    Object.defineProperty(b, 'size', { value: this.#size });
    return Promise.resolve(b);
  }
}

Deno.test('markdown: bare list prefixes never hang and code-card -> svg-card transition hydrates', async () => {
  resetAllClientState({ basePrefix: '/acp', token: 'tok' });

  for (const sample of ['- ', '* ', '+ ', '1. ', '  - ', 'Intro\n- ', '1. \nNext']) {
    const out = renderMarkdown(sample);
    assertStrictEqual(typeof out, 'string');
    assert(out.length > 0, `expected non-empty HTML for ${JSON.stringify(sample)}`);
  }

  let svgFetchCalls = 0;
  let replacedWith: MockElement | null = null;

  const curCode = makeMockEl('div');
  curCode.classList.add('rs-code-card');
  curCode.innerHTML = '<pre><code>graph TD</code></pre>';
  curCode.outerHTML = '<div class="rs-code-card"><pre><code>graph TD</code></pre></div>';
  curCode.replaceWith = (node: MockElement) => {
    replacedWith = node;
  };

  const nextSvg = makeMockEl('div');
  nextSvg.classList.add('rs-code-card', 'rs-svg-card');
  nextSvg.dataset.svgKind = 'mermaid';
  nextSvg.dataset.svgSource = encodeURIComponent('graph TD\nA-->B');
  nextSvg.dataset.svgComplete = '1';
  const stage = makeMockEl('div');
  stage.classList.add('rs-svg-stage');
  const renderedImg = makeMockEl('img');
  renderedImg.classList.add('rs-rendered-svg');
  stage.appendChild(renderedImg);
  nextSvg.appendChild(stage);
  nextSvg.innerHTML = '<div class="rs-svg-stage"></div>';
  nextSvg.outerHTML =
    '<div class="rs-code-card rs-svg-card"><div class="rs-svg-stage"></div></div>';

  const body = makeMockEl('div', 'md-body');
  body.appendChild(curCode);

  const mockDoc = makeMockDocument({ 'md-body': body });
  mockDoc.createElement = (tag: string): MockElement => {
    const el = makeMockEl(tag);
    if (tag === 'template') {
      el.content = { children: [nextSvg] };
    }
    return el;
  };

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        fetch: (input: string | URL | Request): Promise<Response> => {
          const url = typeof input === 'string'
            ? input
            : input instanceof URL
            ? input.href
            : input.url;
          if (url.includes('/api/render/svg')) {
            svgFetchCalls += 1;
            return Promise.resolve(
              new Response('<svg xmlns="http://www.w3.org/2000/svg"></svg>', {
                status: 200,
                headers: { 'Content-Type': 'image/svg+xml' },
              }),
            );
          }
          return Promise.resolve(new Response('', { status: 404 }));
        },
      },
      async () => {
        const bodyEl = $('md-body');
        assert(bodyEl !== null);
        patchMarkdownBlocksInPlace(bodyEl, '```mermaid\ngraph TD\nA-->B\n```', false, false);
        assertStrictEqual(replacedWith, nextSvg, 'code card must be replaced with svg card');
        assertStrictEqual(svgFetchCalls, 1, 'hydrated SVG card should run after replacement');
        await flushAsync();
        assertStrictEqual(nextSvg.dataset.svgReady, '1');
        assert(renderedImg.src.startsWith('data:image/svg+xml;charset=utf-8,'));
      },
    );
  } finally {
    resetAllClientState();
  }
});

Deno.test('auth URLs, detached img ObjectURL leak prevention, and toolMediaBlobCache budget + pagehide', async () => {
  resetAllClientState(null);
  clearToolMediaBlobCache();

  const createdUrls: string[] = [];
  const revokedUrls: string[] = [];
  let fetchUrls: string[] = [];
  let nextBlobId = 1;

  const origCreateObjectURL = URL.createObjectURL;
  const origRevokeObjectURL = URL.revokeObjectURL;
  URL.createObjectURL = (): string => {
    const u = `blob:test/${nextBlobId++}`;
    createdUrls.push(u);
    return u;
  };
  URL.revokeObjectURL = (u: string): void => {
    revokedUrls.push(u);
  };

  const shellEl = makeMockEl('div');
  shellEl.classList.add('rs-shell');
  shellEl.dataset.basePrefix = '/acp/';
  shellEl.dataset.defaultCwd = '/repo';
  const mockDoc = makeMockDocument({}, shellEl);

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        location: { protocol: 'https:', host: 'box.ts.net', search: '?token=sec' },
        fetch: async (input: string | URL | Request): Promise<Response> => {
          const url = typeof input === 'string'
            ? input
            : input instanceof URL
            ? input.href
            : input.url;
          fetchUrls.push(url);
          await new Promise((r) => setTimeout(r, 10));
          return new SizedBlobResponse(12 * 1024 * 1024);
        },
      },
      async () => {
        assertStrictEqual(wsUrlForAgent('agy'), 'wss://box.ts.net/acp/agy?token=sec');
        assertStrictEqual(wsUrlForAgent(null), 'wss://box.ts.net/acp?token=sec');

        const detachedImg: AuthImageElement = {
          isConnected: true,
          dataset: {},
          removeAttribute: () => {},
        };
        const pDetached = loadAuthImageInto(detachedImg, '/workspace/raw?cwd=/repo&path=a.png');
        detachedImg.isConnected = false;
        await pDetached;
        assertStrictEqual(createdUrls.length, 0, 'detached img must not leak an ObjectURL');

        fetchUrls = [];
        const [u1, u2] = await Promise.all([
          fetchToolMediaBlobUrl('/repo/a.png', [['/repo', 'a.png']]),
          fetchToolMediaBlobUrl('/repo/a.png', [['/repo', 'a.png']]),
        ]);
        assertStrictEqual(u1, u2, 'concurrent fetches must share one blob URL');
        assertStrictEqual(fetchUrls.length, 1, 'concurrent fetches must deduplicate network call');
        const firstUrl = fetchUrls[0];
        assert(firstUrl !== undefined);
        assert(
          firstUrl.startsWith('/acp/workspace/raw?'),
          `expected /acp prefix, got ${firstUrl}`,
        );
        assertStrictEqual(createdUrls.length, 1);

        await fetchToolMediaBlobUrl('/repo/b.png', [['/repo', 'b.png']]);
        await fetchToolMediaBlobUrl('/repo/c.png', [['/repo', 'c.png']]);
        assert(
          revokedUrls.includes(u1),
          'oldest unused blob should be evicted under 32 MB budget',
        );

        assert(toolMediaBlobCache.size > 0);
        globalThis.dispatchEvent(new Event('pagehide'));
        assertStrictEqual(toolMediaBlobCache.size, 0);
      },
    );
  } finally {
    clearToolMediaBlobCache();
    URL.createObjectURL = origCreateObjectURL;
    URL.revokeObjectURL = origRevokeObjectURL;
    resetAllClientState();
  }
});
