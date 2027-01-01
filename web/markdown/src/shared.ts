// Shared types and small helpers used by the individual dialect extensions.
import type { Env, StateInline, Token } from 'markdown-it';

export type MarkdownMode = 'render' | 'preview';

/** Rewrites a URL found in the text (preview mode); `kind` tells where it came from. */
export type UrlResolver = (url: string, kind: 'image' | 'link') => string;

/** A footnote as collected while converting one text. */
export interface FootnoteBody {
  /** Block tokens of a `[^label]: …` definition. */
  blocks?: Token[];
  /** Inline tokens of a `^[…]` footnote. */
  inline?: Token[];
}

/** Per-conversion state, kept in markdown-it's `env` object. */
export interface ConversionState {
  mode: MarkdownMode;
  resolveUrl?: UrlResolver;
  /** Labels of footnote definitions seen by the block parser. */
  footnoteLabels: Set<string>;
  /** Footnote definitions by label (first definition wins). */
  footnoteDefs: Map<string, Token[]>;
  /** Preview mode: footnotes in the order of their first call, numbered from 1. */
  previewNotes: FootnoteBody[];
  previewNumbers: Map<string, number>;
  /** Labels currently being expanded (guards against a footnote that cites itself). */
  expanding: Set<string>;
  /** Depth of footnote text being rendered (soft line breaks become spaces there). */
  footnoteDepth: number;
}

const STATE_KEY = 'axiomMarkdown';

export function newEnv(mode: MarkdownMode, resolveUrl?: UrlResolver): Env {
  const state: ConversionState = {
    mode,
    resolveUrl,
    footnoteLabels: new Set(),
    footnoteDefs: new Map(),
    previewNotes: [],
    previewNumbers: new Map(),
    expanding: new Set(),
    footnoteDepth: 0,
  };
  return { [STATE_KEY]: state };
}

/** The conversion state; a conversion started without `newEnv` gets a default render-mode state. */
export function conversion(env: Env | undefined): ConversionState {
  const holder = (env ?? {}) as Env;
  let state = holder[STATE_KEY] as ConversionState | undefined;
  if (!state) {
    state = (newEnv('render')[STATE_KEY] as ConversionState);
    holder[STATE_KEY] = state;
  }
  return state;
}

const HTML_ESCAPES: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' };

export function escapeHtml(text: string): string {
  return text.replace(/[&<>"]/g, (c) => HTML_ESCAPES[c]);
}

/** Token type of an inline `^[…]` footnote (its content is in `children`). */
export const INLINE_FOOTNOTE = 'axiom_footnote_inline';

/**
 * Calls `fn` for every list of inline tokens in the stream: the children of each `inline`
 * token and the content of inline footnotes. Image alt text is not visited.
 */
export function forEachInlineList(tokens: Token[], fn: (list: Token[]) => void): void {
  const visit = (list: Token[]) => {
    fn(list);
    for (const t of list) if (t.type === INLINE_FOOTNOTE && t.children) visit(t.children);
  };
  for (const t of tokens) if (t.type === 'inline' && t.children) visit(t.children);
}

/** Index of the opening token that matches the closing token at `closeIdx`. */
export function findOpening(tokens: Token[], closeIdx: number): number {
  const close = tokens[closeIdx];
  for (let i = closeIdx - 1; i >= 0; i--) {
    if (tokens[i].nesting === 1 && tokens[i].level === close.level) return i;
  }
  return -1;
}

/** Attributes of a token as an HTML attribute string, with extra classes merged into `class`. */
export function attrsHtml(token: Pick<Token, 'attrs'> | null, ...classes: (string | false | undefined)[]): string {
  const extra = classes.filter(Boolean) as string[];
  const attrs: [string, string][] = (token?.attrs ?? []).map(([k, v]) => [k, String(v)]);
  if (extra.length) {
    const existing = attrs.find(([k]) => k === 'class');
    if (existing) existing[1] = [...extra, existing[1]].join(' ');
    else attrs.unshift(['class', extra.join(' ')]);
  }
  return attrs.map(([k, v]) => ` ${k}="${escapeHtml(v)}"`).join('');
}

/** `v-pre` marker for content the report template compiler must not evaluate. */
export function vPre(state: ConversionState): string {
  return state.mode === 'render' ? ' v-pre' : '';
}

/**
 * A search for a closing mark that remembers what it found. A text can have any number of opening
 * marks without a closing one, and each of them would search the rest of the text again.
 */
export function rememberedSearch(find: (src: string, from: number) => number): (state: StateInline, from: number) => number {
  const last = new WeakMap<StateInline, { from: number; found: number }>();
  return (state, from) => {
    let result = last.get(state);
    if (!result || from < result.from || (result.found >= 0 && from > result.found)) {
      result = { from, found: find(state.src, from) };
      last.set(state, result);
    }
    return result.found;
  };
}
