import { assert, assertStrictEqual } from './assert.ts';
import { makeMockDocument, makeMockEl } from './mock_dom.ts';
import { resetAllClientState, withBrowserEnv } from './test_env.ts';
import { downloadWorkspaceFile, resolveWorkspaceFileHref } from '@rs/workspace_download';
import { state } from '@rs/state';

Deno.test('downloadWorkspaceFile: HEAD preflight blocks broken native anchor downloads on 400 and streams on 200', async () => {
  resetAllClientState();
  const statusEl = makeMockEl('div', 'rs-status');
  const doc = makeMockDocument({ 'rs-status': statusEl });
  const clickedAnchors: Array<{ href: string; download: string }> = [];
  const origCreate = doc.createElement;
  doc.createElement = (tag: string) => {
    const el = origCreate(tag);
    if (tag.toLowerCase() === 'a') {
      const origClick = el.click;
      el.click = () => {
        clickedAnchors.push({ href: el.href, download: el.download });
        origClick();
      };
    }
    return el;
  };

  state.cwd = '/var/home/brad/source/repos/redstart';
  const origFetch = globalThis.fetch;
  const seenMethods: string[] = [];
  let headStatus = 400;

  await withBrowserEnv({ document: doc }, async () => {
    try {
      globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
        seenMethods.push(init?.method ?? 'GET');
        if (headStatus === 400) {
          return Promise.resolve(
            new Response(null, {
              status: 400,
              headers: { 'X-Redstart-Error': 'file not available in workspace' },
            }),
          );
        }
        return Promise.resolve(new Response(null, { status: headStatus }));
      }) as typeof fetch;

      // 400 from HEAD preflight aborts before clicking an anchor (avoiding Chrome "Site wasn't available").
      await downloadWorkspaceFile('/home/brad/.gemini/antigravity-cli/brain/id/plan.md');
      assertStrictEqual(seenMethods[0], 'HEAD');
      assertStrictEqual(clickedAnchors.length, 0);

      // 200 OK from HEAD preflight proceeds to native streaming anchor download.
      headStatus = 200;
      await downloadWorkspaceFile('/home/brad/.gemini/antigravity-cli/brain/id/scratch/star.svg');
      assertStrictEqual(seenMethods[1], 'HEAD');
      assertStrictEqual(clickedAnchors.length, 1);
      assert(clickedAnchors[0]!.href.includes('/workspace/download?'));
      assertStrictEqual(clickedAnchors[0]!.download, 'star.svg');

      // 405 Method Not Allowed (older server) falls through to native anchor download.
      headStatus = 405;
      await downloadWorkspaceFile('README.md');
      assertStrictEqual(clickedAnchors.length, 2);
    } finally {
      globalThis.fetch = origFetch;
    }
  });
});

Deno.test('resolveWorkspaceFileHref: normalizes Windows file:// URIs, case, verbatim cwd, and Unix /var/home alias', () => {
  resetAllClientState();

  // Contained Windows file:// URI matches backslash cwd case-insensitively.
  const winRel = resolveWorkspaceFileHref(
    'file:///C:/Users/Brad/repo/src/Main.rs',
    'C:\\Users\\Brad\\repo',
  );
  assert(winRel !== null);
  assertStrictEqual(winRel.path, 'src/Main.rs');
  assertStrictEqual(winRel.isRelative, true);
  assertStrictEqual(winRel.isArtifact, false);

  const winMixedCase = resolveWorkspaceFileHref(
    'file:///c:/users/brad/REPO/build/app.apk',
    '\\\\?\\C:\\Users\\Brad\\repo',
  );
  assert(winMixedCase !== null);
  assertStrictEqual(winMixedCase.path, 'build/app.apk');
  assertStrictEqual(winMixedCase.isRelative, true);
  assertStrictEqual(winMixedCase.isArtifact, true);

  // Windows file outside cwd strips leading slash so server receives valid C:/... path.
  const winArtifactRoot = resolveWorkspaceFileHref(
    'file:///C:/Users/Brad/.gemini/antigravity-cli/brain/conv/plan.md',
    'C:\\Users\\Brad\\repo',
  );
  assert(winArtifactRoot !== null);
  assertStrictEqual(
    winArtifactRoot.path,
    'C:/Users/Brad/.gemini/antigravity-cli/brain/conv/plan.md',
  );
  assertStrictEqual(winArtifactRoot.isRelative, false);

  // Prefix boundary is respected on Windows (repo-evil != repo).
  const winSibling = resolveWorkspaceFileHref(
    'file:///C:/Users/Brad/repo-evil/secret.txt',
    'C:\\Users\\Brad\\repo',
  );
  assert(winSibling !== null);
  assertStrictEqual(winSibling.isRelative, false);
  assertStrictEqual(winSibling.path, 'C:/Users/Brad/repo-evil/secret.txt');

  // Windows drive-root cwd matches files directly under drive root.
  const winDriveRoot = resolveWorkspaceFileHref('file:///C:/README.md', 'C:\\');
  assert(winDriveRoot !== null);
  assertStrictEqual(winDriveRoot.path, 'README.md');
  assertStrictEqual(winDriveRoot.isRelative, true);

  // Unix /var/home <-> /home alias continues to resolve relatively.
  const unixAlias = resolveWorkspaceFileHref(
    'file:///home/brad/source/repos/redstart/README.md',
    '/var/home/brad/source/repos/redstart',
  );
  assert(unixAlias !== null);
  assertStrictEqual(unixAlias.path, 'README.md');
  assertStrictEqual(unixAlias.isRelative, true);
});
