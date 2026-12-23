import { assert } from './assert.ts';
import { dedupeRecentDirectories } from '@rs/dir_browser';
import { buildUsageSessionBodyHtml } from '@rs/usage_parse';

Deno.test('dedupeRecentDirectories canonicalizes Fedora /var/home and macOS /private aliases', () => {
  const deduped = dedupeRecentDirectories([
    '/var/home/brad/source/repos',
    '/home/brad/source/repos/',
    '/var/home/brad/source/repos/redstart',
    '/home/brad/source/repos/redstart',
    '/private/tmp/demo',
    '/tmp/demo/',
  ]);
  assert(
    JSON.stringify(deduped) ===
      JSON.stringify([
        '/var/home/brad/source/repos',
        '/var/home/brad/source/repos/redstart',
        '/private/tmp/demo',
      ]),
  );
});

Deno.test('buildUsageSessionBodyHtml omits redundant Remaining tile when cost is absent', () => {
  const withoutCost = buildUsageSessionBodyHtml(
    {
      used: 140_000,
      hasUsed: true,
      max: 1_000_000,
      inputTokens: 100_000,
      outputTokens: 40_000,
      cachedReadTokens: null,
      cachedWriteTokens: null,
      thoughtTokens: null,
      costAmount: null,
      costCurrency: null,
      rateLimit: null,
    },
    null,
  );
  assert(!withoutCost.includes('>Remaining<'));
  assert(withoutCost.includes('860.0k left') || withoutCost.includes('860k left'));

  const withCost = buildUsageSessionBodyHtml(
    {
      used: 140_000,
      hasUsed: true,
      max: 1_000_000,
      inputTokens: 100_000,
      outputTokens: 40_000,
      cachedReadTokens: null,
      cachedWriteTokens: null,
      thoughtTokens: null,
      costAmount: 0.42,
      costCurrency: 'USD',
      rateLimit: null,
    },
    null,
  );
  assert(withCost.includes('Session Cost'));
  assert(withCost.includes('$0.42'));
});
