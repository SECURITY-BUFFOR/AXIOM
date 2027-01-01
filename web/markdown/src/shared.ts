// Shared types and small helpers used by the individual dialect extensions.
import type { Env, StateInline, Token } from 'markdown-it';

export type MarkdownMode = 'render' | 'preview';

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

export function newEnv(mode: MarkdownMode): Env {
  const state: ConversionState = {
    mode,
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

/** Something worked out once for the text of an inline parser, however often it is asked for. */
export function perText<T>(work: (src: string) => T): (state: StateInline) => T {
  const done = new WeakMap<StateInline, { value: T }>();
  return (state) => {
    let result = done.get(state);
    if (!result) done.set(state, (result = { value: work(state.src) }));
    return result.value;
  };
}

/** Where the code spans end that begin with a run of backticks, by the position of the run. */
const codeSpanEnds = perText((src) => {
  const ends = new Map<number, number>();
  const next = new Map<number, number>(); // the next run by its length
  for (const run of Array.from(src.matchAll(/`+/g)).reverse()) {
    const length = run[0].length;
    const close = next.get(length);
    if (close !== undefined) ends.set(run.index, close + length);
    next.set(length, run.index);
  }
  return ends;
});

/**
 * A search for the next closing mark (`closes` says whether one begins at a position) outside of
 * code spans, or -1. It remembers what it found: a text can have any number of opening marks
 * without a closing one, and each of them would search the rest of the text again.
 */
export function closingMark(mark: string, closes: (src: string, at: number) => boolean): (state: StateInline, from: number) => number {
  const candidates = new RegExp(`\\${mark}|\`+`, 'g');
  const search = (state: StateInline, from: number): number => {
    candidates.lastIndex = from;
    for (let m = candidates.exec(state.src); m; m = candidates.exec(state.src)) {
      if (m[0] === mark && closes(state.src, m.index)) return m.index;
      if (m[0] !== mark) candidates.lastIndex = codeSpanEnds(state).get(m.index) ?? candidates.lastIndex;
    }
    return -1;
  };
  const last = new WeakMap<StateInline, { from: number; found: number }>();
  return (state, from) => {
    let result = last.get(state);
    if (!result || from < result.from || (result.found >= 0 && from > result.found)) {
      result = { from, found: search(state, from) };
      last.set(state, result);
    }
    return result.found;
  };
}
