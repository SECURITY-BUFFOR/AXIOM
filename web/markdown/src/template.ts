// Template expressions `{{ … }}` pass through the converter untouched, and literal text that would
// look like an expression to the report template compiler is protected in render mode.
import type { MarkdownIt } from 'markdown-it';
import type { StateInline } from 'markdown-it';
import { conversion, escapeHtml } from './shared';

const OPEN_BRACE = 0x7b;
const CLOSE_BRACE = 0x7d;

/** End index (exclusive) of a `{{ … }}` expression starting at `start`, or -1. */
function expressionEnd(src: string, start: number, max: number): number {
  if (src.charCodeAt(start) !== OPEN_BRACE || src.charCodeAt(start + 1) !== OPEN_BRACE) return -1;
  let depth = 0;
  for (let i = start + 2; i < max; i++) {
    const c = src.charCodeAt(i);
    if (c === OPEN_BRACE) depth++;
    else if (c === CLOSE_BRACE) {
      if (depth > 0) depth--;
      else if (src.charCodeAt(i + 1) === CLOSE_BRACE && i + 2 <= max) return i + 2;
    }
  }
  return -1;
}

function templateExpression(state: StateInline, silent: boolean): boolean {
  const end = expressionEnd(state.src, state.pos, state.posMax);
  if (end < 0) return false;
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
