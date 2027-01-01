// <markdown :text="…" /> or <markdown>…</markdown>: markdown (S03, render mode) compiled as a
// template fragment in the template scope.
import { markdownToHtml } from '@axiom/markdown';
import { defineComponent, h, onErrorCaptured, ref, type ComponentInternalInstance, type PropType } from 'vue';
import { compileFragment, type CompiledRender } from '../compiler';
import { job } from '../context';
import { errorText } from '../messages';
import { placeOf } from '../places';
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

const AS_IT_IS = 'To show {{ … }} or <…> as it is written, put it in backticks.';

const reported = new Set<string>();

function excerpt(text: string): string {
  return text.length > 200 ? `${text.slice(0, 200)}…` : text;
}

/** Render function for the markdown text, or null (with an error message) when it does not compile. */
function fragmentRender(text: string, html: string): CompiledRender | null {
  const result = compileFragment(html);
  if (!result.render && !reported.has(html)) {
    reported.add(html);
    for (const e of result.errors) {
      const details = [e.message, e.frame, `Markdown text: ${excerpt(text)}`, AS_IT_IS].filter(Boolean).join('\n\n');
      job().log.error('Markdown compilation error', details, placeOf(text));
    }
  }
  return result.render;
}

/** The first few `{{ … }}` in a text. */
function expressions(text: string): string[] {
  const found: string[] = [];
  let end = 0;
  while (found.length < 5) {
    const start = text.indexOf('{{', end);
    end = text.indexOf('}}', start) + 2;
    if (start < 0 || end < 2) break;
    found.push(text.slice(start, Math.min(end, start + 100)));
  }
  return found;
}

function reportFailure(err: unknown, text: string): void {
  const details = [errorText(err), `In the text: ${expressions(text).join(', ') || excerpt(text)}`, AS_IT_IS].join('\n\n');
  job().log.error('Template expression in a text failed', details, placeOf(text));
}

/** The markdown text that `instance` belongs to, if any. */
export function textAround(instance: ComponentInternalInstance | null): string | null {
  for (let i = instance; i; i = i.parent) if (i.type === Markdown) return asText(i.props.text);
  return null;
}

function asText(value: unknown): string {
  return value === null || value === undefined ? '' : String(value);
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
    // A component of its own, so that a fault in an expression ends only this part.
    const Evaluated = defineComponent({
      name: 'markdown-text',
      props: { html: { type: String, required: true }, render: { type: Function as PropType<CompiledRender>, required: true } },
      setup: (own) => () => {
        if (own.html !== lastHtml) {
          cache = [];
          lastHtml = own.html;
        }
        const ctx = scopeContext(props.axiomLocalScope);
        return own.render.call(ctx, ctx, cache);
      },
    });
    const failed = ref<string | null>(null);
    onErrorCaptured((err) => {
      const text = asText(props.text);
      failed.value = text;
      reportFailure(err, text);
      return false;
    });
    return () => {
      const text = asText(props.text);
      const html = toHtml(text);
      const wrapper = props.inline ? { tag: 'span', cls: 'markdown-inline' } : { tag: 'div', cls: 'markdown' };
      const render = failed.value === text ? null : fragmentRender(text, html);
      if (!render) return h(wrapper.tag, { class: wrapper.cls, innerHTML: html });
      return h(wrapper.tag, { class: wrapper.cls }, [h(Evaluated, { html, render })]);
    };
  },
});
