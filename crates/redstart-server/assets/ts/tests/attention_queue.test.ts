/// <reference lib="deno.ns" />
import { bindAttentionEvents, refreshAttentionInbox, resetAttentionForTest } from '@rs/attention';
import { resetTabStatusForTest } from '@rs/tab_status';
import { assertCompat as assert } from './assert.ts';
import {
  flushAsync,
  makeMockDocument,
  makeMockEl,
  resetAllClientState,
  withBrowserEnv,
} from './test_env.ts';

Deno.test('attention: queued POST survives in-flight GET swap detaching form and serializes rapid submits via #rs-attention-host', async () => {
  const hostEl = makeMockEl('div', 'rs-attention-host');
  const inboxBtn = makeMockEl('button', 'rs-inbox-btn');
  const popEl = makeMockEl('div', 'rs-attention-popover');
  popEl.hidden = false;
  const doc = makeMockDocument({
    'rs-attention-host': hostEl,
    'rs-inbox-btn': inboxBtn,
    'rs-attention-popover': popEl,
  });

  interface CapturedAjaxCall {
    method: string;
    path: string;
    opts?: {
      target?: string;
      swap?: string;
      source?: unknown;
      values?: Record<string, string>;
    };
    resolve: () => void;
  }
  const calls: CapturedAjaxCall[] = [];

  function makeAttentionForm(postUrl: string, fields: Record<string, string>) {
    const form = makeMockEl('form', '');
    form.setAttribute('hx-post', postUrl);
    form.setAttribute('data-attention-form', '1');
    for (const [name, value] of Object.entries(fields)) {
      const inp = makeMockEl('input', '');
      inp.name = name;
      inp.value = value;
      inp.setAttribute('name', name);
      inp.setAttribute('value', value);
      form.appendChild(inp);
    }
    const btn = makeMockEl('button', '');
    btn.type = 'submit';
    form.appendChild(btn);
    return { form, btn };
  }

  await withBrowserEnv(
    {
      document: doc,
      htmx: {
        ajax: (
          method: string,
          path: string,
          opts?: {
            target?: string;
            swap?: string;
            source?: unknown;
            values?: Record<string, string>;
          },
        ) =>
          new Promise<void>((resolve) => {
            calls.push({ method, path, opts, resolve });
          }),
      },
    },
    async () => {
      resetAllClientState();
      resetTabStatusForTest();
      resetAttentionForTest();
      bindAttentionEvents();

      // 1. Background GET /partials/attention starts on #rs-attention-host.
      refreshAttentionInbox(true);
      assert.strictEqual(calls.length, 1);
      assert.strictEqual(calls[0]?.method, 'GET');

      // 2. While GET is in flight, user submits Form 1 (Approve) and rapidly submits Form 2 (Dismiss).
      const { form: form1, btn: btn1 } = makeAttentionForm('/partials/attention/permission', {
        agent_id: 'qwen',
        session_id: 'sess-1',
        request_id_json: '99',
        option_id: 'allow_once',
      });
      const { form: form2, btn: btn2 } = makeAttentionForm('/partials/attention/sess-2/read', {
        active_session: 'sess-active',
      });

      let prevented1 = false;
      let stopped1 = false;
      doc.dispatchEvent({
        type: 'submit',
        target: form1,
        preventDefault: () => {
          prevented1 = true;
        },
        stopPropagation: () => {
          stopped1 = true;
        },
        stopImmediatePropagation: () => {
          stopped1 = true;
        },
      });
      assert.strictEqual(prevented1, true);
      assert.strictEqual(stopped1, true);
      assert.strictEqual(btn1.disabled, true);

      doc.dispatchEvent({
        type: 'submit',
        target: form2,
        preventDefault: () => {},
        stopPropagation: () => {},
        stopImmediatePropagation: () => {},
      });
      assert.strictEqual(btn2.disabled, true);

      // 3. A WebSocket refresh arrives while GET is in flight and POSTs are queued: must defer
      // rather than issuing a competing GET that could wipe queued POSTs.
      refreshAttentionInbox(true);
      assert.strictEqual(calls.length, 1);

      // 4. In-flight GET completes and swaps innerHTML, detaching both forms from the DOM.
      form1.isConnected = false;
      form2.isConnected = false;
      calls[0]?.resolve();
      await flushAsync();

      // POST 1 must now dispatch using the always-connected #rs-attention-host as source.
      assert.strictEqual(calls.length, 2);
      assert.strictEqual(calls[1]?.method, 'POST');
      assert.strictEqual(calls[1]?.path, '/partials/attention/permission');
      assert.strictEqual(calls[1]?.opts?.source, hostEl);
      assert.deepStrictEqual(calls[1]?.opts?.values, {
        agent_id: 'qwen',
        session_id: 'sess-1',
        request_id_json: '99',
        option_id: 'allow_once',
      });

      // 5. POST 1 finishes -> POST 2 dispatches next (still before the deferred GET).
      calls[1]?.resolve();
      await flushAsync();
      assert.strictEqual(calls.length, 3);
      assert.strictEqual(calls[2]?.method, 'POST');
      assert.strictEqual(calls[2]?.path, '/partials/attention/sess-2/read');
      assert.strictEqual(calls[2]?.opts?.source, hostEl);
      assert.deepStrictEqual(calls[2]?.opts?.values, { active_session: 'sess-active' });

      // 6. POST 2 finishes -> now the deferred GET finally runs cleanly.
      calls[2]?.resolve();
      await flushAsync();
      assert.strictEqual(calls.length, 4);
      assert.strictEqual(calls[3]?.method, 'GET');
      calls[3]?.resolve();
      await flushAsync();

      resetAttentionForTest();
      resetTabStatusForTest();
    },
  );
});
