import { assert, assertStrictEqual } from './assert.ts';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withAppHooks,
  withBrowserEnv,
} from './test_env.ts';
import {
  createFleetBodyRequestGuard,
  type FleetHtmxEventDetail,
  isSafeFleetJumpUrl,
  readDeepLinkSessionId,
  syncFleetPrefsFromHost,
} from '@rs/fleet';
import { stopPeerUpdatePoll, triggerFleetHostUpdate } from '@rs/fleet_update';
import { areFeatureTipsEnabled, getNudgeState } from '@rs/nudges';
import { prefs } from '@rs/tts';
import {
  buildRemoteJumpUrl,
  createScopedGetRequestGuard,
  initMultiHostScopes,
  type ScopedHtmxEventDetail,
} from '@rs/multi_host_scopes';
import { refreshSchedules } from '@rs/schedules';

Deno.test('isSafeFleetJumpUrl permits https and loopback http while blocking unsafe schemes', () => {
  assert(isSafeFleetJumpUrl('https://gpu-rig.tail123.ts.net:8444/?session=s1'));
  assert(isSafeFleetJumpUrl('http://127.0.0.1:8444/?session=s1'));
  assert(isSafeFleetJumpUrl('http://localhost:8444/'));
  assert(!isSafeFleetJumpUrl('http://192.168.1.50:8444/'));
  assert(!isSafeFleetJumpUrl('javascript:alert(1)'));
  assert(!isSafeFleetJumpUrl('data:text/html,<script>alert(1)</script>'));
  assert(!isSafeFleetJumpUrl(''));
});

Deno.test('readDeepLinkSessionId parses session query param safely', () => {
  assertStrictEqual(readDeepLinkSessionId('?session=abc-123&foo=bar'), 'abc-123');
  assertStrictEqual(readDeepLinkSessionId('?session=%20sess-9%20'), 'sess-9');
  assertStrictEqual(readDeepLinkSessionId('?other=1'), '');
  assertStrictEqual(readDeepLinkSessionId(''), '');
});

Deno.test('createFleetBodyRequestGuard aborts superseded tab requests and blocks stale swaps', () => {
  const guard = createFleetBodyRequestGuard();
  let abortedHealth = 0;
  let abortedSchedules = 0;
  const healthXhr = {
    abort: () => {
      abortedHealth += 1;
    },
  };
  const schedulesXhr = {
    abort: () => {
      abortedSchedules += 1;
    },
  };
  const syncXhr = {
    abort: () => {
      throw new Error('sync feedback must not be aborted');
    },
  };

  // 1. Slow Health request starts.
  guard.onBeforeRequest({ target: { id: 'rs-hosts-list' }, xhr: healthXhr });
  assertStrictEqual(abortedHealth, 0);

  // Unrelated target (#rs-hosts-feedback) does not interfere with #rs-hosts-list.
  guard.onBeforeRequest({ target: { id: 'rs-hosts-feedback' }, xhr: syncXhr });
  assertStrictEqual(abortedHealth, 0);

  // 2. User quickly clicks Switch tab -> Health XHR is aborted.
  guard.onBeforeRequest({ target: { id: 'rs-hosts-list' }, xhr: schedulesXhr });
  assertStrictEqual(abortedHealth, 1);
  assertStrictEqual(abortedSchedules, 0);

  // 3. Even if Health finishes late and enters beforeSwap, it is rejected.
  const staleSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-hosts-list' },
    xhr: healthXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(staleSwap, true);
  assertStrictEqual(staleSwap.shouldSwap, false);

  // 4. Active tab response is permitted while dialog is open.
  const freshSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-hosts-list' },
    xhr: schedulesXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(freshSwap, true);
  assertStrictEqual(freshSwap.shouldSwap, true);

  // 5. Closing the dialog aborts active requests and blocks late swaps.
  guard.cancelAll();
  assertStrictEqual(abortedSchedules, 1);
  const afterCloseSwap: FleetHtmxEventDetail = {
    target: { id: 'rs-hosts-list' },
    xhr: schedulesXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(afterCloseSwap, false);
  assertStrictEqual(afterCloseSwap.shouldSwap, false);
});

Deno.test('buildRemoteJumpUrl preserves origin root, subpath, and existing query params', () => {
  assertStrictEqual(
    buildRemoteJumpUrl('https://gpu.ts.net:8444', 's-1'),
    'https://gpu.ts.net:8444/?session=s-1',
  );
  assertStrictEqual(
    buildRemoteJumpUrl('https://gpu.ts.net:8444/acp/ui/', 's-2'),
    'https://gpu.ts.net:8444/acp/ui?session=s-2',
  );
  assertStrictEqual(
    buildRemoteJumpUrl('https://gpu.ts.net:8444/acp/ui?token=abc#frag', 's 3'),
    'https://gpu.ts.net:8444/acp/ui?token=abc&session=s%203',
  );
});

Deno.test('createScopedGetRequestGuard aborts/drops stale GETs on POST or scope hide without cancelling POSTs', () => {
  const guard = createScopedGetRequestGuard('rs-attention-all-hosts-body');
  let abortedGet = 0;
  let abortedPost = 0;
  const getXhr = {
    abort: () => {
      abortedGet += 1;
    },
  };
  const postXhr = {
    abort: () => {
      abortedPost += 1;
    },
  };

  // 1. Slow GET starts.
  guard.onBeforeRequest({
    target: { id: 'rs-attention-all-hosts-body' },
    xhr: getXhr,
    requestConfig: { verb: 'get' },
  });
  assertStrictEqual(abortedGet, 0);

  // 2. Mutation POST starts -> aborts/invalidates slow GET, does NOT track POST as abortable GET.
  guard.onBeforeRequest({
    target: { id: 'rs-attention-all-hosts-body' },
    xhr: postXhr,
    requestConfig: { verb: 'post' },
  });
  assertStrictEqual(abortedGet, 1);
  assertStrictEqual(abortedPost, 0);

  // 3. Even if the stale GET reaches beforeSwap while scope is active, it is blocked.
  const staleGetSwap: ScopedHtmxEventDetail = {
    target: { id: 'rs-attention-all-hosts-body' },
    xhr: getXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(staleGetSwap, true);
  assertStrictEqual(staleGetSwap.shouldSwap, false);

  // 4. cancelGet() does NOT abort the in-flight POST and POST swap still succeeds.
  guard.cancelGet();
  assertStrictEqual(abortedPost, 0);
  const postSwap: ScopedHtmxEventDetail = {
    target: { id: 'rs-attention-all-hosts-body' },
    xhr: postXhr,
    shouldSwap: true,
  };
  guard.onBeforeSwap(postSwap, false);
  assertStrictEqual(postSwap.shouldSwap, true);
});

Deno.test('multi-host scope toggles and refreshSchedules pass explicit source and cancel stale GETs', async () => {
  const pop = makeMockEl('div', 'rs-attention-popover');
  const attnBar = makeMockEl('div', 'rs-attention-scope-bar');
  const attnLocalBtn = makeMockEl('button');
  attnLocalBtn.dataset.attentionScope = 'local';
  attnLocalBtn.setAttribute('data-attention-scope', 'local');
  const attnAllBtn = makeMockEl('button');
  attnAllBtn.dataset.attentionScope = 'all';
  attnAllBtn.setAttribute('data-attention-scope', 'all');
  attnBar.append(attnLocalBtn, attnAllBtn);
  const attnLocalBody = makeMockEl('div', 'rs-attention-popover-body');
  const attnAllBody = makeMockEl('div', 'rs-attention-all-hosts-body');
  attnAllBody.hidden = true;
  pop.append(attnBar, attnLocalBody, attnAllBody);

  const schedDlg = makeMockEl('dialog', 'rs-schedules-dialog');
  schedDlg.open = true;
  const schedBar = makeMockEl('div', 'rs-sched-scope-bar');
  const schedLocalBtn = makeMockEl('button');
  schedLocalBtn.dataset.schedScope = 'local';
  schedLocalBtn.setAttribute('data-sched-scope', 'local');
  const schedAllBtn = makeMockEl('button');
  schedAllBtn.dataset.schedScope = 'all';
  schedAllBtn.setAttribute('data-sched-scope', 'all');
  schedBar.append(schedLocalBtn, schedAllBtn);
  const schedLocalList = makeMockEl('div', 'rs-schedules-list');
  const schedAllList = makeMockEl('div', 'rs-schedules-all-hosts');
  schedAllList.hidden = true;
  schedDlg.append(schedBar, schedLocalList, schedAllList);

  const doc = makeMockDocument({
    'rs-attention-popover': pop,
    'rs-attention-scope-bar': attnBar,
    'rs-attention-popover-body': attnLocalBody,
    'rs-attention-all-hosts-body': attnAllBody,
    'rs-schedules-dialog': schedDlg,
    'rs-sched-scope-bar': schedBar,
    'rs-schedules-list': schedLocalList,
    'rs-schedules-all-hosts': schedAllList,
  });

  const ajaxCalls: Array<{ method: string; url: string; source?: unknown; target: string }> = [];
  const fakeHtmx = {
    ajax(method: string, url: string, opts: { source?: unknown; target: string; swap: string }) {
      ajaxCalls.push({ method, url, source: opts.source, target: opts.target });
    },
  };

  await withBrowserEnv({ document: doc, htmx: fakeHtmx }, () => {
    resetAllClientState();
    initMultiHostScopes();

    // 1. Switching Attention scope to "All hosts" passes attnAllBtn as explicit source.
    attnBar.dispatchEvent({
      type: 'click',
      target: attnAllBtn,
      stopPropagation: () => {},
    });
    assertStrictEqual(ajaxCalls.length, 1);
    assertStrictEqual(ajaxCalls[0]!.url, '/partials/fleet/inbox');
    assertStrictEqual(ajaxCalls[0]!.source, attnAllBtn);

    let attnGetAborted = 0;
    const attnGetXhr = {
      abort: () => {
        attnGetAborted += 1;
      },
    };
    pop.dispatchEvent({
      type: 'htmx:beforeRequest',
      detail: {
        target: { id: 'rs-attention-all-hosts-body' },
        xhr: attnGetXhr,
        requestConfig: { verb: 'get' },
      },
    });

    // Switching back to "This host" aborts in-flight GET and blocks late swap.
    attnBar.dispatchEvent({
      type: 'click',
      target: attnLocalBtn,
      stopPropagation: () => {},
    });
    assertStrictEqual(attnGetAborted, 1);
    const lateAttnSwap: ScopedHtmxEventDetail = {
      target: { id: 'rs-attention-all-hosts-body' },
      xhr: attnGetXhr,
      shouldSwap: true,
    };
    pop.dispatchEvent({ type: 'htmx:beforeSwap', detail: lateAttnSwap });
    assertStrictEqual(lateAttnSwap.shouldSwap, false);

    // 2. Switching Schedules scope to "All hosts" passes schedAllBtn as explicit source.
    schedBar.dispatchEvent({ type: 'click', target: schedAllBtn });
    assertStrictEqual(ajaxCalls.length, 2);
    assertStrictEqual(ajaxCalls[1]!.url, '/partials/fleet/schedules');
    assertStrictEqual(ajaxCalls[1]!.source, schedAllBtn);

    let schedGetAborted = 0;
    const schedGetXhr = {
      abort: () => {
        schedGetAborted += 1;
      },
    };
    schedDlg.dispatchEvent({
      type: 'htmx:beforeRequest',
      detail: {
        target: { id: 'rs-schedules-all-hosts' },
        xhr: schedGetXhr,
        requestConfig: { verb: 'get' },
      },
    });

    // Closing the Schedules dialog aborts the in-flight GET and suppresses any late swap.
    schedDlg.open = false;
    schedDlg.dispatchEvent({ type: 'close' });
    assertStrictEqual(schedGetAborted, 1);
    const lateSchedSwap: ScopedHtmxEventDetail = {
      target: { id: 'rs-schedules-all-hosts' },
      xhr: schedGetXhr,
      shouldSwap: true,
    };
    schedDlg.dispatchEvent({ type: 'htmx:beforeSwap', detail: lateSchedSwap });
    assertStrictEqual(lateSchedSwap.shouldSwap, false);

    // 3. Local refreshSchedules() also passes #rs-schedules-list as explicit source.
    refreshSchedules();
    assertStrictEqual(ajaxCalls.length, 3);
    assertStrictEqual(ajaxCalls[2]!.url, '/partials/schedules');
    assertStrictEqual(ajaxCalls[2]!.source, schedLocalList);
  });
});

Deno.test('syncFleetPrefsFromHost writes rs_pref_* keys, supports empty tts_voice reset, and calls applyPrefsUI', async () => {
  resetAllClientState();
  const storageMap = new Map<string, string>([
    ['rs_pref_tts_voice', 'Google US English'],
  ]);
  const storage = {
    getItem: (k: string) => storageMap.get(k) ?? null,
    setItem: (k: string, v: string) => {
      storageMap.set(k, v);
    },
    removeItem: (k: string) => {
      storageMap.delete(k);
    },
  };
  let appliedTheme = '';
  let applyPrefsUiCalls = 0;

  await withBrowserEnv({ document: makeMockDocument(), localStorage: storage }, async () => {
    await withAppHooks({
      applyPrefsUI: () => {
        applyPrefsUiCalls += 1;
      },
    }, async () => {
      await withApiClient({
        get: <T>() =>
          Promise.resolve({
            prefs: {
              theme: 'dark',
              busy_send_mode: 'interrupt',
              enter_to_send: 'false',
              browser_notifications: 'false',
              voice_replies: 'true',
              concise_mode: 'true',
              ptt_auto_send: 'false',
              ptt_raw_audio: 'true',
              tts_voice: '',
              tts_rate: '1.25',
              tips_enabled: 'false',
              tip_host_switcher: 'used',
            },
          } as T),
      }, async () => {
        prefs.ttsVoice = 'Google US English';
        await syncFleetPrefsFromHost((theme) => {
          appliedTheme = theme;
        });
      });
    });

    assertStrictEqual(appliedTheme, 'dark');
    assertStrictEqual(applyPrefsUiCalls, 1);
    assertStrictEqual(prefs.busySendMode, 'interrupt');
    assertStrictEqual(prefs.enterToSend, false);
    assertStrictEqual(prefs.browserNotifications, false);
    assertStrictEqual(prefs.voiceReplies, true);
    assertStrictEqual(prefs.conciseMode, true);
    assertStrictEqual(prefs.pttAutoSend, false);
    assertStrictEqual(prefs.pttRawAudio, true);
    assertStrictEqual(prefs.ttsVoice, '');
    assertStrictEqual(prefs.ttsRate, 1.25);

    assertStrictEqual(storageMap.get('rs_theme_pref'), 'dark');
    assertStrictEqual(storageMap.get('rs_pref_busy_send_mode'), 'interrupt');
    assertStrictEqual(storageMap.get('rs_pref_enter_to_send'), '0');
    assertStrictEqual(storageMap.get('rs_pref_browser_notifications'), '0');
    assertStrictEqual(storageMap.get('rs_pref_voice_replies'), '1');
    assertStrictEqual(storageMap.get('rs_pref_concise_mode'), '1');
    assertStrictEqual(storageMap.get('rs_pref_ptt_auto_send'), '0');
    assertStrictEqual(storageMap.get('rs_pref_ptt_raw_audio'), '1');
    assertStrictEqual(storageMap.get('rs_pref_tts_voice'), '');
    assertStrictEqual(storageMap.get('rs_pref_tts_rate'), '1.25');
    assertStrictEqual(storageMap.has('rs_enter_to_send'), false);
    assertStrictEqual(storageMap.has('rs_voice_replies'), false);
    assertStrictEqual(areFeatureTipsEnabled(), false);
    assertStrictEqual(getNudgeState('host_switcher'), 'used');
  });
});

Deno.test('syncFleetPrefsFromHost ignores invalid theme values instead of persisting them', async () => {
  resetAllClientState();
  const storageMap = new Map<string, string>([['rs_theme_pref', 'light']]);
  const storage = {
    getItem: (k: string) => storageMap.get(k) ?? null,
    setItem: (k: string, v: string) => {
      storageMap.set(k, v);
    },
    removeItem: (k: string) => {
      storageMap.delete(k);
    },
  };
  let themeCalls = 0;

  await withBrowserEnv({ document: makeMockDocument(), localStorage: storage }, async () => {
    await withAppHooks({ applyPrefsUI: () => {} }, async () => {
      await withApiClient({
        get: <T>() => Promise.resolve({ prefs: { theme: 'bogus' } } as T),
      }, async () => {
        await syncFleetPrefsFromHost(() => {
          themeCalls += 1;
        });
      });
    });

    assertStrictEqual(themeCalls, 0);
    assertStrictEqual(storageMap.get('rs_theme_pref'), 'light');
  });
});

Deno.test('triggerFleetHostUpdate polls peer /api/fleet/health until restart finishes and refreshes hosts', async () => {
  resetAllClientState();
  const timers: Array<() => void> = [];
  const statuses: string[] = [];
  let refreshCalls = 0;
  let healthPolls = 0;
  try {
    await withBrowserEnv({
      document: makeMockDocument(),
      setTimeout: ((fn: () => void) => {
        timers.push(fn);
        return timers.length;
      }) as unknown as typeof setTimeout,
      clearTimeout: (() => {}) as unknown as typeof clearTimeout,
    }, async () => {
      await withApiClient({
        post: <T>() =>
          Promise.resolve({
            ok: true,
            results: [{
              host_id: 'h-mac',
              host_name: 'mac',
              ok: true,
              status: 'updating',
              detail: 'restarting',
            }],
          } as T),
        get: <T>() => {
          healthPolls += 1;
          const online = healthPolls >= 2;
          return Promise.resolve({
            hosts: [{
              host_id: 'h-mac',
              host_name: 'mac',
              online,
              server_version: online ? '0.5.3' : '0.5.2',
              update_available: !online,
            }],
          } as T);
        },
      }, async () => {
        await triggerFleetHostUpdate({
          hostId: 'h-mac',
          hostName: 'mac',
          isSelfSingle: false,
          includeSelf: false,
          fromVersion: '0.5.2',
          targetVersion: '0.5.3',
          onStatus: (m) => statuses.push(m),
          onRefreshHosts: () => {
            refreshCalls += 1;
          },
        });
        assertStrictEqual(timers.length, 1);
        timers.shift()?.();
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(healthPolls, 1);
        assertStrictEqual(refreshCalls, 0);
        timers.shift()?.();
        await Promise.resolve();
        await Promise.resolve();
        assertStrictEqual(healthPolls, 2);
        assertStrictEqual(refreshCalls, 1);
        assert(statuses[statuses.length - 1]?.includes('back online'));
      });
    });
  } finally {
    stopPeerUpdatePoll();
  }
});
