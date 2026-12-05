// Code blocks (highlight.js), ```math fences and ```mermaid fences.
import hljs from 'highlight.js';
import type { MarkdownIt } from 'markdown-it';
import type { Token } from 'markdown-it';
import { applyAttrs, parseFenceInfo } from './attributes';
import { displayMathHtml } from './math';
import { attrsHtml, conversion, escapeHtml, vPre, type ConversionState } from './shared';

function withoutFinalNewline(text: string): string {
  return text.endsWith('\n') ? text.slice(0, -1) : text;
}

/** `<pre class="code-block language-x"><code class="hljs language-x">…</code></pre>` */
export function codeBlockHtml(code: string, lang: string, token: Token, state: ConversionState): string {
  const safeLang = lang.replace(/[^\w#+.-]/g, '');
  const langClass = safeLang ? `language-${safeLang}` : undefined;
  const known = !!safeLang && !!hljs.getLanguage(safeLang);
  const body = known ? hljs.highlight(code, { language: safeLang, ignoreIllegals: true }).value : escapeHtml(code);
  const codeClass = ['hljs', langClass].filter(Boolean).join(' ');
  return `<pre${attrsHtml(token, 'code-block', langClass)}${vPre(state)}><code class="${codeClass}">${body}</code></pre>\n`;
}

function mermaidHtml(source: string, token: Token, state: ConversionState): string {
  if (state.mode === 'render') {
    // The source travels as a string literal in a bound prop, so the template compiler never
    // evaluates anything inside it.
    return `<mermaid-diagram${attrsHtml(token)} :text="${escapeHtml(JSON.stringify(source))}"></mermaid-diagram>\n`;
  }
  return `<pre${attrsHtml(token, 'mermaid-src')}>${escapeHtml(source)}</pre>\n`;
}

export function codePlugin(md: MarkdownIt): void {
  md.renderer.rules.fence = (tokens, idx, _options, env) => {
    const token = tokens[idx];
    const state = conversion(env);
    const { lang, attrs } = parseFenceInfo(md.utils.unescapeAll(token.info));
    if (attrs.length) applyAttrs(token, attrs);
    const content = withoutFinalNewline(token.content);
    switch (lang.toLowerCase()) {
      case 'math':
        return displayMathHtml(content, state, token);
      case 'mermaid':
        return mermaidHtml(content, token, state);
      default:
        return codeBlockHtml(content, lang, token, state);
    }
  };
  md.renderer.rules.code_block = (tokens, idx, _options, env) =>
    codeBlockHtml(withoutFinalNewline(tokens[idx].content), '', tokens[idx], conversion(env));
}
