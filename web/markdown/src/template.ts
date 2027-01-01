// Template expressions `{{ … }}` pass through the converter untouched, and literal text that would
// look like an expression to the report template compiler is protected in render mode.
import type { MarkdownIt } from 'markdown-it';
import type { StateInline } from 'markdown-it';
import { conversion, escapeHtml } from './shared';

const OPEN_BRACE = 0x7b;
const CLOSE_BRACE = 0x7d;

/**
 * The end (exclusive) of every `{{ … }}` by its start. Braces inside an expression are counted, so
 * that `{{ {a: {}} }}` ends at the last two. All ends come from one pass over the text from its
 * end: a text can have any number of `{{` without an end.
 */
function expressionEnds(src: string): Map<number, number> {
  const at: number[] = [];
  const depth: number[] = [];
  let open = 0;
  for (let i = 0; i < src.length; i++) {
    const c = src.charCodeAt(i);
    if (c !== OPEN_BRACE && c !== CLOSE_BRACE) continue;
    at.push(i);
    depth.push(open);
    open += c === OPEN_BRACE ? 1 : -1;
  }
  const ends = new Map<number, number>();
  // Where an expression ends whose text begins at a brace: there, or where it ends from the next
  // brace on that is not deeper. Deeper braces ahead are dropped, so each is looked at once.
  const endFrom = new Array<number>(at.length + 1).fill(-1);
  const ahead: number[] = [];
  for (let k = at.length - 1; k >= 0; k--) {
    while (ahead.length && depth[ahead[ahead.length - 1]] > depth[k]) ahead.pop();
    const i = at[k];
    const ending = src.charCodeAt(i) === CLOSE_BRACE && src.charCodeAt(i + 1) === CLOSE_BRACE;
    endFrom[k] = ending ? i + 2 : ahead.length ? endFrom[ahead[ahead.length - 1]] : -1;
    ahead.push(k);
    const starts = src.charCodeAt(i) === OPEN_BRACE && src.charCodeAt(i + 1) === OPEN_BRACE;
    if (starts && endFrom[k + 2] > 0) ends.set(i, endFrom[k + 2]);
  }
  return ends;
}

const known = new WeakMap<StateInline, Map<number, number>>();

function templateExpression(state: StateInline, silent: boolean): boolean {
  if (state.src.charCodeAt(state.pos) !== OPEN_BRACE || state.src.charCodeAt(state.pos + 1) !== OPEN_BRACE) return false;
  let ends = known.get(state);
  if (!ends) known.set(state, (ends = expressionEnds(state.src)));
  const end = ends.get(state.pos);
  if (end === undefined || end > state.posMax) return false;
  if (!silent) {
    const token = state.push('axiom_template', '', 0);
    token.content = state.src.slice(state.pos, end);
  }
  state.pos = end;
  return true;
}

export function templatePlugin(md: MarkdownIt): void {
  md.inline.ruler.before('text', 'axiom_template', templateExpression);

  md.renderer.rules.axiom_template = (tokens, idx, _options, env) => {
    const content = tokens[idx].content;
    if (conversion(env).mode === 'render') return content;
    return `<span class="template-variable">${escapeHtml(content)}</span>`;
  };

  // Text that contains `{{` without being an expression (for example escaped braces) must stay
  // literal in the report: mark it so the template compiler skips it.
  md.renderer.rules.text = (tokens, idx, _options, env) => {
    const html = escapeHtml(tokens[idx].content);
    if (conversion(env).mode === 'render' && tokens[idx].content.includes('{{')) return `<span v-pre>${html}</span>`;
    return html;
  };

  // Inline code never takes part in templating.
  md.renderer.rules.code_inline = (tokens, idx, _options, env, self) => {
    const vpre = conversion(env).mode === 'render' ? ' v-pre' : '';
    return `<code${self.renderAttrs(tokens[idx])}${vpre}>${escapeHtml(tokens[idx].content)}</code>`;
  };
}
