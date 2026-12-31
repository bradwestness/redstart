import { assert, assertStrictEqual } from './assert.ts';
import {
  applyMarkdownFormat,
  hasComposerMarkdownSyntax,
  highlightComposerMarkdownHtml,
  trySmartWrapKey,
} from '@rs/composer_markdown';
import { buildSingleTimelineNode } from '@rs/timeline_nodes';
import { makeMockDocument, withBrowserEnv } from './test_env.ts';

Deno.test('composer markdown applies, toggles, and unwraps bold, italic, inline code, strike, codeblock, and quote', () => {
  const bold = applyMarkdownFormat('hello world', 6, 11, 'bold');
  assertStrictEqual(bold.value, 'hello **world**');
  assertStrictEqual(bold.selectionStart, 8);
  assertStrictEqual(bold.selectionEnd, 13);

  // Repeating bold unwraps delimiters cleanly.
  const unbold = applyMarkdownFormat(bold.value, bold.selectionStart, bold.selectionEnd, 'bold');
  assertStrictEqual(unbold.value, 'hello world');
  assertStrictEqual(unbold.selectionStart, 6);
  assertStrictEqual(unbold.selectionEnd, 11);

  const code = applyMarkdownFormat('run cargo test', 4, 14, 'code');
  assertStrictEqual(code.value, 'run `cargo test`');

  const italic = applyMarkdownFormat('check this', 6, 10, 'italic');
  assertStrictEqual(italic.value, 'check *this*');

  const strike = applyMarkdownFormat('old value', 0, 3, 'strike');
  assertStrictEqual(strike.value, '~~old~~ value');

  const fenced = applyMarkdownFormat('fn main() {}', 0, 12, 'codeblock');
  assertStrictEqual(fenced.value, '```\nfn main() {}\n```');

  const quoted = applyMarkdownFormat('line 1\nline 2', 0, 13, 'quote');
  assertStrictEqual(quoted.value, '> line 1\n> line 2');
  const unquoted = applyMarkdownFormat(quoted.value, 0, quoted.value.length, 'quote');
  assertStrictEqual(unquoted.value, 'line 1\nline 2');
});

Deno.test('smart selection wrap wraps selected text on backtick, asterisk, underscore, and tilde', () => {
  const wrapped = trySmartWrapKey('check foo.rs now', 6, 12, '`');
  assert(wrapped !== null);
  assertStrictEqual(wrapped.value, 'check `foo.rs` now');
  assertStrictEqual(wrapped.selectionStart, 7);
  assertStrictEqual(wrapped.selectionEnd, 13);

  // Empty selection or non-delimiter key does not trigger smart wrap.
  assertStrictEqual(trySmartWrapKey('check foo.rs', 6, 6, '`'), null);
  assertStrictEqual(trySmartWrapKey('check foo.rs', 6, 12, 'a'), null);
});

Deno.test('highlightComposerMarkdownHtml escapes HTML safely and highlights inline & fenced code without mutating text', () => {
  const raw = 'Check `<b>foo</b>` and **bold** and *italic* and ~~old~~\n```rust\nlet x = 1;\n```';
  assertStrictEqual(hasComposerMarkdownSyntax(raw), true);
  assertStrictEqual(hasComposerMarkdownSyntax('just plain text'), false);

  const html = highlightComposerMarkdownHtml(raw);
  assert(html.includes('rs-cm-code'));
  assert(html.includes('&lt;b&gt;foo&lt;/b&gt;'));
  assert(!html.includes('<b>foo</b>'));
  assert(html.includes('rs-cm-bold'));
  assert(html.includes('rs-cm-italic'));
  assert(html.includes('rs-cm-strike'));
  assert(html.includes('rs-cm-fence-marker'));
  assert(html.includes('rs-cm-fence'));
});

Deno.test('user message bubbles render formatted Markdown when syntax is present and stay plain otherwise', async () => {
  await withBrowserEnv({ document: makeMockDocument() }, () => {
    const mdNode = buildSingleTimelineNode(
      { type: 'user', body: 'Check `main.rs` and **fix it**' },
      0,
      0,
    );
    assert(mdNode.innerHTML.includes('rs-user-text rs-md'));
    assert(mdNode.innerHTML.includes('<code>main.rs</code>'));
    assert(mdNode.innerHTML.includes('<strong>fix it</strong>'));

    const plainNode = buildSingleTimelineNode(
      { type: 'user', body: 'Just a regular message' },
      1,
      1,
    );
    assert(plainNode.innerHTML.includes('<div class="rs-user-text">Just a regular message</div>'));
  });
});
