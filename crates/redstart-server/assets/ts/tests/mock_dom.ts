/** Lightweight strongly-typed DOM mocks for offline Deno unit tests. */

export interface MockClassList {
  add: (...tokens: string[]) => void;
  remove: (...tokens: string[]) => void;
  toggle: (token: string, force?: boolean) => boolean;
  contains: (token: string) => boolean;
  toArray: () => string[];
}

export interface MockElement {
  tagName: string;
  id: string;
  className: string;
  classList: MockClassList;
  dataset: Record<string, string | undefined>;
  style: Record<string, string>;
  hidden: boolean;
  disabled: boolean;
  open: boolean;
  checked: boolean;
  required: boolean;
  noValidate: boolean;
  title: string;
  type: string;
  name: string;
  value: string;
  step: string;
  placeholder: string;
  textContent: string;
  innerHTML: string;
  src: string;
  href: string;
  target: string;
  rel: string;
  download: string;
  selectionStart: number;
  selectionEnd: number;
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
  clientWidth: number;
  isConnected: boolean;
  focused: boolean;
  removed: boolean;
  submitted: number;
  clicked: number;
  children: MockElement[];
  parentNode: MockElement | null;
  readonly parentElement: MockElement | null;
  readonly firstElementChild: MockElement | null;
  readonly lastElementChild: MockElement | null;
  readonly nextElementSibling: MockElement | null;
  onclick: ((ev?: unknown) => unknown) | null;
  onsubmit: ((ev?: unknown) => unknown) | null;
  onchange: ((ev?: unknown) => unknown) | null;
  oninput: ((ev?: unknown) => unknown) | null;
  onmousedown: ((ev?: unknown) => unknown) | null;
  setAttribute: (k: string, v: string) => void;
  getAttribute: (k: string) => string | null;
  removeAttribute: (k: string) => void;
  hasAttribute: (k: string) => boolean;
  addEventListener: (type: string, fn: (ev: unknown) => void) => void;
  removeEventListener: (type: string, fn: (ev: unknown) => void) => void;
  dispatchEvent: (ev: { type: string; [key: string]: unknown }) => boolean;
  appendChild: <E extends MockElement>(child: E) => E;
  append: (...nodes: Array<MockElement | string>) => void;
  insertBefore: <E extends MockElement>(child: E, ref: MockElement | null) => E;
  removeChild: <E extends MockElement>(child: E) => E;
  remove: () => void;
  replaceWith: (node: MockElement) => void;
  querySelector: (selector: string) => MockElement | null;
  querySelectorAll: (selector: string) => MockElement[];
  closest: (selector: string) => MockElement | null;
  contains: (node: unknown) => boolean;
  focus: () => void;
  blur: () => void;
  click: () => void;
  showModal: () => void;
  close: () => void;
  requestSubmit: () => void;
  setSelectionRange: (start: number, end: number) => void;
  scrollTo: (opts?: unknown) => void;
  scrollIntoView: (opts?: unknown) => void;
  getBoundingClientRect?: () => {
    left: number;
    top: number;
    right: number;
    bottom: number;
    width: number;
    height: number;
  };
  pause?: () => void;
  load?: () => void;
  _rsLoadedAuthSrc?: string;
  _rsAuthBlobUrl?: string;
  _rsBound?: boolean;
  _rsHostSeq?: number;
  _rsPanelSeq?: number;
  'htmx-internal-data'?: { xhr?: { readyState?: number; abort: () => void } };
  [key: string]: unknown;
}

function matchesSimpleSelector(el: MockElement, selector: string): boolean {
  const s = selector.trim().replace(/^:scope\s*>\s*/, '');
  if (!s) return false;
  if (s.startsWith('#')) return el.id === s.slice(1);
  if (s.startsWith('.')) {
    const cls = s.slice(1).split('[')[0] ?? '';
    return el.classList.contains(cls);
  }
  const attrMatch = s.match(/^([a-z0-9_-]*)(?:\.([a-z0-9_-]+))?\[([^\]=]+)(?:="([^"]*)")?\]$/i);
  if (attrMatch) {
    const [, tag, cls, attr, expected] = attrMatch;
    if (tag && el.tagName.toLowerCase() !== tag.toLowerCase()) return false;
    if (cls && !el.classList.contains(cls)) return false;
    if (!attr) return false;
    const actual = el.getAttribute(attr);
    if (actual === null) return false;
    return expected === undefined ? true : actual === expected;
  }
  const tagClassMatch = s.match(/^([a-z0-9_-]+)\.([a-z0-9_-]+)$/i);
  if (tagClassMatch) {
    const [, tag, cls] = tagClassMatch;
    return (
      el.tagName.toLowerCase() === (tag ?? '').toLowerCase() &&
      el.classList.contains(cls ?? '')
    );
  }
  return el.tagName.toLowerCase() === s.toLowerCase();
}

function escapeMockAttr(v: string): string {
  return v.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(
    />/g,
    '&gt;',
  );
}

function serializeMockOuterHtml(node: MockElement): string {
  const tag = node.tagName.toLowerCase();
  const parts: string[] = [];
  if (node.className) parts.push(`class="${escapeMockAttr(node.className)}"`);
  if (node.id) parts.push(`id="${escapeMockAttr(node.id)}"`);
  if (node.title) parts.push(`title="${escapeMockAttr(node.title)}"`);
  if (node.hidden) parts.push('hidden');
  for (const [k, v] of Object.entries(node.dataset)) {
    if (v === undefined) continue;
    const attr = `data-${k.replace(/[A-Z]/g, (ch) => `-${ch.toLowerCase()}`)}`;
    parts.push(`${attr}="${escapeMockAttr(v)}"`);
  }
  const attrStr = parts.length ? ` ${parts.join(' ')}` : '';
  const body = node.innerHTML || node.textContent;
  return `<${tag}${attrStr}>${body}</${tag}>`;
}

export function makeMockEl(tag = 'div', id = ''): MockElement {
  const classes = new Set<string>();
  const attrs = new Map<string, string>();
  const listeners = new Map<string, Array<(ev: unknown) => void>>();
  let rawClassName = '';
  let rawInnerHtml = '';

  const el: MockElement = {
    tagName: tag.toUpperCase(),
    id,
    get className() {
      return rawClassName || Array.from(classes).join(' ');
    },
    set className(val: string) {
      rawClassName = val;
      classes.clear();
      for (const tok of val.split(/\s+/).filter(Boolean)) classes.add(tok);
    },
    classList: {
      add: (...tokens: string[]) => {
        for (const t of tokens) classes.add(t);
        rawClassName = Array.from(classes).join(' ');
      },
      remove: (...tokens: string[]) => {
        for (const t of tokens) classes.delete(t);
        rawClassName = Array.from(classes).join(' ');
      },
      toggle: (token: string, force?: boolean) => {
        const next = force !== undefined ? force : !classes.has(token);
        if (next) classes.add(token);
        else classes.delete(token);
        rawClassName = Array.from(classes).join(' ');
        return next;
      },
      contains: (token: string) => classes.has(token),
      toArray: () => Array.from(classes),
    },
    dataset: {},
    style: {},
    hidden: false,
    disabled: false,
    open: false,
    checked: false,
    required: false,
    noValidate: false,
    title: '',
    type: '',
    name: '',
    value: '',
    step: '',
    placeholder: '',
    textContent: '',
    get innerHTML() {
      return rawInnerHtml ||
        (el.children.length > 0 ? el.children.map(serializeMockOuterHtml).join('') : '');
    },
    set innerHTML(val: string) {
      rawInnerHtml = val;
    },
    src: '',
    href: '',
    target: '',
    rel: '',
    download: '',
    selectionStart: 0,
    selectionEnd: 0,
    scrollTop: 0,
    scrollHeight: 0,
    clientHeight: 0,
    clientWidth: 0,
    isConnected: true,
    focused: false,
    removed: false,
    submitted: 0,
    clicked: 0,
    children: [],
    parentNode: null,
    get parentElement() {
      return el.parentNode;
    },
    get firstElementChild() {
      return el.children[0] ?? null;
    },
    get lastElementChild() {
      return el.children[el.children.length - 1] ?? null;
    },
    get nextElementSibling() {
      if (!el.parentNode) return null;
      const idx = el.parentNode.children.indexOf(el);
      return idx >= 0 ? (el.parentNode.children[idx + 1] ?? null) : null;
    },
    onclick: null,
    onsubmit: null,
    onchange: null,
    oninput: null,
    onmousedown: null,
    setAttribute: (k: string, v: string) => {
      attrs.set(k, v);
      if (k === 'id') el.id = v;
      if (k === 'src') el.src = v;
      if (k.startsWith('data-')) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch: string) => ch.toUpperCase());
        el.dataset[camel] = v;
      }
    },
    getAttribute: (k: string) => {
      if (attrs.has(k)) return attrs.get(k) ?? null;
      if (k === 'id' && el.id) return el.id;
      if (k === 'src' && el.src) return el.src;
      if (k.startsWith('data-')) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch: string) => ch.toUpperCase());
        const dv = el.dataset[camel];
        return dv !== undefined ? dv : null;
      }
      return null;
    },
    removeAttribute: (k: string) => {
      attrs.delete(k);
      if (k === 'src') el.src = '';
    },
    hasAttribute: (k: string) => attrs.has(k),
    addEventListener: (type: string, fn: (ev: unknown) => void) => {
      const arr = listeners.get(type) ?? [];
      arr.push(fn);
      listeners.set(type, arr);
    },
    removeEventListener: (type: string, fn: (ev: unknown) => void) => {
      const arr = listeners.get(type);
      if (!arr) return;
      listeners.set(type, arr.filter((item) => item !== fn));
    },
    dispatchEvent: (ev: { type: string; [key: string]: unknown }) => {
      for (const fn of listeners.get(ev.type) ?? []) fn(ev);
      return true;
    },
    appendChild: <E extends MockElement>(child: E): E => {
      rawInnerHtml = '';
      if (child.parentNode) child.parentNode.removeChild(child);
      child.parentNode = el;
      el.children.push(child);
      return child;
    },
    append: (...nodes: Array<MockElement | string>) => {
      for (const node of nodes) {
        if (typeof node !== 'string') el.appendChild(node);
      }
    },
    insertBefore: <E extends MockElement>(child: E, ref: MockElement | null): E => {
      rawInnerHtml = '';
      if (child.parentNode) child.parentNode.removeChild(child);
      child.parentNode = el;
      if (!ref) {
        el.children.push(child);
        return child;
      }
      const idx = el.children.indexOf(ref);
      if (idx >= 0) el.children.splice(idx, 0, child);
      else el.children.push(child);
      return child;
    },
    removeChild: <E extends MockElement>(child: E): E => {
      const idx = el.children.indexOf(child);
      if (idx >= 0) el.children.splice(idx, 1);
      child.parentNode = null;
      return child;
    },
    remove: () => {
      el.removed = true;
      if (el.parentNode) el.parentNode.removeChild(el);
    },
    replaceWith: (node: MockElement) => {
      if (!el.parentNode) return;
      const parent = el.parentNode;
      const idx = parent.children.indexOf(el);
      if (idx >= 0) {
        node.parentNode = parent;
        parent.children[idx] = node;
        el.parentNode = null;
      }
    },
    querySelector: (selector: string): MockElement | null => {
      return el.querySelectorAll(selector)[0] ?? null;
    },
    querySelectorAll: (selector: string): MockElement[] => {
      const out: MockElement[] = [];
      const walk = (node: MockElement) => {
        for (const ch of node.children) {
          if (matchesSimpleSelector(ch, selector)) out.push(ch);
          walk(ch);
        }
      };
      walk(el);
      return out;
    },
    closest: (selector: string): MockElement | null => {
      let cur: MockElement | null = el;
      while (cur) {
        if (matchesSimpleSelector(cur, selector)) return cur;
        cur = cur.parentNode;
      }
      return null;
    },
    contains: (node: unknown): boolean => {
      if (node === el) return true;
      return el.children.some((ch) => ch.contains(node));
    },
    focus: () => {
      el.focused = true;
    },
    blur: () => {
      el.focused = false;
    },
    click: () => {
      el.clicked += 1;
      if (el.onclick) el.onclick({ preventDefault: () => {}, stopPropagation: () => {} });
    },
    showModal: () => {
      el.open = true;
    },
    close: () => {
      el.open = false;
    },
    requestSubmit: () => {
      el.submitted += 1;
      if (el.onsubmit) el.onsubmit({ preventDefault: () => {} });
    },
    setSelectionRange: (start: number, end: number) => {
      el.selectionStart = start;
      el.selectionEnd = end;
    },
    scrollTo: () => {},
    scrollIntoView: () => {},
  };
  return el;
}

export interface MockDocument {
  title: string;
  hidden: boolean;
  visibilityState: string;
  body: MockElement;
  documentElement: MockElement;
  activeElement: MockElement | null;
  getElementById: (id: string) => MockElement | null;
  querySelector: (selector: string) => MockElement | null;
  querySelectorAll: (selector: string) => MockElement[];
  createElement: (tag: string) => MockElement;
  createTextNode: (text: string) => { nodeType: 3; textContent: string };
  addEventListener: (type: string, fn: (ev: unknown) => void) => void;
  removeEventListener: (type: string, fn: (ev: unknown) => void) => void;
  dispatchEvent: (ev: { type: string; [key: string]: unknown }) => boolean;
}

export function makeMockDocument(
  elementsById: Record<string, MockElement> = {},
  shellEl?: MockElement,
): MockDocument {
  const body = makeMockEl('body');
  const documentElement = makeMockEl('html');
  const listeners = new Map<string, Array<(ev: unknown) => void>>();
  return {
    title: 'Redstart',
    hidden: false,
    visibilityState: 'visible',
    body,
    documentElement,
    activeElement: null,
    getElementById: (id: string) => elementsById[id] ?? body.querySelector(`#${id}`),
    querySelector: (selector: string) => {
      if (selector === '.rs-shell' && shellEl) return shellEl;
      return body.querySelector(selector);
    },
    querySelectorAll: (selector: string) => body.querySelectorAll(selector),
    createElement: (tag: string) => makeMockEl(tag),
    createTextNode: (text: string) => ({ nodeType: 3, textContent: text }),
    addEventListener: (type: string, fn: (ev: unknown) => void) => {
      const arr = listeners.get(type) ?? [];
      arr.push(fn);
      listeners.set(type, arr);
    },
    removeEventListener: (type: string, fn: (ev: unknown) => void) => {
      const arr = listeners.get(type);
      if (!arr) return;
      listeners.set(type, arr.filter((item) => item !== fn));
    },
    dispatchEvent: (ev: { type: string; [key: string]: unknown }) => {
      for (const fn of listeners.get(ev.type) ?? []) fn(ev);
      return true;
    },
  };
}
