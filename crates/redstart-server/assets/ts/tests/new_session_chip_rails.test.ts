/// <reference lib="deno.ns" />
import { bindNewSessionChipRails, syncChipRail } from '@rs/dir_browser';
import { assertCompat as assert } from './assert.ts';
import { makeMockDocument, makeMockEl, resetAllClientState, withBrowserEnv } from './test_env.ts';

Deno.test('new session chip rails: toggles overflow chevrons, translates mouse wheel, and steps on button click', async () => {
  resetAllClientState();

  const dlg = makeMockEl('dialog', 'rs-new-session-dialog');
  const rail = makeMockEl('div', '');
  rail.className = 'rs-chips-rail';
  const prevBtn = makeMockEl('button', '');
  prevBtn.className = 'rs-chips-scroll-btn is-prev';
  prevBtn.hidden = true;
  const list = makeMockEl('div', 'rs-smart-repos');
  list.className = 'rs-chips';
  list.clientWidth = 400;
  list.scrollWidth = 960;
  list.scrollLeft = 0;
  const activeChip = makeMockEl('button', '');
  activeChip.className = 'rs-chip active';
  let scrolledIntoView = 0;
  (activeChip as unknown as { scrollIntoView: () => void }).scrollIntoView = () => {
    scrolledIntoView += 1;
  };
  list.appendChild(activeChip);
  const nextBtn = makeMockEl('button', '');
  nextBtn.className = 'rs-chips-scroll-btn is-next';
  nextBtn.hidden = true;

  rail.append(prevBtn, list, nextBtn);
  dlg.appendChild(rail);

  const doc = makeMockDocument({
    'rs-new-session-dialog': dlg,
    'rs-smart-repos': list,
  });

  await withBrowserEnv({ document: doc }, () => {
    bindNewSessionChipRails();
    syncChipRail(list as unknown as HTMLElement, { scrollActiveIntoView: true });

    assert.strictEqual(scrolledIntoView, 1, 'active chip should scroll into view on open');
    assert.strictEqual(rail.classList.contains('can-scroll-left'), false);
    assert.strictEqual(rail.classList.contains('can-scroll-right'), true);
    assert.strictEqual(prevBtn.hidden, true);
    assert.strictEqual(nextBtn.hidden, false);

    // Vertical mouse wheel down scrolls horizontally and prevents default.
    let prevented = false;
    list.dispatchEvent({
      type: 'wheel',
      deltaX: 0,
      deltaY: 120,
      preventDefault: () => {
        prevented = true;
      },
    });
    assert.strictEqual(prevented, true);
    assert.strictEqual(list.scrollLeft, 120);
    assert.strictEqual(rail.classList.contains('can-scroll-left'), true);
    assert.strictEqual(rail.classList.contains('can-scroll-right'), true);
    assert.strictEqual(prevBtn.hidden, false);
    assert.strictEqual(nextBtn.hidden, false);

    // Clicking next chevron steps right; clicking prev steps left.
    nextBtn.dispatchEvent({ type: 'click' });
    const afterNext = Number(list.scrollLeft);
    assert.ok(afterNext > 120, 'next button should advance scrollLeft');
    prevBtn.dispatchEvent({ type: 'click' });
    assert.ok(Number(list.scrollLeft) < afterNext, 'prev button should scroll back left');

    // Non-overflowing strip hides both chevrons and lets vertical wheel pass through.
    list.scrollWidth = 380;
    list.scrollLeft = 0;
    syncChipRail(list as unknown as HTMLElement);
    assert.strictEqual(prevBtn.hidden, true);
    assert.strictEqual(nextBtn.hidden, true);
    assert.strictEqual(rail.classList.contains('can-scroll-left'), false);
    assert.strictEqual(rail.classList.contains('can-scroll-right'), false);

    let passThroughPrevented = false;
    list.dispatchEvent({
      type: 'wheel',
      deltaX: 0,
      deltaY: 80,
      preventDefault: () => {
        passThroughPrevented = true;
      },
    });
    assert.strictEqual(passThroughPrevented, false);
  });
});
