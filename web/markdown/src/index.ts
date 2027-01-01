// AXIOM markdown dialect: CommonMark + GitHub extensions + the AXIOM extensions (attributes,
// footnotes, task lists, figures, table captions, math, mermaid, highlighted code, template
// expressions, to-do markers, `#id` references).
//
// One converter, two modes:
// * `render`  – output is compiled as a Vue template fragment by the report renderer; content
//               that must never be evaluated (code, math, mermaid sources) is protected.
// * `preview` – output is shown in the web app after sanitising; no Vue semantics.
import MarkdownItFactory from 'markdown-it';
import type { MarkdownIt, StateCore, Token } from 'markdown-it';
import { applyBlockAttrs, applyInlineAttrs, hideEscapedBraces, restoreEscapedBraces } from './attributes';
import { codePlugin } from './code';
import { collectFootnotes, footnotePlugin } from './footnotes';
import { mathPlugin } from './math';
import { attrsHtml, conversion, escapeHtml, forEachInlineList, newEnv, type MarkdownMode, type UrlResolver } from './shared';
import { makeFigures, makeTableCaptions, markReferences, markTaskItems, markTodos, TODO_PATTERN } from './structure';
import { templatePlugin } from './template';

export type { MarkdownMode, UrlResolver } from './shared';
export { TODO_PATTERN } from './structure';
export { parseAttrBlock } from './attributes';

export interface MarkdownOptions {
  mode: MarkdownMode;
  /** Preview mode: rewrites image and link URLs (for example to the project's image endpoint). */
  resolveUrl?: UrlResolver;
}

/** Source of the to-do pattern, for consumers that build their own RegExp. */
export const TODO_PATTERN_SOURCE = TODO_PATTERN.source;

/** Character ranges of the to-do markers in plain text. */
export function findTodoMarkers(text: string): { from: number; to: number }[] {
  return Array.from(text.matchAll(TODO_PATTERN), (m) => ({ from: m.index ?? 0, to: (m.index ?? 0) + m[0].length }));
}

/**
 * Resolver for preview mode: project-relative image and file URLs (`/images/…`, `/files/…`) are
 * prefixed with `base` (for example `/api/v1/pentestprojects/<id>`).
 */
export function projectUrlResolver(base: string): UrlResolver {
  const prefix = base.replace(/\/+$/, '');
  return (url) => (/^\/(images|files)\//.test(url) ? `${prefix}${url}` : url);
}

// GitHub-style autolinks: URLs with a scheme, `www.` hosts and e-mail addresses. Bare host names
// such as `example.com` stay text.
const AUTOLINK_TEXT = /^(?:[a-z][a-z0-9+.-]*:\/\/|www\.|mailto:)|^[^\s@]+@[^\s@]+$/i;

function dropBareHostLinks(list: Token[]): void {
  for (let i = 0; i + 2 < list.length; i++) {
    const open = list[i];
    if (open.type !== 'link_open' || open.markup !== 'linkify' || list[i + 2].type !== 'link_close') continue;
    if (AUTOLINK_TEXT.test(list[i + 1].content)) continue;
    list.splice(i, 3, list[i + 1]);
  }
}

function postProcess(state: StateCore): void {
  const { tokens, Token: T } = state;
  const mode = conversion(state.env).mode;
  forEachInlineList(tokens, dropBareHostLinks);
  forEachInlineList(tokens, applyInlineAttrs);
  applyBlockAttrs(tokens);
  restoreEscapedBraces(tokens);
  markTaskItems(tokens, T);
  makeFigures(tokens, T);
  makeTableCaptions(tokens, T);
  markReferences(tokens, mode, T);
  markTodos(tokens, T);
  collectFootnotes(tokens, state.env, T);
}

// The name of a file of the project up to its extension, and what may stand behind an address.
const FILE_ADDRESS = /^\/(?:images|files)\/name\/(?:(?!\]\()[^\n]){1,300}?\.\w{1,10}(?=\s*\)|\s+["'(])/;
const END_OF_LINK = /^\s*(?:\)|(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\))\s*\))/;

/** Names of files may have blanks and brackets, which otherwise end the address of a link. */
function allowFileNames(md: MarkdownIt): void {
  const { parseLinkDestination } = md.helpers;
  md.helpers.parseLinkDestination = (src, start, max) => {
    const plain = parseLinkDestination(src, start, max);
    const ahead = (from: number) => src.slice(from, Math.min(max, from + 500));
    if (plain.ok && END_OF_LINK.test(ahead(plain.pos))) return plain;
    const name = FILE_ADDRESS.exec(ahead(start))?.[0];
    return name === undefined ? plain : { ...plain, ok: true, pos: start + name.length, str: name };
  };
}

function createParser(): MarkdownIt {
  const md = new MarkdownItFactory('default', { html: true, linkify: true, typographer: false });
  md.linkify.set({ fuzzyLink: true, fuzzyEmail: true });
  allowFileNames(md);

  md.use(templatePlugin).use(mathPlugin).use(footnotePlugin).use(codePlugin);
  md.core.ruler.before('text_join', 'axiom_escaped_braces', (state) => forEachInlineList(state.tokens, hideEscapedBraces));
  md.core.ruler.push('axiom_post', postProcess);

  const rules = md.renderer.rules;
  rules.axiom_todo = (tokens, idx) => `<span class="todo">${escapeHtml(tokens[idx].content)}</span>`;
  rules.axiom_task_checkbox = (tokens, idx) =>
    `<input type="checkbox" class="task-list-item-checkbox" disabled${tokens[idx].meta?.checked ? ' checked' : ''}> `;

  const defaultImage = rules.image!;
  rules.image = (tokens, idx, options, env, self) => {
    const { mode, resolveUrl } = conversion(env);
    const token = tokens[idx];
    if (mode === 'preview' && resolveUrl) token.attrSet('src', resolveUrl(String(token.attrGet('src') ?? ''), 'image'));
    return defaultImage(tokens, idx, options, env, self);
  };

  rules.link_open = (tokens, idx, options, env, self) => {
    const { mode, resolveUrl } = conversion(env);
    const token = tokens[idx];
    const target = token.meta?.refTarget as string | undefined;
    if (mode === 'render' && target !== undefined) {
      const attrs = (token.attrs ?? []).filter(([name]) => name !== 'href');
      return `<ref to="${escapeHtml(target)}"${attrsHtml({ attrs })}>`;
    }
    if (mode === 'preview' && resolveUrl && target === undefined) {
      token.attrSet('href', resolveUrl(String(token.attrGet('href') ?? ''), 'link'));
    }
    return self.renderToken(tokens, idx, options);
  };
  rules.link_close = (tokens, idx, options, env, self) => {
    if (conversion(env).mode === 'render' && tokens[idx].meta?.refTarget !== undefined) return '</ref>';
    return self.renderToken(tokens, idx, options);
  };
  return md;
}

let parser: MarkdownIt | null = null;

/** Converts markdown to HTML in the given mode. */
export function markdownToHtml(markdownText: string, options: MarkdownOptions): string {
  parser ??= createParser();
  return parser.render(markdownText ?? '', newEnv(options.mode, options.resolveUrl));
}
