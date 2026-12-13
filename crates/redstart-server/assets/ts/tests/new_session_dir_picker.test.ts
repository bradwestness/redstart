import {
  bindNewSessionDirControls,
  extractResponseDirHostId,
  getActiveDirHostId,
  openNewSessionDialog,
  resetDirBrowserForTest,
} from '@rs/dir_browser';
import {
  getSelectedLaunchHostId,
  isSelectedLaunchHostOnline,
  prepareSmartLaunchOnOpen,
  resetSmartLaunchForTest,
  resolveHostCwdSwitch,
} from '@rs/smart_launch';
import { state } from '@rs/state';
import {
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withApiClient,
  withBrowserEnv,
} from './test_env.ts';

function assertEq<T>(actual: T, expected: T, msg = ''): void {
  if (actual !== expected) {
    throw new Error(
      `${msg ? `${msg}: ` : ''}expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`,
    );
  }
}

function dispatchDirSwap(
  doc: ReturnType<typeof makeMockDocument>,
  hostId: string,
  path: string,
  xhr?: { id: number },
): boolean {
  const detail: {
    target: { id: string };
    serverResponse: string;
    shouldSwap: boolean;
    xhr?: { id: number };
  } = {
    target: { id: 'rs-dir-list' },
    serverResponse: `<span id="rs-dir-current" data-host-id="${hostId}">${path}</span>`,
    shouldSwap: true,
    ...(xhr ? { xhr } : {}),
  };
  doc.body.dispatchEvent({ type: 'htmx:beforeSwap', detail });
  return detail.shouldSwap;
}

function buildNewSessionTestDom() {
  const shell = makeMockEl('div', 'rs-shell');
  shell.dataset.defaultCwd = '/var/home/brad/repos';
  const dlg = makeMockEl('dialog', 'rs-new-session-dialog');
  (dlg as unknown as { showModal: () => void }).showModal = () => {};
  const form = makeMockEl('form', 'rs-new-session-form');
  const submitBtn = makeMockEl('button', 'rs-submit');
  submitBtn.setAttribute('type', 'submit');
  form.appendChild(submitBtn);
  const els = {
    'rs-shell': shell,
    'rs-new-session-dialog': dlg,
    'rs-new-session-form': form,
    'rs-new-cwd-input': makeMockEl('input', 'rs-new-cwd-input'),
    'rs-dir-browser': makeMockEl('div', 'rs-dir-browser'),
    'rs-dir-current': makeMockEl('span', 'rs-dir-current'),
    'rs-dir-list': makeMockEl('div', 'rs-dir-list'),
    'rs-dir-up-btn': makeMockEl('button', 'rs-dir-up-btn'),
    'rs-dir-home-btn': makeMockEl('button', 'rs-dir-home-btn'),
    'rs-recent-cwds-wrap': makeMockEl('div', 'rs-recent-cwds-wrap'),
    'rs-recent-cwds': makeMockEl('div', 'rs-recent-cwds'),
    'rs-smart-repos-wrap': makeMockEl('div', 'rs-smart-repos-wrap'),
    'rs-smart-repos': makeMockEl('div', 'rs-smart-repos'),
    'rs-smart-agents-wrap': makeMockEl('div', 'rs-smart-agents-wrap'),
    'rs-smart-agents': makeMockEl('div', 'rs-smart-agents'),
    'rs-smart-hosts-wrap': makeMockEl('div', 'rs-smart-hosts-wrap'),
    'rs-smart-hosts': makeMockEl('div', 'rs-smart-hosts'),
  };
  return {
    doc: makeMockDocument(els),
    cwdInp: els['rs-new-cwd-input'],
    browser: els['rs-dir-browser'],
    dirCurrent: els['rs-dir-current'],
    dirList: els['rs-dir-list'],
    upBtn: els['rs-dir-up-btn'],
    homeBtn: els['rs-dir-home-btn'],
    recentWrap: els['rs-recent-cwds-wrap'],
    hostsEl: els['rs-smart-hosts'],
  };
}

function makeFleetPayload() {
  return {
    self_host_id: 'linux-box',
    self_host_name: 'linux-box',
    has_multiple_hosts: true,
    hosts: [
      {
        host_id: 'linux-box',
        host_name: 'linux-box',
        is_self: true,
        online: true,
        can_wake: false,
        web_url: 'https://linux.ts.net',
        ws_url: 'wss://linux.ts.net/ws',
        default_cwd: '/var/home/brad/repos',
        agents: [{ id: 'omp', name: 'omp', running: true, is_default: true }],
      },
      {
        host_id: 'mac-studio',
        host_name: 'mac-studio',
        is_self: false,
        online: true,
        can_wake: false,
        web_url: 'https://mac.ts.net',
        ws_url: 'wss://mac.ts.net/ws',
        default_cwd: '/Users/brad/code',
        agents: [{ id: 'claude', name: 'Claude', running: true, is_default: true }],
      },
      {
        host_id: 'gpu-box',
        host_name: 'gpu-box',
        is_self: false,
        online: false,
        can_wake: true,
        web_url: 'https://gpu.ts.net',
        ws_url: 'wss://gpu.ts.net/ws',
        default_cwd: '/home/brad/ml',
        agents: [],
      },
    ],
    repos: [
      {
        key: 'git:github.com/brad/redstart',
        name: 'redstart',
        recommended_host_id: 'linux-box',
        locations: [
          {
            host_id: 'linux-box',
            host_name: 'linux-box',
            is_self: true,
            path: '/var/home/brad/repos/redstart',
            online: true,
            can_wake: false,
            score: 160,
            agents: ['omp'],
          },
          {
            host_id: 'mac-studio',
            host_name: 'mac-studio',
            is_self: false,
            path: '/Users/brad/code/redstart',
            online: true,
            can_wake: false,
            score: 150,
            agents: ['claude'],
          },
        ],
      },
    ],
  };
}

Deno.test('new session directory picker & Tab autocomplete work across self, online remote, and offline remote hosts', async () => {
  resetAllClientState();
  resetDirBrowserForTest();
  resetSmartLaunchForTest();

  state.cwd = '/var/home/brad/repos/redstart';
  state.sessions = [{ sessionId: 's1', cwd: '/var/home/brad/repos/redstart' }];

  const { doc, cwdInp, browser, dirList, upBtn, homeBtn, recentWrap, hostsEl } =
    buildNewSessionTestDom();

  const ajaxUrls: string[] = [];
  const abortedTargets: unknown[] = [];
  const mockHtmx = {
    ajax: (_method: string, url: string) => {
      ajaxUrls.push(url);
    },
    trigger: (elt: unknown, name: string) => {
      if (name === 'htmx:abort') abortedTargets.push(elt);
      return true;
    },
  };

  const payload = makeFleetPayload();
  const origHtmx = (globalThis as { htmx?: unknown }).htmx;
  (globalThis as { htmx?: unknown }).htmx = mockHtmx;
  try {
    await withBrowserEnv({ document: doc }, async () => {
      await withApiClient({
        get: <T>() => Promise.resolve(payload as T),
      }, async () => {
        bindNewSessionDirControls(getSelectedLaunchHostId, isSelectedLaunchHostOnline);
        doc.body.addEventListener('rs:new-session-open', () => prepareSmartLaunchOnOpen());

        // 1. Open dialog -> starts on self host with visible dir browser + recent chips.
        openNewSessionDialog();
        await Promise.resolve();
        await Promise.resolve();
        assertEq(browser.hidden, false, 'dir browser must stay visible on self host');
        assertEq(recentWrap.hidden, false, 'recent dirs visible on self host');
        assertEq(
          ajaxUrls[0],
          '/partials/dirs?cwd=%2Fvar%2Fhome%2Fbrad%2Frepos%2Fredstart&path=%2Fvar%2Fhome%2Fbrad%2Frepos%2Fredstart',
        );

        // 2. Click online remote host chip ("mac-studio") -> keeps dir browser visible and fetches remote dirs.
        const macChip = hostsEl.children[1];
        if (!macChip?.onclick) throw new Error('expected mac-studio host chip');
        macChip.onclick(new Event('click') as unknown as MouseEvent);
        assertEq(browser.hidden, false, 'dir browser must remain visible on online remote host');
        assertEq(cwdInp.value, '/Users/brad/code');
        assertEq(getSelectedLaunchHostId(), 'mac-studio');
        assertEq(getActiveDirHostId(), 'mac-studio');
        assertEq(
          ajaxUrls[ajaxUrls.length - 1],
          '/partials/dirs?host_id=mac-studio&path=%2FUsers%2Fbrad%2Fcode',
        );
        assertEq(homeBtn.disabled, false, 'home button enabled on online remote host');
        assertEq(recentWrap.hidden, false, 'remote known paths visible');

        // 3. Stale response from self host is blocked by htmx:beforeSwap while mac-studio is active.
        assertEq(
          dispatchDirSwap(doc, '', '/var/home/brad'),
          false,
          'stale self-host swap must be dropped',
        );

        // 4. Matching response from mac-studio is accepted, and Tab autocompletes on mac-studio.
        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad/code'),
          true,
          'matching remote swap must proceed',
        );

        state.dirListing = {
          current_dir: '/Users/brad/code',
          parent_dir: '/Users/brad',
          entries: [{ path: '/Users/brad/code/redstart' }],
        };
        let prevented = false;
        cwdInp.dispatchEvent({
          type: 'keydown',
          key: 'Tab',
          preventDefault: () => {
            prevented = true;
          },
        });
        assertEq(prevented, true, 'Tab should prevent default focus move');
        assertEq(cwdInp.value, '/Users/brad/code/redstart');
        assertEq(
          ajaxUrls[ajaxUrls.length - 1],
          '/partials/dirs?host_id=mac-studio&path=%2FUsers%2Fbrad%2Fcode%2Fredstart',
        );

        // 5. Clicking '~' queries remote host's home directory.
        homeBtn.dispatchEvent({ type: 'click' });
        assertEq(cwdInp.value, '~');
        assertEq(ajaxUrls[ajaxUrls.length - 1], '/partials/dirs?host_id=mac-studio&path=~');

        // 6. Selecting offline host shows offline notice, clears dirListing, and disables home/up buttons.
        const gpuChip = hostsEl.children[2];
        if (!gpuChip?.onclick) throw new Error('expected gpu-box host chip');
        gpuChip.onclick(new Event('click') as unknown as MouseEvent);
        assertEq(browser.hidden, false, 'dir browser stays visible with offline notice');
        assertEq(state.dirListing, null, 'stale dirListing cleared when host is offline');
        assertEq(homeBtn.disabled, true, 'home button disabled when host is offline');
        assertEq(upBtn.disabled, true, 'up button disabled when host is offline');
        if (!dirList.innerHTML.includes('gpu-box is offline')) {
          throw new Error(`expected offline notice, got: ${dirList.innerHTML}`);
        }

        // 7. Switching back to self host restores local cwd, unhides recent chips, and queries self.
        const selfChip = hostsEl.children[0];
        if (!selfChip?.onclick) throw new Error('expected self host chip');
        selfChip.onclick(new Event('click') as unknown as MouseEvent);
        assertEq(cwdInp.value, '/var/home/brad/repos/redstart');
        assertEq(recentWrap.hidden, false, 'recent dirs must unhide when returning to self');
        assertEq(homeBtn.disabled, false);
        assertEq(
          ajaxUrls[ajaxUrls.length - 1],
          '/partials/dirs?cwd=%2Fvar%2Fhome%2Fbrad%2Frepos%2Fredstart&path=%2Fvar%2Fhome%2Fbrad%2Frepos%2Fredstart',
        );
        if (abortedTargets.length === 0) {
          throw new Error('expected in-flight dir requests to be aborted on navigation');
        }
      });
    });
  } finally {
    (globalThis as { htmx?: unknown }).htmx = origHtmx;
  }
});

Deno.test('dir browser aborts child rows, drops same-host & bounce-back races, and clears stale state on host switch', async () => {
  resetAllClientState();
  resetDirBrowserForTest();
  resetSmartLaunchForTest();

  state.cwd = '/var/home/brad/repos/redstart';

  const { doc, cwdInp, dirCurrent, dirList, upBtn, homeBtn, hostsEl } = buildNewSessionTestDom();

  const ajaxCalls: Array<{
    url: string;
    opts: { source?: unknown; target: string; swap: string };
    xhr: { id: number };
  }> = [];
  const abortedTargets: unknown[] = [];
  let xhrId = 0;

  const mockHtmx = {
    ajax: (
      _method: string,
      url: string,
      opts: { source?: unknown; target: string; swap: string },
    ) => {
      const xhr = { id: ++xhrId };
      ajaxCalls.push({ url, opts, xhr });
      doc.body.dispatchEvent({
        type: 'htmx:beforeRequest',
        target: dirList,
        detail: { target: { id: 'rs-dir-list' }, xhr },
      });
    },
    trigger: (elt: unknown, name: string) => {
      if (name === 'htmx:abort') abortedTargets.push(elt);
      return true;
    },
  };

  const payload = makeFleetPayload();
  const origHtmx = (globalThis as { htmx?: unknown }).htmx;
  (globalThis as { htmx?: unknown }).htmx = mockHtmx;
  try {
    await withBrowserEnv({ document: doc }, async () => {
      await withApiClient({
        get: <T>() => Promise.resolve(payload as T),
      }, async () => {
        bindNewSessionDirControls(getSelectedLaunchHostId, isSelectedLaunchHostOnline);
        doc.body.addEventListener('rs:new-session-open', () => prepareSmartLaunchOnOpen());

        openNewSessionDialog();
        await Promise.resolve();
        await Promise.resolve();

        // 1. htmx.ajax must always pass source: '#rs-dir-list' so htmx:abort targets the real XHR.
        assertEq(ajaxCalls[0]?.opts.source, '#rs-dir-list', 'htmx.ajax must set source');

        // Simulate local listing arrival (populates state.dirListing, #rs-dir-up-btn, and a row button).
        const localRow = makeMockEl('button');
        localRow.className = 'rs-dir-row';
        localRow.setAttribute('data-dir-path', '/var/home/brad/repos/redstart');
        dirList.appendChild(localRow);
        dirCurrent.textContent = '/var/home/brad/repos';
        dirCurrent.dataset.parentDir = '/var/home/brad';
        dirCurrent.dataset.hostId = '';
        doc.body.dispatchEvent({
          type: 'htmx:afterSwap',
          detail: { target: { id: 'rs-dir-list' }, xhr: ajaxCalls[0]?.xhr },
        });
        assertEq(state.dirListing?.entries[0]?.path, '/var/home/brad/repos/redstart');
        assertEq(upBtn.disabled, false);

        // 2. Switch to online remote host mac-studio: stale Linux listing/Up/rows clear IMMEDIATELY,
        //    child button.rs-dir-row is aborted, and Tab does NOT leak local Linux paths.
        abortedTargets.length = 0;
        const macChip = hostsEl.children[1];
        if (!macChip?.onclick) throw new Error('expected mac-studio host chip');
        macChip.onclick(new Event('click') as unknown as MouseEvent);
        assertEq(state.dirListing, null, 'switching to online host must clear stale dirListing');
        assertEq(upBtn.disabled, true, 'switching to online host must disable Up button');
        assertEq(upBtn.onclick, null, 'switching to online host must clear stale Up handler');
        assertEq(dirCurrent.dataset.hostId, 'mac-studio');
        if (!dirList.innerHTML.includes('Loading folders')) {
          throw new Error(`expected loading state on host switch, got: ${dirList.innerHTML}`);
        }
        if (!abortedTargets.includes(localRow)) {
          throw new Error('expected child rs-dir-row to receive htmx:abort on navigation');
        }

        const countBeforeTab = ajaxCalls.length;
        let tabPrevented = false;
        cwdInp.dispatchEvent({
          type: 'keydown',
          key: 'Tab',
          preventDefault: () => {
            tabPrevented = true;
          },
        });
        assertEq(tabPrevented, false, 'Tab must not autocomplete while remote listing is loading');
        assertEq(
          cwdInp.value,
          '/Users/brad/code',
          'Tab must not overwrite remote cwd with Linux path',
        );
        assertEq(ajaxCalls.length, countBeforeTab, 'Tab must not fire request for stale Linux');

        // 3. Same-host race: declarative row click (xhrRow) superseded by clicking '~' (xhrHome).
        const macXhr1 = ajaxCalls[ajaxCalls.length - 1]!.xhr;
        const remoteRow = makeMockEl('button');
        remoteRow.className = 'rs-dir-row';
        remoteRow.setAttribute('data-dir-path', '/Users/brad/code/app');
        dirList.children.length = 0;
        dirList.appendChild(remoteRow);

        const xhrRow = { id: ++xhrId };
        abortedTargets.length = 0;
        doc.body.dispatchEvent({
          type: 'htmx:beforeRequest',
          target: remoteRow,
          detail: { target: { id: 'rs-dir-list' }, xhr: xhrRow },
        });
        if (!abortedTargets.includes(dirList)) {
          throw new Error('declarative row click must abort in-flight #rs-dir-list request');
        }

        abortedTargets.length = 0;
        homeBtn.dispatchEvent({ type: 'click' });
        if (!abortedTargets.includes(remoteRow)) {
          throw new Error('clicking ~ must abort in-flight child row request');
        }
        const xhrHome = ajaxCalls[ajaxCalls.length - 1]!.xhr;

        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad/code/app', xhrRow),
          false,
          'stale same-host row response must be dropped',
        );
        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad/code', macXhr1),
          false,
          'older same-host ajax response must be dropped',
        );
        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad', xhrHome),
          true,
          'latest same-host response must swap',
        );

        // 4. Host bounce-back race: mac-studio (xhrHome) -> gpu-box (offline) -> mac-studio (xhrBounce).
        const gpuChip = hostsEl.children[2];
        if (!gpuChip?.onclick) throw new Error('expected gpu-box chip');
        gpuChip.onclick(new Event('click') as unknown as MouseEvent);
        macChip.onclick(new Event('click') as unknown as MouseEvent);
        const xhrBounce = ajaxCalls[ajaxCalls.length - 1]!.xhr;

        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad', xhrHome),
          false,
          'stale mac-studio response from before host bounce-back must be dropped',
        );
        assertEq(
          dispatchDirSwap(doc, 'mac-studio', '/Users/brad/code', xhrBounce),
          true,
          'current bounce-back response must swap',
        );
      });
    });
  } finally {
    (globalThis as { htmx?: unknown }).htmx = origHtmx;
  }
});

Deno.test('extractResponseDirHostId & resolveHostCwdSwitch handle self and remote hosts cleanly', () => {
  assertEq(
    extractResponseDirHostId(
      '<span id="rs-dir-current" class="rs-mono" data-host-id="mac-1">/</span>',
    ),
    'mac-1',
  );
  assertEq(
    extractResponseDirHostId('<span id="rs-dir-current" data-host-id="">/</span>'),
    '',
  );
  assertEq(extractResponseDirHostId('<div>no marker</div>'), null);

  const remoteNoDefault = {
    host_id: 'win-box',
    host_name: 'win-box',
    is_self: false,
    role: 'host',
    os: 'windows',
    arch: 'x86_64',
    online: true,
    can_wake: false,
    web_url: 'https://win.ts.net',
    ws_url: 'wss://win.ts.net/ws',
    default_cwd: null,
    agents: [],
  };
  assertEq(
    resolveHostCwdSwitch(remoteNoDefault, null, null, '/var/home/brad/local'),
    '',
    'must not leak local Linux path onto remote host without default_cwd',
  );
});
