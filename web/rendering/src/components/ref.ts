// <ref to="id">: link to a heading, figure or table, resolved after the document has rendered.
import { defineComponent, h, onBeforeUnmount, shallowRef } from 'vue';
import { job } from '../context';
import { elementTitle } from '../dom-text';
import { hasContent } from '../vnodes';

interface Resolution {
  classes: string[];
  title: string;
  /** Why the reference is invalid when used without a body, or null. */
  problem: string | null;
}

interface RefInstance {
  target(): string;
  hasBody(): boolean;
  current(): Resolution | null;
  update(resolution: Resolution): void;
}

const instances = new Set<RefInstance>();

/** Longer text of an element is no title of it. */
const MAX_TITLE = 100;

function headingTitle(el: Element): string {
  return el.getAttribute('data-toc-title') ?? elementTitle(el);
}

export function resolveTarget(id: string): Resolution {
  const el = id ? document.getElementById(id) : null;
  if (!el) return { classes: [], title: '', problem: 'no element with this id exists' };
  const tag = el.tagName.toLowerCase();
  if (/^h[1-6]$/.test(tag)) {
    const level = Number(tag[1]);
    const numbered = el.classList.contains('numbered');
    const classes = ['ref-heading'];
    if (el.parentElement?.closest('.appendix')) {
      classes.push('ref-appendix');
      if (numbered) classes.push(`ref-appendix-level${level}`);
    } else if (numbered) {
      classes.push(`ref-heading-level${level}`);
    }
    return { classes, title: headingTitle(el), problem: null };
  }
  const figure = tag === 'figure' ? el : tag === 'figcaption' && el.parentElement?.tagName === 'FIGURE' ? el.parentElement : null;
  if (figure) {
    const caption = Array.from(figure.children).find((c) => c.tagName === 'FIGCAPTION');
    return { classes: ['ref-figure'], title: caption ? elementTitle(caption) : '', problem: null };
  }
  const table = tag === 'table' ? el : tag === 'caption' && el.parentElement?.tagName === 'TABLE' ? el.parentElement : null;
  if (table) {
    const caption = Array.from(table.children).find((c) => c.tagName === 'CAPTION');
    return { classes: ['ref-table'], title: caption ? elementTitle(caption) : '', problem: null };
  }
  // An element inside a figure (for example the image that markdown attributes put the id on)
  // stands for its figure; the figure counter has the figure's value there too.
  const outerFigure = el.closest('figure');
  if (outerFigure) {
    const caption = Array.from(outerFigure.children).find((c) => c.tagName === 'FIGCAPTION');
    return { classes: ['ref-figure'], title: caption ? elementTitle(caption) : '', problem: null };
  }
  // A larger element, for example the section of a finding, is named by its heading.
  const inside = el.querySelector('h1, h2, h3, h4, h5, h6');
  let title = inside ? headingTitle(inside) : elementTitle(el);
  if (!inside && title.length > MAX_TITLE) title = id;
  return { classes: [], title, problem: `the element is a <${tag}>, not a heading, figure or table` };
}

/** Resolves every reference; returns true when any rendering changed. */
export function updateRefs(): boolean {
  let changed = false;
  for (const ref of instances) {
    const next = resolveTarget(ref.target());
    if (JSON.stringify(next) !== JSON.stringify(ref.current())) {
      ref.update(next);
      changed = true;
    }
  }
  return changed;
}

/** Warns about references that stayed invalid (call once, when the document is final). */
export function reportInvalidRefs(): void {
  for (const ref of instances) {
    const state = ref.current() ?? resolveTarget(ref.target());
    if (!state.problem) continue;
    if (state.classes.length === 0 && ref.hasBody() && document.getElementById(ref.target())) continue;
    job().log.warning('Invalid reference', `<ref to="${ref.target()}">: ${state.problem}.`);
  }
}

export const Ref = defineComponent({
  name: 'ref',
  props: {
    to: { type: null, default: '' },
  },
  setup(props, { slots }) {
    const state = shallowRef<Resolution | null>(null);
    let withBody = false;
    const entry: RefInstance = {
      target: () => String(props.to ?? '').replace(/^#/, ''),
      hasBody: () => withBody,
      current: () => state.value,
      update(next) {
        state.value = next;
      },
    };
    instances.add(entry);
    onBeforeUnmount(() => instances.delete(entry));
    return () => {
      const body = slots.default?.();
      withBody = hasContent(body);
      const target = entry.target();
      const classes = ['ref', ...(state.value?.classes ?? [])];
      if (withBody) classes.push('ref-custom');
      return h('a', { href: `#${target}`, class: classes }, [
        h('span', { class: 'ref-title' }, withBody ? body : (state.value?.title ?? '')),
      ]);
    };
  },
});
