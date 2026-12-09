/// <reference lib="deno.ns" />
import { assert, assertStrictEqual } from './assert.ts';
import { renderInlineMd, renderMarkdown } from '@rs/markdown';
import { safeAutoLinkHttpUrl, splitBareUrlCandidate } from '@rs/markdown_extras';
import { state } from '@rs/state';
import { tryRenderStandaloneWorkspaceMedia } from '@rs/workspace_media';

Deno.test('renderInlineMd autolinks backtick-wrapped and double-backtick http(s) URLs safely', () => {
  const html = renderInlineMd(
    'Opened PR #17 (`https://github.com/bradwestness/folio-mcp/pull/17`) and checking ``http://localhost:9123/healthz``.',
  );
  assert(
    html.includes(
      '(<a class="rs-code-link" href="https://github.com/bradwestness/folio-mcp/pull/17" target="_blank" rel="noopener noreferrer"><code>https://github.com/bradwestness/folio-mcp/pull/17</code></a>)',
    ),
    `expected clickable backtick URL, got: ${html}`,
  );
  assert(
    html.includes(
      '<a class="rs-code-link" href="http://localhost:9123/healthz" target="_blank" rel="noopener noreferrer"><code>http://localhost:9123/healthz</code></a>',
    ),
    `expected clickable double-backtick URL, got: ${html}`,
  );

  // Non-URL inline code or commands containing URLs must remain plain <code>.
  const cmdHtml = renderInlineMd('Run `curl https://example.com` and `v0.5.1`');
  assert(!cmdHtml.includes('<a '), `command inline code must not autolink: ${cmdHtml}`);

  // Unsafe schemes inside backticks must never become links.
  const xssHtml = renderInlineMd(
    'Ignore `javascript:alert(1)` and `file:///etc/passwd` and `data:text/html,hi`',
  );
  assert(!xssHtml.includes('<a '), `unsafe schemes must not autolink: ${xssHtml}`);

  // Explicit Markdown link with a backtick URL label must NOT emit nested <a> tags.
  const explicitHtml = renderInlineMd('[`https://a.example.com`](https://b.example.com)');
  const anchorCount = (explicitHtml.match(/<a\b/g) ?? []).length;
  assertStrictEqual(anchorCount, 1);
  assert(
    explicitHtml.includes(
      '<a href="https://b.example.com" target="_blank" rel="noopener noreferrer"><code>https://a.example.com</code></a>',
    ),
    `expected single outer anchor with plain code child, got: ${explicitHtml}`,
  );
});

Deno.test('renderInlineMd autolinks bare and angle-bracket URLs with balanced parens and underscores', () => {
  const bareHtml = renderInlineMd(
    'See https://en.wikipedia.org/wiki/Rust_(programming_language) and (https://example.com/a_b_c). Also <https://github.com/org/repo>.',
  );
  assert(
    bareHtml.includes(
      '<a href="https://en.wikipedia.org/wiki/Rust_(programming_language)" target="_blank" rel="noopener noreferrer">https://en.wikipedia.org/wiki/Rust_(programming_language)</a>',
    ),
    `expected balanced-paren Wikipedia URL, got: ${bareHtml}`,
  );
  assert(
    bareHtml.includes(
      '(<a href="https://example.com/a_b_c" target="_blank" rel="noopener noreferrer">https://example.com/a_b_c</a>).',
    ),
    `expected bare URL inside parens with underscores intact, got: ${bareHtml}`,
  );
  assert(
    bareHtml.includes(
      '<a href="https://github.com/org/repo" target="_blank" rel="noopener noreferrer">https://github.com/org/repo</a>.',
    ),
    `expected angle-bracket autolink, got: ${bareHtml}`,
  );

  // Unit boundary assertions.
  assertStrictEqual(safeAutoLinkHttpUrl('https://'), '');
  assertStrictEqual(safeAutoLinkHttpUrl('https://bad..host/path'), '');
  assertStrictEqual(safeAutoLinkHttpUrl('https://[::1]:8080/ok'), 'https://[::1]:8080/ok');
  const split = splitBareUrlCandidate('https://example.com/x_(y)).');
  assertStrictEqual(split.url, 'https://example.com/x_(y)');
  assertStrictEqual(split.trailing, ').');
});

Deno.test('renderInlineMd preserves emphasis and strikethrough around bare URLs without corrupting href', () => {
  const cases: Array<[string, string]> = [
    [
      '**See https://github.com/org/repo**',
      '<strong>See <a href="https://github.com/org/repo" target="_blank" rel="noopener noreferrer">https://github.com/org/repo</a></strong>',
    ],
    [
      '**https://example.com/docs**',
      '<strong><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></strong>',
    ],
    [
      '__See https://example.com/a_b__',
      '<strong>See <a href="https://example.com/a_b" target="_blank" rel="noopener noreferrer">https://example.com/a_b</a></strong>',
    ],
    [
      '__https://example.com/docs__',
      '<strong><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></strong>',
    ],
    [
      '~~See https://example.com/~user~~',
      '<del>See <a href="https://example.com/~user" target="_blank" rel="noopener noreferrer">https://example.com/~user</a></del>',
    ],
    [
      '~~https://example.com/docs~~',
      '<del><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></del>',
    ],
    [
      '*See https://example.com/docs*',
      '<em>See <a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></em>',
    ],
    [
      '*https://example.com/docs*',
      '<em><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></em>',
    ],
    [
      '***See https://example.com/docs***',
      '<strong><em>See <a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></em></strong>',
    ],
    [
      '***https://example.com/docs***',
      '<strong><em><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></em></strong>',
    ],
    [
      '**https://example.com/docs.**',
      '<strong><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a>.</strong>',
    ],
    [
      '**https://example.com/docs**.',
      '<strong><a href="https://example.com/docs" target="_blank" rel="noopener noreferrer">https://example.com/docs</a></strong>.',
    ],
  ];
  for (const [input, expected] of cases) {
    assertStrictEqual(renderInlineMd(input), expected);
  }

  // Emphasis delimiters inside code spans, explicit links, or bare URLs must not break formatting.
  assertStrictEqual(
    renderInlineMd('**Use `a**b` and [docs](https://example.com/a**b)**'),
    '<strong>Use <code>a**b</code> and <a href="https://example.com/a**b" target="_blank" rel="noopener noreferrer">docs</a></strong>',
  );
  assertStrictEqual(
    renderInlineMd('Visit https://example.com/a__b__c now'),
    'Visit <a href="https://example.com/a__b__c" target="_blank" rel="noopener noreferrer">https://example.com/a__b__c</a> now',
  );
});

Deno.test('renderInlineMd keeps $ inside URLs and links intact instead of parsing inline math', () => {
  const twoUrls = renderInlineMd(
    'See https://api.example.com/items?$filter=a and https://api.example.com/items?$select=b',
  );
  assert(!twoUrls.includes('rs-math-inline'), `must not treat URL $ params as math: ${twoUrls}`);
  assertStrictEqual(
    twoUrls,
    'See <a href="https://api.example.com/items?$filter=a" target="_blank" rel="noopener noreferrer">https://api.example.com/items?$filter=a</a> and <a href="https://api.example.com/items?$select=b" target="_blank" rel="noopener noreferrer">https://api.example.com/items?$select=b</a>',
  );

  const bareTwoDollars = renderInlineMd('https://example.com/?a=$x&b=$y');
  assert(
    !bareTwoDollars.includes('rs-math-inline'),
    `bare URL $ must stay intact: ${bareTwoDollars}`,
  );
  assertStrictEqual(
    bareTwoDollars,
    '<a href="https://example.com/?a=$x&amp;b=$y" target="_blank" rel="noopener noreferrer">https://example.com/?a=$x&amp;b=$y</a>',
  );

  const angleDollars = renderInlineMd('<https://example.com/$a$>');
  assert(!angleDollars.includes('rs-math-inline'), `angle URL $ must stay intact: ${angleDollars}`);
  assertStrictEqual(
    angleDollars,
    '<a href="https://example.com/$a$" target="_blank" rel="noopener noreferrer">https://example.com/$a$</a>',
  );

  const mdLinkDollars = renderInlineMd('[docs](https://example.com/?a=$x&b=$y)');
  assert(
    !mdLinkDollars.includes('rs-math-inline'),
    `link dest $ must stay intact: ${mdLinkDollars}`,
  );
  assertStrictEqual(
    mdLinkDollars,
    '<a href="https://example.com/?a=$x&amp;b=$y" target="_blank" rel="noopener noreferrer">docs</a>',
  );

  // Genuine inline math alongside URLs and inside link labels still renders.
  const mixed = renderInlineMd(
    'Check $E = mc^2$ at https://example.com/?$q=1 and [See $x^2$](https://example.com/?a=$x&b=$y)',
  );
  assert(mixed.includes('<span class="rs-math-inline">E = mc<sup>2</sup></span>'), `got: ${mixed}`);
  assert(
    mixed.includes(
      '<a href="https://example.com/?$q=1" target="_blank" rel="noopener noreferrer">https://example.com/?$q=1</a>',
    ),
    `got: ${mixed}`,
  );
  assert(
    mixed.includes(
      '<a href="https://example.com/?a=$x&amp;b=$y" target="_blank" rel="noopener noreferrer">See <span class="rs-math-inline">x<sup>2</sup></span></a>',
    ),
    `got: ${mixed}`,
  );
});

Deno.test('renderInlineMd prevents nested anchors, rejects unsafe payloads, and stays linear on pathological input', () => {
  const nested = renderInlineMd(
    '[See https://a.example.com and <https://b.example.com>](https://c.example.com)',
  );
  assertStrictEqual((nested.match(/<a\b/g) ?? []).length, 1);
  assertStrictEqual(
    nested,
    '<a href="https://c.example.com" target="_blank" rel="noopener noreferrer">See https://a.example.com and &lt;https://b.example.com&gt;</a>',
  );

  const xss = renderInlineMd(
    '<https://example.com/"onclick="alert(1)> [click](javascript:alert(1)) ![x](javascript:alert(1))',
  );
  assert(!xss.includes('<a '), `must not emit unsafe anchor: ${xss}`);
  assert(!xss.includes('<img '), `must not emit unsafe img: ${xss}`);

  const pathological = `${'*** '.repeat(2000)}${'<https://a '.repeat(2000)}${
    '[a](b '.repeat(2000)
  }`;
  const out = renderInlineMd(pathological);
  assert(out.length > 0);
});

Deno.test('renderInlineMd supports balanced parens in unbracketed Markdown link and image destinations', () => {
  assertStrictEqual(
    renderInlineMd('[Rust](https://en.wikipedia.org/wiki/Rust_(programming_language))'),
    '<a href="https://en.wikipedia.org/wiki/Rust_(programming_language)" target="_blank" rel="noopener noreferrer">Rust</a>',
  );
  assertStrictEqual(
    renderInlineMd(
      '[String](https://learn.microsoft.com/en-us/dotnet/api/system.string(v=vs.110))',
    ),
    '<a href="https://learn.microsoft.com/en-us/dotnet/api/system.string(v=vs.110)" target="_blank" rel="noopener noreferrer">String</a>',
  );
  assertStrictEqual(
    renderInlineMd('([Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)))'),
    '(<a href="https://en.wikipedia.org/wiki/Rust_(programming_language)" target="_blank" rel="noopener noreferrer">Rust</a>)',
  );
  assertStrictEqual(
    renderInlineMd('![Rust](https://example.com/img_(1).png "Logo")'),
    '<img src="https://example.com/img_(1).png" alt="Rust" loading="lazy">',
  );

  // Unbalanced opening paren in destination must not produce a link.
  const broken = renderInlineMd('[Broken](https://example.com/a_(b)');
  assert(
    !broken.includes('<a href="https://example.com/a_(b"'),
    `must not truncate unbalanced dest: ${broken}`,
  );
});

Deno.test('renderInlineMd does not let an earlier $ swallow subsequent URLs, links, or code spans', () => {
  const bareAfterDollar = renderInlineMd(
    'Total is $5, see https://api.example.com/items?$filter=a',
  );
  assert(!bareAfterDollar.includes('rs-math-inline'), `unexpected math span: ${bareAfterDollar}`);
  assertStrictEqual(
    bareAfterDollar,
    'Total is $5, see <a href="https://api.example.com/items?$filter=a" target="_blank" rel="noopener noreferrer">https://api.example.com/items?$filter=a</a>',
  );

  const linkAfterDollar = renderInlineMd('Compare $5 with [docs](https://example.com/?$filter=a)');
  assert(!linkAfterDollar.includes('rs-math-inline'), `unexpected math span: ${linkAfterDollar}`);
  assertStrictEqual(
    linkAfterDollar,
    'Compare $5 with <a href="https://example.com/?$filter=a" target="_blank" rel="noopener noreferrer">docs</a>',
  );

  const angleAfterDollar = renderInlineMd('Cost $5 and <https://example.com/?$a=1>');
  assert(!angleAfterDollar.includes('rs-math-inline'), `unexpected math span: ${angleAfterDollar}`);
  assertStrictEqual(
    angleAfterDollar,
    'Cost $5 and <a href="https://example.com/?$a=1" target="_blank" rel="noopener noreferrer">https://example.com/?$a=1</a>',
  );

  const codeAfterDollar = renderInlineMd('Cost $5 and `$HOME`');
  assert(!codeAfterDollar.includes('rs-math-inline'), `unexpected math span: ${codeAfterDollar}`);
  assertStrictEqual(codeAfterDollar, 'Cost $5 and <code>$HOME</code>');

  const mixedMath = renderInlineMd(
    'Total is $5, see https://api.example.com/items?$filter=a and $x^2$',
  );
  assert(
    mixedMath.includes(
      '<a href="https://api.example.com/items?$filter=a" target="_blank" rel="noopener noreferrer">https://api.example.com/items?$filter=a</a>',
    ),
    `expected autolink preserved: ${mixedMath}`,
  );
  assert(
    mixedMath.includes('<span class="rs-math-inline">x<sup>2</sup></span>'),
    `expected genuine math preserved: ${mixedMath}`,
  );
});

Deno.test('renderInlineMd and splitBareUrlCandidate stay linear on large pathological inputs', () => {
  const unclosedLinks = renderInlineMd('[a]('.repeat(20000));
  assertStrictEqual(unclosedLinks.length, 80000);

  const unclosedImages = renderInlineMd('![a]('.repeat(20000));
  assertStrictEqual(unclosedImages.length, 100000);

  const nestedUnclosedThenValid = renderInlineMd(`${'[a]('.repeat(5000)}https://example.com)`);
  assert(
    nestedUnclosedThenValid.endsWith(
      '<a href="https://example.com" target="_blank" rel="noopener noreferrer">a</a>',
    ),
    `expected final valid link to match: ${nestedUnclosedThenValid.slice(-120)}`,
  );

  const badBarePrefix = renderInlineMd(`${'https://x,:'.repeat(10000)}https://example.com`);
  assertStrictEqual((badBarePrefix.match(/<a\b/g) ?? []).length, 1);
  assert(
    badBarePrefix.endsWith(
      '<a href="https://example.com" target="_blank" rel="noopener noreferrer">https://example.com</a>',
    ),
    `expected trailing valid bare URL to autolink`,
  );

  const manyParens = `https://example.com/${')'.repeat(50000)}`;
  const split = splitBareUrlCandidate(manyParens);
  assertStrictEqual(split.url, 'https://example.com/');
  assertStrictEqual(split.trailing.length, 50000);
  const renderedParens = renderInlineMd(manyParens);
  assert(
    renderedParens.startsWith(
      '<a href="https://example.com/" target="_blank" rel="noopener noreferrer">https://example.com/</a>',
    ),
  );
});

Deno.test('renderInlineMd stays linear and preserves URLs with $ in alt text, link labels, and emphasis', () => {
  // URLs with $ inside link labels and image alt text must stay verbatim without math mangling.
  const linkLabelUrls = renderInlineMd(
    '[Check https://api.example.com/?$filter=a and https://api.example.com/?$select=b](https://docs.example.com)',
  );
  assertStrictEqual((linkLabelUrls.match(/<a\b/g) ?? []).length, 1);
  assert(!linkLabelUrls.includes('rs-math-inline'), `unexpected math span: ${linkLabelUrls}`);
  assertStrictEqual(
    linkLabelUrls,
    '<a href="https://docs.example.com" target="_blank" rel="noopener noreferrer">Check https://api.example.com/?$filter=a and https://api.example.com/?$select=b</a>',
  );

  const altUrls = renderInlineMd(
    '![See https://api.example.com/?$filter=a and https://api.example.com/?$select=b](https://example.com/a.png)',
  );
  assertStrictEqual(
    altUrls,
    '<img src="https://example.com/a.png" alt="See https://api.example.com/?$filter=a and https://api.example.com/?$select=b" loading="lazy">',
  );

  // Pathological O(N^2) math-scan regression cases (alt text, inLink label, and emphasis-split URLs).
  const altFlood = renderInlineMd(
    `![$a${' https://a.com/?$x'.repeat(5000)}](https://example.com/a.png)`,
  );
  assert(altFlood.startsWith('<img src="https://example.com/a.png" alt="$a '));
  assert(!altFlood.includes('rs-math-inline'));

  const altFloodSpaceDollar = renderInlineMd(
    `![$a${' https://a.com/?$x'.repeat(5000)} $](https://example.com/a.png)`,
  );
  assert(altFloodSpaceDollar.endsWith(' $" loading="lazy">'));

  const linkLabelFlood = renderInlineMd(
    `[$a${' https://a.com/?$x'.repeat(5000)} $](https://example.com)`,
  );
  assertStrictEqual((linkLabelFlood.match(/<a\b/g) ?? []).length, 1);
  assert(!linkLabelFlood.includes('rs-math-inline'));

  const starSplitUrlFlood = renderInlineMd(`${'* https://a.com/?*x$y '.repeat(5000)} $`);
  assert(!starSplitUrlFlood.includes('rs-math-inline'));
  assert(starSplitUrlFlood.includes('<em> <a href="https://a.com/"'));
});

Deno.test('tryRenderStandaloneWorkspaceMedia supports balanced parentheses in standalone and linked media', () => {
  const prevCwd = state.cwd;
  state.cwd = '/var/home/dev/repo';
  try {
    const standalone = tryRenderStandaloneWorkspaceMedia(
      '![Shot](screenshots/demo_(1).png "Demo")',
    );
    assert(standalone !== null && standalone.startsWith('<div class="rs-ws-media-card"'));
    assert(standalone.includes('data-media-path="screenshots%2Fdemo_(1).png"'));

    const linked = tryRenderStandaloneWorkspaceMedia(
      '[![Thumb](screenshots/demo_(1).png)](https://en.wikipedia.org/wiki/Rust_(programming_language))',
    );
    assert(linked !== null && linked.startsWith('<div class="rs-ws-media-card"'));
    assert(linked.includes('data-media-path="screenshots%2Fdemo_(1).png"'));

    const rendered = renderMarkdown('![Shot](screenshots/demo_(1).png)');
    assert(rendered.startsWith('<div class="rs-ws-media-card"'));
    assert(!rendered.startsWith('<p>'));

    assertStrictEqual(
      tryRenderStandaloneWorkspaceMedia('![Broken](screenshots/demo_(1.png)'),
      null,
    );
  } finally {
    state.cwd = prevCwd;
  }
});
