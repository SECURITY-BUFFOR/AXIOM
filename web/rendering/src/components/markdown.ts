// <markdown :text="…" /> or <markdown>…</markdown>: markdown (S03, render mode) compiled as a
// template fragment in the template scope.
import { markdownToHtml } from '@axiom/markdown';
import { defineComponent, h, type PropType } from 'vue';
import { compileFragment, type CompiledRender } from '../compiler';
import { job } from '../context';
import { scopeContext } from '../scope';

const htmlCache = new Map<string, string>();

function toHtml(text: string): string {
  let html = htmlCache.get(text);
  if (html === undefined) {
    html = markdownToHtml(text, { mode: 'render' });
    htmlCache.set(text, html);
  }
  return html;
}

const reported = new Set<string>();

/** Render function for the markdown text, or null (with an error message) when it does not compile. */
function fragmentRender(text: string, html: string): CompiledRender | null {
  const result = compileFragment(html);
  if (!result.render && !reported.has(html)) {
    reported.add(html);
    const excerpt = text.length > 200 ? `${text.slice(0, 200)}…` : text;
    for (const e of result.errors) {
      job().log.error(
        'Markdown compilation error',
        [e.message, e.frame, `Markdown text: ${excerpt}`].filter(Boolean).join('\n\n'),
        { path: 'markdown', line: e.line, column: e.column },
      );
    }
  }
  return result.render;
}

export const Markdown = defineComponent({
  name: 'markdown',
  props: {
    text: { type: null as unknown as PropType<unknown>, default: '' },
    inline: { type: Boolean, default: false },
    axiomLocalScope: { type: Object as PropType<Record<string, unknown>>, default: null },
  },
  setup(props) {
    let cache: unknown[] = [];
    let lastHtml: string | null = null;
    return () => {
      const text = props.text === null || props.text === undefined ? '' : String(props.text);
      const html = toHtml(text);
      if (html !== lastHtml) {
        cache = [];
        lastHtml = html;
      }
      const wrapper = props.inline ? { tag: 'span', cls: 'markdown-inline' } : { tag: 'div', cls: 'markdown' };
      const render = fragmentRender(text, html);
      if (!render) return h(wrapper.tag, { class: wrapper.cls, innerHTML: html });
      const ctx = scopeContext(props.axiomLocalScope);
      return h(wrapper.tag, { class: wrapper.cls }, [render.call(ctx, ctx, cache)]);
    };
  },
});
