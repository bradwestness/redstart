import { assert, assertDeepEqual, assertStrictEqual } from './assert.ts';
import { decodePtyFrame, encodePtyFrame, type PtyProgramStatus } from '@rs/pty_crypto';
import {
  buildPtyClientHello,
  dispatchPtyPhoneBridgeAction,
  parsePtyServerHandshake,
  PtyReconnectController,
} from '@rs/pty_reconnect';
import {
  anyPtyTabNeedsAttention,
  applyProgramStatusToTabs,
  formatProgramStatusMeta,
  PtyTabsStore,
  type PtyTabStripCallbacks,
  type PtyTabSummary,
  sanitizePtyLabel,
} from '@rs/pty_tabs';

interface GoldenFixture {
  program_status_frames: Array<{
    status: PtyProgramStatus | null;
    detail: string | null;
    wire_hex: string;
  }>;
  label_cases: Array<{
    raw: string;
    expected: string | null;
  }>;
}

function bytesToHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

Deno.test('pty_status_golden.json frame wire bytes and label sanitization match Rust byte-for-byte', async () => {
  const fixtureUrl = new URL(
    '../../../../redstart-protocol/tests/fixtures/pty_status_golden.json',
    import.meta.url,
  );
  const fixture = JSON.parse(await Deno.readTextFile(fixtureUrl)) as GoldenFixture;

  for (const frameCase of fixture.program_status_frames) {
    const encoded = encodePtyFrame({
      kind: 'program_status',
      status: frameCase.status,
      detail: frameCase.detail,
    });
    assertStrictEqual(bytesToHex(encoded), frameCase.wire_hex);
    const decoded = decodePtyFrame(hexToBytes(frameCase.wire_hex));
    assertDeepEqual(decoded, {
      kind: 'program_status',
      status: frameCase.status,
      detail: frameCase.detail,
    });
  }

  for (const labelCase of fixture.label_cases) {
    assertStrictEqual(sanitizePtyLabel(labelCase.raw), labelCase.expected);
  }
});

Deno.test('handshake helpers preserve tab label, persistent flag, and session_id', () => {
  const fakeKp = {
    privateKey: {} as CryptoKey,
    pubSec1: new Uint8Array(65),
    salt: new Uint8Array(32),
    pubKeyB64: 'AAA',
    saltB64: 'BBB',
  };
  const hello = buildPtyClientHello(fakeKp, 100, 30, '/work', null, {
    label: 'Build',
    persistent: true,
  });
  assertStrictEqual(hello.label, 'Build');
  assertStrictEqual(hello.persistent, true);

  const parsed = parsePtyServerHandshake(JSON.stringify({
    type: 'server_hello',
    v: 1,
    pub_key: 'PUB',
    salt: 'SALT',
    shell: 'zsh',
    cwd: '/work',
    fingerprint: 'AA11-BB22',
    session_id: 'pty-42',
    label: 'Build',
    persistent: true,
  }));
  assertStrictEqual(parsed.kind, 'server_hello');
  if (parsed.kind === 'server_hello') {
    assertStrictEqual(parsed.hello.session_id, 'pty-42');
    assertStrictEqual(parsed.hello.label, 'Build');
    assertStrictEqual(parsed.hello.persistent, true);
  }
});

Deno.test('program status attention badges and pty_tabs_changed phone bridge routing', () => {
  const tabs: PtyTabSummary[] = [
    {
      session_id: 'tab-1',
      label: 'Server',
      shell: 'bash',
      cwd: '/repo',
      attached: true,
      persistent: true,
      program_status: 'working',
      status_detail: 'cargo test',
      created_at_ms: 1000,
      last_activity_ms: 2000,
    },
  ];
  assertStrictEqual(anyPtyTabNeedsAttention(tabs), false);

  const updated = applyProgramStatusToTabs(tabs, 'tab-1', 'needs_input', 'Approve sudo');
  assertStrictEqual(anyPtyTabNeedsAttention(updated), true);

  const meta = formatProgramStatusMeta('needs_input', 'Approve sudo');
  assert(meta !== null, 'expected badge metadata');
  assertStrictEqual(meta.icon, 'alertTriangle');
  assertStrictEqual(meta.label, 'Needs input · Approve sudo');

  let toasted = 0;
  let openedSessionId: string | undefined;
  let tabsChangedFired = false;
  const handled = dispatchPtyPhoneBridgeAction(
    {
      action: 'pty_tabs_changed',
      session_id: 'tab-1',
      label: 'Server',
      status: 'needs_input',
      detail: 'Approve sudo',
      needs_attention: true,
    },
    (toast) => {
      toasted += 1;
      toast.onAction();
    },
    (opts) => {
      openedSessionId = opts.sessionId;
    },
    () => {
      tabsChangedFired = true;
    },
  );
  assertStrictEqual(handled, true);
  assertStrictEqual(tabsChangedFired, true);
  assertStrictEqual(toasted, 1);
  assertStrictEqual(openedSessionId, 'tab-1');
});

function sampleTab(id: string, label: string): PtyTabSummary {
  return {
    session_id: id,
    label,
    shell: 'zsh',
    cwd: '/repo',
    attached: true,
    persistent: true,
    created_at_ms: 1000,
    last_activity_ms: 2000,
  };
}

const noopTabCallbacks: PtyTabStripCallbacks = {
  onSelect: () => {},
  onNewTab: () => {},
  onRename: () => {},
  onClose: () => {},
};

Deno.test('PtyTabsStore.closeAndSelectNext deletes closing tab before refresh and honors epoch', async () => {
  const calls: string[] = [];
  const origFetch = globalThis.fetch;
  try {
    globalThis.fetch = ((input: string | URL | Request, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      const method = init?.method ?? 'GET';
      calls.push(`${method} ${url}`);
      if (method === 'DELETE') {
        return Promise.resolve(
          new Response(JSON.stringify({ ok: true, removed: true }), { status: 200 }),
        );
      }
      // Simulate server momentarily still returning closing tab A alongside tab B.
      return Promise.resolve(
        new Response(
          JSON.stringify({ tabs: [sampleTab('tabA', 'A'), sampleTab('tabB', 'B')] }),
          { status: 200 },
        ),
      );
    }) as typeof fetch;

    const store = new PtyTabsStore();
    const selected: string[] = [];
    let allClosed = 0;
    await store.closeAndSelectNext(
      'tabA',
      noopTabCallbacks,
      () => true,
      (sid) => selected.push(sid),
      () => {
        allClosed += 1;
      },
    );
    assert(calls[0]?.startsWith('DELETE ') && calls[0].endsWith('/api/pty/tabs/tabA'));
    assert(calls[1]?.startsWith('GET ') && calls[1].endsWith('/api/pty/tabs'));
    assertDeepEqual(selected, ['tabB']);
    assertStrictEqual(allClosed, 0);

    // If epoch becomes stale mid-close, neither onSelectNext nor onAllClosed fires.
    let current = true;
    globalThis.fetch = ((_input: string | URL | Request, init?: RequestInit) => {
      if ((init?.method ?? 'GET') === 'DELETE') {
        current = false;
        return Promise.resolve(
          new Response(JSON.stringify({ ok: true, removed: true }), { status: 200 }),
        );
      }
      return Promise.resolve(new Response(JSON.stringify({ tabs: [] }), { status: 200 }));
    }) as typeof fetch;

    await store.closeAndSelectNext(
      'tabB',
      noopTabCallbacks,
      () => current,
      (sid) => selected.push(sid),
      () => {
        allClosed += 1;
      },
    );
    assertDeepEqual(selected, ['tabB']);
    assertStrictEqual(allClosed, 0);
  } finally {
    globalThis.fetch = origFetch;
  }
});

Deno.test('PtyTabsStore.attachExistingTab and openFirstOrCreate abort cleanly when superseded', async () => {
  const origFetch = globalThis.fetch;
  try {
    let epoch = 1;
    let attachCalls = 0;
    let createCalls = 0;

    globalThis.fetch = ((input: string | URL | Request) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith('/handoff')) {
        // Supersede while handoff HTTP request is in flight.
        epoch = 2;
        return Promise.resolve(
          new Response(
            JSON.stringify({ session_id: 'tabB', resume_token: 'tokB', expires_in_secs: 30 }),
            { status: 200 },
          ),
        );
      }
      return Promise.resolve(
        new Response(JSON.stringify({ tabs: [sampleTab('tabB', 'B')] }), { status: 200 }),
      );
    }) as typeof fetch;

    const store = new PtyTabsStore();
    const myEpoch = 1;
    const res = await store.attachExistingTab(
      'tabB',
      () => {
        attachCalls += 1;
        return Promise.resolve();
      },
      () => myEpoch === epoch,
    );
    assertStrictEqual(res, 'stale');
    assertStrictEqual(attachCalls, 0);

    epoch = 3;
    const openEpoch = 3;
    await store.openFirstOrCreate(
      noopTabCallbacks,
      () => {
        attachCalls += 1;
        return Promise.resolve();
      },
      () => {
        createCalls += 1;
        return Promise.resolve();
      },
      () => openEpoch === epoch,
    );
    assertStrictEqual(attachCalls, 0);
    assertStrictEqual(createCalls, 0);
  } finally {
    globalThis.fetch = origFetch;
  }
});

Deno.test('PtyReconnectController cancels armed backoff timer when switching session credentials', async () => {
  const ctrl = new PtyReconnectController(() => 1_000);
  ctrl.setCredentials('tabA', 'tokA');
  let fired = 0;
  ctrl.scheduleNext(
    () => {
      fired += 1;
    },
    () => {},
  );
  assert(ctrl.isReconnecting());
  // Switching to Tab B credentials cancels Tab A's armed backoff timer.
  ctrl.setCredentials('tabB', 'tokB');
  assertStrictEqual(ctrl.isReconnecting(), false);
  assertStrictEqual(ctrl.triggerImmediate(), false);
  assertStrictEqual(fired, 0);
  // Also test cancelPendingTimer directly without wiping credentials.
  ctrl.scheduleNext(
    () => {
      fired += 1;
    },
    () => {},
  );
  ctrl.cancelPendingTimer();
  assertStrictEqual(ctrl.triggerImmediate(), false);
  ctrl.clearCredentials();
  await Promise.resolve();
});

Deno.test('PtyTabsStore.refresh awaits superseding refresh instead of returning stale tabs', async () => {
  const origFetch = globalThis.fetch;
  try {
    const resolvers: Array<(resp: Response) => void> = [];
    globalThis.fetch = (() =>
      new Promise<Response>((resolve) => {
        resolvers.push(resolve);
      })) as typeof fetch;

    const store = new PtyTabsStore();
    // Initial cached list is empty; start openFirstOrCreate() (seq=1) and trigger a concurrent
    // pty_tabs_changed refresh (seq=2) while seq=1 is in flight.
    const attached: string[] = [];
    let created = 0;
    const openPromise = store.openFirstOrCreate(
      noopTabCallbacks,
      (sid) => {
        attached.push(sid);
        return Promise.resolve();
      },
      () => {
        created += 1;
        return Promise.resolve();
      },
    );
    const wsRefreshPromise = store.refresh(noopTabCallbacks);
    assertStrictEqual(resolvers.length, 2);

    // seq=1 resolves first with stale response; it must await seq=2 rather than returning [].
    resolvers[0]!(new Response(JSON.stringify({ tabs: [] }), { status: 200 }));
    await Promise.resolve();
    resolvers[1]!(
      new Response(JSON.stringify({ tabs: [sampleTab('existing-tab', 'Host Tab')] }), {
        status: 200,
      }),
    );

    const wsTabs = await wsRefreshPromise;
    assertDeepEqual(wsTabs.map((t) => t.session_id), ['existing-tab']);

    // Wait for handoff fetch triggered by openFirstOrCreate to attach to existing-tab.
    while (resolvers.length < 3) {
      await Promise.resolve();
    }
    resolvers[2]!(
      new Response(
        JSON.stringify({ session_id: 'existing-tab', resume_token: 'tok-1', expires_in_secs: 30 }),
        { status: 200 },
      ),
    );
    await openPromise;
    assertDeepEqual(attached, ['existing-tab']);
    assertStrictEqual(created, 0);

    // Also verify closeAndSelectNext receives the superseding refresh's remaining tab.
    const closeResolvers: Array<(resp: Response) => void> = [];
    let deleteCount = 0;
    globalThis.fetch = ((_input: string | URL | Request, init?: RequestInit) => {
      if ((init?.method ?? 'GET') === 'DELETE') {
        deleteCount += 1;
        return Promise.resolve(
          new Response(JSON.stringify({ ok: true, removed: true }), { status: 200 }),
        );
      }
      return new Promise<Response>((resolve) => {
        closeResolvers.push(resolve);
      });
    }) as typeof fetch;

    const store2 = new PtyTabsStore();
    const selected: string[] = [];
    let allClosed = 0;
    const closePromise = store2.closeAndSelectNext(
      'tabA',
      noopTabCallbacks,
      () => true,
      (sid) => selected.push(sid),
      () => {
        allClosed += 1;
      },
    );
    while (closeResolvers.length < 1) {
      await Promise.resolve();
    }
    const concurrentRefresh = store2.refresh(noopTabCallbacks);
    assertStrictEqual(deleteCount, 1);
    assertStrictEqual(closeResolvers.length, 2);

    // Resolve first GET before second GET; closeAndSelectNext must wait for second GET ([tabB]).
    closeResolvers[0]!(new Response(JSON.stringify({ tabs: [] }), { status: 200 }));
    await Promise.resolve();
    closeResolvers[1]!(
      new Response(JSON.stringify({ tabs: [sampleTab('tabB', 'B')] }), { status: 200 }),
    );
    await Promise.all([closePromise, concurrentRefresh]);
    assertDeepEqual(selected, ['tabB']);
    assertStrictEqual(allClosed, 0);
  } finally {
    globalThis.fetch = origFetch;
  }
});
