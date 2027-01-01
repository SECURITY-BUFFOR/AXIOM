// <table-of-contents>, <list-of-figures>, <list-of-tables>: after the document has rendered,
// collect headings / figures / tables and re-render the slot with the final list.
import { defineComponent, Fragment, getCurrentInstance, h, onBeforeUnmount, shallowRef, type VNode } from 'vue';
import { elementTitle } from '../dom-text';

export type ListKind = 'toc' | 'figures' | 'tables';

export interface ListItem {
  id: string;
  href: string;
  title: string;
  level: number;
  number?: string | number;
  attrs: Record<string, string>;
}

interface ListInstance {
  kind: ListKind;
  contains(node: Node): boolean;
  current(): ListItem[];
  update(items: ListItem[]): void;
}

const instances = new Set<ListInstance>();

const ID_PREFIX: Record<ListKind, string> = { toc: 'toc', figures: 'figure', tables: 'table' };

function uniqueId(prefix: string): string {
  for (let n = 1; ; n++) {
    const id = `${prefix}-${n}`;
    if (!document.getElementById(id)) return id;
  }
}

function attributes(el: Element): Record<string, string> {
  const out: Record<string, string> = {};
  for (const a of Array.from(el.attributes)) out[a.name] = a.value;
  return out;
}

/** Numbers of `numbered` headings, as the base styles' counters produce them (S02). */
function headingNumbers(): Map<Element, string> {
  const result = new Map<Element, string>();
  const counters = [0, 0, 0, 0, 0, 0];
  const appendix = [0, 0, 0, 0, 0, 0];
  for (const el of Array.from(document.querySelectorAll('h1, h2, h3, h4, h5, h6'))) {
    const level = Number(el.tagName[1]);
    const inAppendix = !!el.parentElement?.closest('.appendix');
    if (el.classList.contains('numbered')) {
      const set = inAppendix ? appendix : counters;
      set[level - 1]++;
      const parts = set.slice(0, level).map((n, i) => (inAppendix && i === 0 ? alpha(n) : String(n)));
      result.set(el, parts.join('.'));
    }
    for (let i = level; i < 6; i++) {
      counters[i] = 0;
      appendix[i] = 0;
    }
  }
  return result;
}

function alpha(n: number): string {
  let out = '';
  while (n > 0) {
    const r = (n - 1) % 26;
    out = String.fromCharCode(65 + r) + out;
    n = Math.floor((n - 1) / 26);
  }
  return out || '0';
}

function collect(list: ListInstance): ListItem[] {
  const items: ListItem[] = [];
  if (list.kind === 'toc') {
    const numbers = headingNumbers();
    for (const el of Array.from(document.querySelectorAll('h1, h2, h3, h4, h5, h6'))) {
      if (!el.classList.contains('in-toc') || list.contains(el)) continue;
      if (!el.id) el.id = uniqueId(ID_PREFIX.toc);
      const item: ListItem = {
        id: el.id,
        href: `#${el.id}`,
        title: el.getAttribute('data-toc-title') ?? elementTitle(el),
        level: Number(el.tagName[1]),
        attrs: attributes(el),
      };
      const number = numbers.get(el);
      if (number !== undefined) item.number = number;
      items.push(item);
    }
    return items;
  }
  const selector = list.kind === 'figures' ? 'figure' : 'table';
  const captionTag = list.kind === 'figures' ? 'FIGCAPTION' : 'CAPTION';
  let number = 0;
  for (const el of Array.from(document.querySelectorAll(selector))) {
    const caption = Array.from(el.children).find((c) => c.tagName === captionTag);
    if (!caption) continue;
    number++;
    if (list.contains(el)) continue;
    if (!el.id) el.id = uniqueId(ID_PREFIX[list.kind]);
    items.push({
      id: el.id,
      href: `#${el.id}`,
      title: el.getAttribute('data-toc-title') ?? elementTitle(caption),
      level: 1,
      number,
      attrs: attributes(el),
    });
  }
  return items;
}

/** Recomputes every list; returns true when any list changed. */
export function updateLists(): boolean {
  let changed = false;
  for (const list of instances) {
    const items = collect(list);
    if (JSON.stringify(items) !== JSON.stringify(list.current())) {
      list.update(items);
      changed = true;
    }
  }
  return changed;
}

function slotItems(items: ListItem[]): ListItem[] & { items: ListItem[] } {
  const arr = [...items] as ListItem[] & { items: ListItem[] };
  Object.defineProperty(arr, 'items', { value: arr, enumerable: false });
  return arr;
}

function listComponent(name: string, kind: ListKind) {
  return defineComponent({
    name,
    inheritAttrs: false,
    setup(_props, { slots, attrs }) {
      const items = shallowRef<ListItem[]>([]);
      const instance = getCurrentInstance()!;
      const entry: ListInstance = {
        kind,
        contains(node) {
          const tree = instance.subTree as VNode | null;
          if (tree && tree.type !== Fragment) return !!(tree.el as Node | null)?.contains(node);
          const start = tree?.el as Node | null;
          const end = tree?.anchor as Node | null;
          if (!start || !end) return false;
          const afterStart = start.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING;
          const beforeEnd = end.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_PRECEDING;
          return !!afterStart && !!beforeEnd;
        },
        current: () => items.value,
        update(next) {
          items.value = next;
        },
      };
      instances.add(entry);
      onBeforeUnmount(() => instances.delete(entry));
      // Attributes written on the component (`<table-of-contents id="toc" class="…">`) stay in
      // the document on a wrapper element, so design styles such as `#toc li` apply; without
      // attributes the slot content is rendered as it is.
      return () => {
        const children = slots.default ? slots.default(slotItems(items.value)) : [];
        return Object.keys(attrs).length ? h('div', { ...attrs }, children) : h(Fragment, null, children);
      };
    },
  });
}

export const TableOfContents = listComponent('table-of-contents', 'toc');
export const ListOfFigures = listComponent('list-of-figures', 'figures');
export const ListOfTables = listComponent('list-of-tables', 'tables');
