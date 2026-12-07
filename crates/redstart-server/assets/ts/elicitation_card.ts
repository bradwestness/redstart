/** Form and URL elicitation card DOM rendering and client-side validation. */
import { escapeHtml, lucideSvg } from '@rs/dom';
import type { ElicitationField, ElicitationTimelineItem } from '@rs/types';

export type ElicitationAction = 'accept' | 'decline' | 'cancel';

export type ElicitationRespondFn = (
  item: ElicitationTimelineItem,
  action: ElicitationAction,
  content?: Record<string, unknown> | null,
) => boolean;

export const ELICIT_UNSAFE_KEYS: ReadonlySet<string> = new Set([
  '__proto__',
  'constructor',
  'prototype',
]);

type FieldGetterResult =
  | { error: string; name?: undefined; hasValue?: undefined; value?: undefined }
  | { error?: undefined; name: string; hasValue: boolean; value?: unknown };

type FieldValueGetter = () => FieldGetterResult;

function buildUrlElicitationCard(
  div: HTMLElement,
  item: ElicitationTimelineItem,
  respond: ElicitationRespondFn,
): HTMLElement {
  if (item.url) {
    let hostLabel = item.url;
    try {
      hostLabel = new URL(item.url).host;
    } catch {
      /* keep raw URL label */
    }
    const linkRow = document.createElement('div');
    linkRow.style.cssText = 'display:flex;align-items:center;gap:0.5rem;flex-wrap:wrap;';
    const a = document.createElement('a');
    a.href = item.url;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.className = 'rs-sm-btn';
    a.style.cssText = 'display:inline-flex;align-items:center;gap:0.35rem;text-decoration:none;';
    a.innerHTML = `${lucideSvg('externalLink', 13)}<span>Open ${escapeHtml(hostLabel)}</span>`;
    linkRow.appendChild(a);
    div.appendChild(linkRow);
  } else {
    const warn = document.createElement('div');
    warn.className = 'rs-muted';
    warn.style.fontSize = '0.8rem';
    warn.textContent = 'Link unavailable or blocked for safety.';
    div.appendChild(warn);
  }
  const row = document.createElement('div');
  row.className = 'rs-q-actions';
  const can = document.createElement('button');
  can.type = 'button';
  can.className = 'outline secondary rs-q-cancel';
  can.textContent = 'Cancel';
  can.onclick = () => respond(item, 'cancel');
  const dec = document.createElement('button');
  dec.type = 'button';
  dec.className = 'outline secondary rs-q-cancel';
  dec.textContent = 'Decline';
  dec.onclick = () => respond(item, 'decline');
  const ok = document.createElement('button');
  ok.type = 'button';
  ok.className = 'rs-q-submit';
  ok.innerHTML = `${lucideSvg('check', 14)}<span>Continue</span>`;
  ok.onclick = () => respond(item, 'accept');
  row.append(can, dec, ok);
  div.appendChild(row);
  return div;
}

function buildBooleanField(fs: HTMLElement, f: ElicitationField): FieldValueGetter {
  const lbl = document.createElement('label');
  lbl.className = 'rs-q-option rs-q-other';
  const cb = document.createElement('input');
  cb.type = 'checkbox';
  cb.checked = f.defaultValue === true || String(f.defaultValue || '').toLowerCase() === 'true';
  lbl.append(cb, document.createTextNode('Enabled'));
  fs.appendChild(lbl);
  return () => ({ name: f.name, hasValue: true, value: cb.checked });
}

function buildEnumField(
  fs: HTMLElement,
  form: HTMLFormElement,
  f: ElicitationField,
  grp: string,
): FieldValueGetter {
  const optMap = new Map<string, unknown>();
  const wrap = document.createElement('div');
  wrap.className = 'rs-q-options';
  f.options.forEach((opt, oIdx) => {
    const key = String(oIdx);
    optMap.set(key, opt.rawValue !== undefined ? opt.rawValue : opt.value);
    const lbl = document.createElement('label');
    lbl.className = 'rs-q-option';
    const r = document.createElement('input');
    r.type = 'radio';
    r.name = grp;
    r.value = key;
    if (f.required) r.required = true;
    if (
      (f.defaultValue != null && String(f.defaultValue) === opt.value) ||
      (f.required && f.defaultValue == null && oIdx === 0)
    ) {
      r.checked = true;
    }
    const txt = document.createElement('span');
    txt.className = 'rs-q-option-body';
    txt.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${
      opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''
    }`;
    const keyBadge = document.createElement('span');
    keyBadge.className = 'rs-q-key';
    keyBadge.textContent = String(oIdx + 1);
    lbl.append(r, txt, keyBadge);
    wrap.appendChild(lbl);
  });
  fs.appendChild(wrap);
  return () => {
    const sel = form.querySelector<HTMLInputElement>(`input[name="${grp}"]:checked`);
    if (!sel) {
      return f.required
        ? { error: `Please select ${f.title}.` }
        : { name: f.name, hasValue: false };
    }
    return { name: f.name, hasValue: true, value: optMap.get(sel.value) };
  };
}

function buildMultiEnumField(
  fs: HTMLElement,
  form: HTMLFormElement,
  f: ElicitationField,
  grp: string,
): FieldValueGetter {
  const optMap = new Map<string, unknown>();
  const defArr = Array.isArray(f.defaultValue)
    ? new Set(f.defaultValue.map(String))
    : new Set<string>();
  const wrap = document.createElement('div');
  wrap.className = 'rs-q-options';
  f.options.forEach((opt, oIdx) => {
    const key = String(oIdx);
    optMap.set(key, opt.rawValue !== undefined ? opt.rawValue : opt.value);
    const lbl = document.createElement('label');
    lbl.className = 'rs-q-option';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.name = grp;
    cb.value = key;
    if (defArr.has(opt.value)) cb.checked = true;
    const txt = document.createElement('span');
    txt.className = 'rs-q-option-body';
    txt.innerHTML = `<span class="rs-q-option-title">${escapeHtml(opt.label)}</span>${
      opt.description ? `<span class="rs-q-option-desc">${escapeHtml(opt.description)}</span>` : ''
    }`;
    lbl.append(cb, txt);
    wrap.appendChild(lbl);
  });
  fs.appendChild(wrap);
  return () => {
    const vals = Array.from(
      form.querySelectorAll<HTMLInputElement>(`input[name="${grp}"]:checked`),
    ).map((el) => optMap.get(el.value));
    if (f.required && !vals.length) {
      return { error: `Please select at least one option for ${f.title}.` };
    }
    return { name: f.name, hasValue: vals.length > 0, value: vals };
  };
}

function buildTextOrNumberField(fs: HTMLElement, f: ElicitationField): FieldValueGetter {
  const inp = document.createElement('input');
  inp.type = f.fieldType === 'number' || f.fieldType === 'integer' ? 'number' : 'text';
  inp.className = 'rs-q-text-input';
  if (f.fieldType === 'integer') inp.step = '1';
  else if (f.fieldType === 'number') inp.step = 'any';
  if (f.required) inp.required = true;
  if (f.defaultValue != null) inp.value = String(f.defaultValue);
  fs.appendChild(inp);
  return () => {
    const raw = inp.value.trim();
    if (raw === '') {
      return f.required ? { error: `${f.title} is required.` } : { name: f.name, hasValue: false };
    }
    if (f.fieldType === 'integer') {
      if (!/^-?\d+$/.test(raw)) return { error: `${f.title} must be a whole number.` };
      const n = Number(raw);
      if (!Number.isSafeInteger(n)) return { error: `${f.title} is out of range.` };
      return { name: f.name, hasValue: true, value: n };
    }
    if (f.fieldType === 'number') {
      const n = Number(raw);
      if (!Number.isFinite(n)) return { error: `${f.title} must be a valid number.` };
      return { name: f.name, hasValue: true, value: n };
    }
    return { name: f.name, hasValue: true, value: raw };
  };
}

export function buildElicitationCardNode(
  item: ElicitationTimelineItem,
  idx = 0,
  onRespond?: ElicitationRespondFn,
): HTMLElement {
  const respond: ElicitationRespondFn = onRespond ?? (() => false);
  const div = document.createElement('div');
  div.className = 'rs-perm-card';
  const badge = item.mode === 'url' ? 'External Auth / Link' : 'Input Requested';
  const icon = item.mode === 'url' ? 'externalLink' : 'helpCircle';
  div.innerHTML = `<div class="rs-q-header"><span class="rs-q-kicker">${
    lucideSvg(icon, 14)
  }${badge}</span></div><div class="rs-q-prompt">${escapeHtml(item.message)}</div>`;
  if (item.resolved) {
    div.innerHTML += `<div class="rs-q-resolved">${lucideSvg('checkCircle', 14)}<span>${
      escapeHtml(item.resolved)
    }</span></div>`;
    return div;
  }
  if (item.mode === 'url') {
    return buildUrlElicitationCard(div, item, respond);
  }

  const form = document.createElement('form');
  form.noValidate = true;
  form.className = 'rs-q-form';
  const errEl = document.createElement('div');
  errEl.style.cssText = 'color:#f87171;font-size:0.8rem;';
  errEl.hidden = true;
  const getters: FieldValueGetter[] = [];
  (item.fields || []).forEach((f, fIdx) => {
    const fs = document.createElement('div');
    fs.className = 'rs-q-section';
    const reqMark = f.required ? ' *' : '';
    fs.innerHTML = `<label class="rs-q-prompt" style="margin:0;font-size:0.9rem;">${
      escapeHtml(f.title)
    }${reqMark}</label>${
      f.description ? `<small class="rs-muted">${escapeHtml(f.description)}</small>` : ''
    }`;
    if (f.fieldType === 'boolean') {
      getters.push(buildBooleanField(fs, f));
    } else if (f.fieldType === 'enum') {
      getters.push(buildEnumField(fs, form, f, `rs-el-${idx}-${fIdx}`));
    } else if (f.fieldType === 'multi_enum') {
      getters.push(buildMultiEnumField(fs, form, f, `rs-elm-${idx}-${fIdx}`));
    } else {
      getters.push(buildTextOrNumberField(fs, f));
    }
    form.appendChild(fs);
  });
  form.appendChild(errEl);
  const row = document.createElement('div');
  row.className = 'rs-q-actions';
  const can = document.createElement('button');
  can.type = 'button';
  can.className = 'outline secondary rs-q-cancel';
  can.textContent = 'Cancel';
  can.onclick = () => respond(item, 'cancel');
  const dec = document.createElement('button');
  dec.type = 'button';
  dec.className = 'outline secondary rs-q-cancel';
  dec.textContent = 'Decline';
  dec.onclick = () => respond(item, 'decline');
  const sub = document.createElement('button');
  sub.type = 'submit';
  sub.className = 'rs-q-submit';
  sub.innerHTML = `${lucideSvg('check', 14)}<span>Submit</span>`;
  row.append(can, dec, sub);
  form.appendChild(row);
  form.onsubmit = (ev: SubmitEvent) => {
    ev.preventDefault();
    errEl.hidden = true;
    const content: Record<string, unknown> = Object.create(null);
    for (const getVal of getters) {
      const res = getVal();
      if (res.error) {
        errEl.textContent = res.error;
        errEl.hidden = false;
        return;
      }
      if (res.hasValue && res.name && !ELICIT_UNSAFE_KEYS.has(res.name)) {
        content[res.name] = res.value;
      }
    }
    respond(item, 'accept', content);
  };
  div.appendChild(form);
  return div;
}
