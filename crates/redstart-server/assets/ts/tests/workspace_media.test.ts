/// <reference lib="deno.ns" />
import { $ } from '@rs/dom';
import { renderMarkdown } from '@rs/markdown';
import { state } from '@rs/state';
import {
  clearToolMediaBlobCache,
  mediaMimeFromExt,
  putToolMediaBlob,
  resolveToolMediaTarget,
} from '@rs/tool_media';
import {
  clearWorkspaceMediaCaches,
  hydrateWorkspaceMediaCard,
  replaceInnerHtmlPreservingMedia,
  resolveMarkdownWorkspaceMedia,
  teardownMediaElements,
  type WorkspaceMediaCardElement,
  wsMediaMimeFromExt,
} from '@rs/workspace_media';
import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  type MockElement,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

function makeSizedBlob(size: number): Blob {
  const b = new Blob([]);
  Object.defineProperty(b, 'size', { value: size });
  return b;
}

class SizedBlobResponse extends Response {
  readonly #size: number;
  constructor(size: number) {
    super('', { status: 200 });
    this.#size = size;
  }
  override blob(): Promise<Blob> {
    return Promise.resolve(makeSizedBlob(this.#size));
  }
}

Deno.test('workspace_media: resolves paths, renders markdown media cards, hydrates audio/SVG, guards prototypes', async () => {
  resetAllClientState({ basePrefix: '/acp', token: '', defaultCwd: '/var/home/dev/repo' });
  clearToolMediaBlobCache();
  clearWorkspaceMediaCaches();
  state.cwd = '/var/home/dev/repo';

  const fetchedUrls: string[] = [];
  const downloads: Array<[string, string]> = [];
  const origCreateObjectURL = URL.createObjectURL;
  const origRevokeObjectURL = URL.revokeObjectURL;
  let createObjectUrlImpl: () => string = () => 'blob:mock-1';
  let revokeObjectUrlImpl: (u: string) => void = () => {};
  URL.createObjectURL = () => createObjectUrlImpl();
  URL.revokeObjectURL = (u: string) => revokeObjectUrlImpl(u);

  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const pendingTimers = new Set<number>();
  const trackedSetTimeout = (fn: () => void, ms?: number): number => {
    const id = realSetTimeout(() => {
      pendingTimers.delete(id);
      fn();
    }, ms);
    pendingTimers.add(id);
    return id;
  };
  const trackedClearTimeout = (id: number): void => {
    pendingTimers.delete(id);
    realClearTimeout(id);
  };

  const elements: Record<string, MockElement> = {};
  const mockDoc = makeMockDocument(elements);
  mockDoc.createElement = (tag: string): MockElement => {
    const el = makeMockEl(tag);
    if (tag.toLowerCase() === 'a') {
      const origClick = el.click;
      el.click = () => {
        origClick();
        const q = el.href.split('?')[1] ?? '';
        const params = new URLSearchParams(q);
        downloads.push([params.get('path') ?? '', params.get('cwd') ?? '']);
      };
    }
    return el;
  };

  try {
    await withBrowserEnv(
      {
        document: mockDoc,
        setTimeout: trackedSetTimeout,
        clearTimeout: trackedClearTimeout,
        fetch: (input: string | URL | Request): Promise<Response> => {
          const url = typeof input === 'string'
            ? input
            : input instanceof URL
            ? input.href
            : input.url;
          fetchedUrls.push(url);
          if (url.includes('sanitize=1')) {
            return Promise.resolve(
              new Response(
                '<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>',
                {
                  status: 200,
                  headers: { 'Content-Type': 'image/svg+xml; charset=utf-8' },
                },
              ),
            );
          }
          return Promise.resolve(new SizedBlobResponse(128));
        },
      },
      async () => {
        // 1. Resolution across file://, relative, absolute, and rejections
        const relImg = resolveMarkdownWorkspaceMedia('./screenshots/demo.png');
        assert(relImg !== null);
        assertStrictEqual(relImg.mediaKind, 'image');
        assertStrictEqual(relImg.fetchCwd, '/var/home/dev/repo');
        assertStrictEqual(relImg.fetchPath, 'screenshots/demo.png');

        const fileUriAudio = resolveMarkdownWorkspaceMedia('file:///home/dev/repo/audio/note.mp3');
        assert(fileUriAudio !== null);
        assertStrictEqual(fileUriAudio.mediaKind, 'audio');
        assertStrictEqual(fileUriAudio.fetchCwd, '/var/home/dev/repo');
        assertStrictEqual(fileUriAudio.fetchPath, 'audio/note.mp3');

        const absVideo = resolveMarkdownWorkspaceMedia('/var/home/dev/repo/out/clip.mp4');
        assert(absVideo !== null);
        assertStrictEqual(absVideo.mediaKind, 'video');
        assertStrictEqual(absVideo.fetchPath, 'out/clip.mp4');

        const localSvg = resolveMarkdownWorkspaceMedia('assets/logo.svg');
        assert(localSvg !== null);
        assertStrictEqual(localSvg.mediaKind, 'svg');

        assertStrictEqual(resolveMarkdownWorkspaceMedia('https://example.com/a.png'), null);
        assertStrictEqual(resolveMarkdownWorkspaceMedia('javascript:alert(1).png'), null);
        assertStrictEqual(resolveMarkdownWorkspaceMedia('../secret.png'), null);
        assertStrictEqual(resolveMarkdownWorkspaceMedia('./README.md'), null);

        // 2. Markdown rendering emits workspace media cards and preserves external https images
        const mdHtml = renderMarkdown([
          '![Demo Shot](./screenshots/demo.png)',
          '![Voice Clip](file:///home/dev/repo/audio/note.mp3)',
          '![External](https://example.com/pic.png)',
        ].join('\n\n'));
        assert(mdHtml.includes('rs-ws-media-card'), 'should emit workspace media card');
        assert(mdHtml.includes('data-media-kind="image"'));
        assert(mdHtml.includes('data-media-kind="audio"'));
        assert(
          mdHtml.includes('https://example.com/pic.png'),
          'external image should still render',
        );

        // 3. Direct streaming audio in cookie mode + sanitized SVG data URI hydration
        const audioCardMock = makeMockEl('div', 'audio-card');
        audioCardMock.classList.add('rs-ws-media-card');
        audioCardMock.dataset.mediaKey = encodeURIComponent(fileUriAudio.key);
        audioCardMock.dataset.mediaKind = 'audio';
        audioCardMock.dataset.mediaCwd = encodeURIComponent(fileUriAudio.fetchCwd);
        audioCardMock.dataset.mediaPath = encodeURIComponent(fileUriAudio.fetchPath);
        audioCardMock.dataset.mediaName = 'note.mp3';
        audioCardMock.dataset.mediaMime = 'audio/mpeg';
        audioCardMock.dataset.mediaBadge = 'MP3';
        audioCardMock.dataset.mediaAlt = 'Voice Clip';
        const stage = makeMockEl('span');
        stage.classList.add('rs-ws-media-stage');
        const dlBtn = makeMockEl('button');
        dlBtn.classList.add('rs-ws-media-dl');
        audioCardMock.appendChild(dlBtn);
        audioCardMock.appendChild(stage);
        elements['audio-card'] = audioCardMock;

        const audioCard = $<WorkspaceMediaCardElement>('audio-card');
        assert(audioCard !== null);
        hydrateWorkspaceMediaCard(audioCard);
        assertStrictEqual(stage.children.length, 1);
        const audioChild = stage.children[0];
        assert(audioChild !== undefined);
        assertStrictEqual(audioChild.tagName, 'AUDIO');
        assert(
          audioChild.src.includes('/acp/workspace/raw?cwd='),
          'cookie mode streams directly for Range scrubbing',
        );
        dlBtn.click();
        await Promise.resolve();
        await Promise.resolve();
        assertDeepEqual(downloads, [['audio/note.mp3', '/var/home/dev/repo']]);

        const svgCardMock = makeMockEl('div', 'svg-card');
        svgCardMock.classList.add('rs-ws-media-card');
        svgCardMock.dataset.mediaKey = encodeURIComponent(localSvg.key);
        svgCardMock.dataset.mediaKind = 'svg';
        svgCardMock.dataset.mediaCwd = encodeURIComponent(localSvg.fetchCwd);
        svgCardMock.dataset.mediaPath = encodeURIComponent(localSvg.fetchPath);
        svgCardMock.dataset.mediaName = 'logo.svg';
        svgCardMock.dataset.mediaMime = 'image/svg+xml';
        svgCardMock.dataset.mediaBadge = 'SVG';
        svgCardMock.dataset.mediaAlt = 'Logo';
        const svgStage = makeMockEl('span');
        svgStage.classList.add('rs-ws-media-stage');
        svgCardMock.appendChild(svgStage);
        elements['svg-card'] = svgCardMock;

        const svgCard = $<WorkspaceMediaCardElement>('svg-card');
        assert(svgCard !== null);
        hydrateWorkspaceMediaCard(svgCard);
        for (let i = 0; i < 20 && svgStage.children.length === 0; i++) {
          await flushAsync();
        }
        assertStrictEqual(svgStage.children.length, 1);
        const svgChild = svgStage.children[0];
        assert(svgChild !== undefined);
        assertStrictEqual(svgChild.tagName, 'IMG');
        assert(svgChild.src.startsWith('data:image/svg+xml;charset=utf-8,'));
        assert(fetchedUrls.some((u) => u.includes('sanitize=1')));

        // 4. Angle-bracket paths with spaces/parentheses & linked workspace media
        const spaced = resolveMarkdownWorkspaceMedia('<screenshots/my demo (1).png>');
        assert(spaced !== null);
        assertStrictEqual(spaced.fetchPath, 'screenshots/my demo (1).png');
        assertStrictEqual(resolveMarkdownWorkspaceMedia('screenshots/my demo.png'), null);
        const linkedMd = renderMarkdown(
          '[![Clip](./clips/demo.mp4)](file:///home/dev/repo/clips/demo.mp4)',
        );
        assert(linkedMd.includes('rs-ws-media-card'));
        assert(
          !linkedMd.includes('rs-file-link'),
          'linked workspace media must not be wrapped in conflicting anchor',
        );
        const inlineMd = renderMarkdown('See ![Shot](<screenshots/my demo (1).png>) for details.');
        assert(
          inlineMd.includes('<span class="rs-ws-media-card"'),
          'inline media inside <p> must use phrasing <span>',
        );
        assert(inlineMd.includes('for details.'), 'trailing paragraph text must be preserved');
        assert(
          !inlineMd.includes('<div class="rs-ws-media-card"'),
          'inline media must not inject <div> into <p>',
        );
        const extBracket = renderMarkdown('![Logo](<https://example.com/logo.png>)');
        assert(extBracket.includes('src="https://example.com/logo.png"'));

        // 5. Standalone media line following text breaks paragraph cleanly
        const afterText = renderMarkdown('Look below:\n![Demo](./screenshots/demo.png)');
        assert(afterText.startsWith('<p>Look below:</p><div class="rs-ws-media-card"'));

        // 6. teardownMediaElements pauses/clears <audio> and <video>
        let paused = 0;
        let removedSrc = 0;
        let loaded = 0;
        const mockAudio = makeMockEl('audio');
        mockAudio.pause = () => {
          paused++;
        };
        mockAudio.removeAttribute = (a: string) => {
          if (a === 'src') removedSrc++;
        };
        mockAudio.load = () => {
          loaded++;
        };
        const mediaHost = makeMockEl('div', 'media-host');
        mediaHost.querySelectorAll = (sel: string) => (sel === 'audio, video' ? [mockAudio] : []);
        elements['media-host'] = mediaHost;
        teardownMediaElements($('media-host'));
        assertStrictEqual(paused, 1);
        assertStrictEqual(removedSrc, 1);
        assertStrictEqual(loaded, 1);

        // 7. toolMediaBlobCache mount grace prevents TOCTOU eviction before DOM mount
        const revoked: string[] = [];
        let blobSeq = 0;
        createObjectUrlImpl = () => `blob:grace-${++blobSeq}`;
        revokeObjectUrlImpl = (u: string) => {
          revoked.push(u);
        };
        const b1 = putToolMediaBlob('k1', makeSizedBlob(15 * 1024 * 1024));
        const b2 = putToolMediaBlob('k2', makeSizedBlob(15 * 1024 * 1024));
        const b3 = putToolMediaBlob('k3', makeSizedBlob(15 * 1024 * 1024));
        assert(b1 && b2 && b3);
        assertStrictEqual(
          revoked.length,
          0,
          'freshly created blobs inside grace window must not be evicted before DOM mount',
        );

        // 8. replaceInnerHtmlPreservingMedia preserves already-hydrated cards during streaming patch
        let swapped = false;
        const preservedCard = makeMockEl('span');
        preservedCard._rsMediaKey = fileUriAudio.key;
        preservedCard.classList.add('rs-ws-media-card');
        preservedCard.dataset.mediaKey = encodeURIComponent(fileUriAudio.key);
        preservedCard.dataset.mediaCwd = encodeURIComponent(fileUriAudio.fetchCwd);
        preservedCard.dataset.mediaPath = encodeURIComponent(fileUriAudio.fetchPath);
        const placeholderCard = makeMockEl('span');
        placeholderCard.dataset.mediaKey = encodeURIComponent(fileUriAudio.key);
        placeholderCard.replaceWith = (node: MockElement) => {
          if (node === preservedCard) swapped = true;
        };
        let phase = 0;
        const containerMock = makeMockEl('div', 'patch-container');
        Object.defineProperty(containerMock, 'innerHTML', {
          get(): string {
            return '';
          },
          set(_: string) {
            phase = 1;
          },
          configurable: true,
        });
        containerMock.querySelectorAll = (sel: string) => {
          if (sel !== '.rs-ws-media-card') return [];
          return phase === 0 ? [preservedCard] : [placeholderCard];
        };
        elements['patch-container'] = containerMock;
        replaceInnerHtmlPreservingMedia(
          $('patch-container'),
          '<span class="rs-ws-media-card"></span> more text',
        );
        assertStrictEqual(
          swapped,
          true,
          'already-hydrated inline card must be preserved across innerHTML patch',
        );

        // 9. Prototype property names as file extensions must never match MIME maps or throw
        for (
          const protoExt of ['constructor', '__proto__', 'toString', 'valueOf', 'hasOwnProperty']
        ) {
          const file = `foo.${protoExt}`;
          assertStrictEqual(
            wsMediaMimeFromExt(file),
            null,
            `wsMediaMimeFromExt must reject .${protoExt}`,
          );
          assertStrictEqual(
            resolveMarkdownWorkspaceMedia(file),
            null,
            `resolveMarkdownWorkspaceMedia must reject .${protoExt}`,
          );
          const standalone = renderMarkdown(`![diagram](${file})`);
          assert(
            !standalone.includes('rs-ws-media-card'),
            `standalone .${protoExt} must not emit media card`,
          );
          const inline = renderMarkdown(`See ![diagram](${file}) here.`);
          assert(
            !inline.includes('rs-ws-media-card'),
            `inline .${protoExt} must not emit media card`,
          );
          assertStrictEqual(
            mediaMimeFromExt(file),
            null,
            `mediaMimeFromExt must reject .${protoExt}`,
          );
          assertStrictEqual(
            resolveToolMediaTarget(`Read ${file}`, 'read', '', '/var/home/dev/repo'),
            null,
            `resolveToolMediaTarget must reject .${protoExt}`,
          );
        }
      },
    );
  } finally {
    for (const id of pendingTimers) realClearTimeout(id);
    pendingTimers.clear();
    clearToolMediaBlobCache();
    clearWorkspaceMediaCaches();
    URL.createObjectURL = origCreateObjectURL;
    URL.revokeObjectURL = origRevokeObjectURL;
    resetAllClientState();
  }
});
