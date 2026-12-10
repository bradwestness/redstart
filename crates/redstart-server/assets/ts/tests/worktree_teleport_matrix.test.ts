import { assert, assertEquals } from 'jsr:@std/assert@1';
import { formatMatrixDuration, parseArtifactPathsInput } from '@rs/fleet_matrix';
import { state } from '@rs/state';
import { consumeHandoffDraftFromUrl, formatOsArchLabel } from '@rs/worktree_teleport';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';
Deno.test('worktree_teleport & fleet_matrix format OS/arch, durations, and artifact paths', () => {
  assertEquals(formatOsArchLabel('macos', 'aarch64'), 'macOS · arm64');
  assertEquals(formatOsArchLabel('linux', 'x86_64'), 'Linux · x86_64');
  assertEquals(formatOsArchLabel('windows', 'unknown'), 'Windows');

  assertEquals(parseArtifactPathsInput('target/release/a, dist/b\n out/c , '), [
    'target/release/a',
    'dist/b',
    'out/c',
  ]);
  assertEquals(formatMatrixDuration(420), '420ms');
  assertEquals(formatMatrixDuration(2500), '2.5s');
  assertEquals(formatMatrixDuration(125_000), '2m 5s');
});

Deno.test('consumeHandoffDraftFromUrl hydrates composer draft and strips draft_id', async () => {
  const doc = makeMockDocument();
  const promptInput = makeMockEl('textarea', 'rs-prompt-input');
  let inputEvents = 0;
  promptInput.addEventListener('input', () => {
    inputEvents += 1;
  });
  doc.body.append(promptInput);

  let replacedUrl = '';
  try {
    await withBrowserEnv(
      {
        document: doc,
        location: {
          href: 'https://host-b.tail.ts.net/?session=s1&agent=omp&draft_id=draft-abc',
          origin: 'https://host-b.tail.ts.net',
          pathname: '/',
          search: '?session=s1&agent=omp&draft_id=draft-abc',
        },
        fetch: (input: string | URL | Request) => {
          const url = typeof input === 'string'
            ? input
            : input instanceof URL
            ? input.toString()
            : input.url;
          if (url.includes('/api/sessions/handoff-draft/draft-abc')) {
            return Promise.resolve(
              new Response(
                JSON.stringify({
                  draft_id: 'draft-abc',
                  session_id: 's1',
                  agent_id: 'omp',
                  text: 'Continuing work teleported from host-a.\n\nNext step: ',
                }),
                { status: 200, headers: { 'content-type': 'application/json' } },
              ),
            );
          }
          return Promise.resolve(new Response('{}', { status: 404 }));
        },
        history: {
          replaceState: (_s: unknown, _t: string, url?: string | URL | null) => {
            replacedUrl = String(url ?? '');
          },
        },
      },
      async () => {
        await consumeHandoffDraftFromUrl(
          new URLSearchParams('session=s1&agent=omp&draft_id=draft-abc'),
        );
        assertEquals(
          promptInput.value,
          'Continuing work teleported from host-a.\n\nNext step: ',
        );
        assertEquals(
          state.drafts.get('s1')?.text,
          'Continuing work teleported from host-a.\n\nNext step:',
        );
        assertEquals(inputEvents, 1);
        assert(!replacedUrl.includes('draft_id'));
        assert(replacedUrl.includes('session=s1'));
      },
    );
  } finally {
    resetAllClientState();
  }
});
