// Footnotes: `[^label]` calls with `[^label]: text` definitions, and inline `^[text]` footnotes.
//
// Render mode: each call becomes a `<footnote>` element holding the footnote text (the report
// styles float it into the page footnote area); adjacent calls are separated by an empty
// `<span class="footnote-call-separator">`.
// Preview mode: each call becomes a superscript number and the footnotes are listed at the end.
import type { MarkdownIt } from 'markdown-it';
import type { Env, Options, Renderer, StateBlock, StateCore, StateInline, Token } from './md-types';
import { conversion, INLINE_FOOTNOTE, perText, type ConversionState } from './shared';

const DEF_OPEN = 'axiom_footnote_def_open';
const DEF_CLOSE = 'axiom_footnote_def_close';
const CALL = 'axiom_footnote_ref';
const LIST = 'axiom_footnote_list';
const OPEN_BRACKET = 0x5b;
const CARET = 0x5e;

/** Block rule for `[^label]: text` (continuation lines indented by four spaces). */
function footnoteDefinition(state: StateBlock, startLine: number, endLine: number, silent: boolean): boolean {
  if (state.sCount[startLine] - state.blkIndent >= 4) return false;
  const start = state.bMarks[startLine] + state.tShift[startLine];
  const max = state.eMarks[startLine];
  const src = state.src;
  if (src.charCodeAt(start) !== OPEN_BRACKET || src.charCodeAt(start + 1) !== CARET) return false;
  let pos = start + 2;
  while (pos < max && src[pos] !== ']' && !/\s/.test(src[pos])) pos++;
  if (pos === start + 2 || src[pos] !== ']' || src[pos + 1] !== ':') return false;
  if (silent) return true;

  const label = src.slice(start + 2, pos);
  conversion(state.env).footnoteLabels.add(label);
  pos += 2;
  while (pos < max && (src[pos] === ' ' || src[pos] === '\t')) pos++;

  const saved = {
    bMark: state.bMarks[startLine],
    tShift: state.tShift[startLine],
    sCount: state.sCount[startLine],
    blkIndent: state.blkIndent,
    parentType: state.parentType,
  };
  const open = state.push(DEF_OPEN, '', 1);
  open.meta = { label };
  open.block = true;

  // Parse the definition body as nested blocks indented by four columns.
  state.blkIndent += 4;
  state.bMarks[startLine] = pos;
  state.tShift[startLine] = 0;
  state.sCount[startLine] = state.blkIndent;
  state.parentType = 'footnote' as typeof state.parentType;
  state.md.block.tokenize(state, startLine, endLine);

  state.blkIndent = saved.blkIndent;
  state.bMarks[startLine] = saved.bMark;
  state.tShift[startLine] = saved.tShift;
  state.sCount[startLine] = saved.sCount;
  state.parentType = saved.parentType;
  const close = state.push(DEF_CLOSE, '', -1);
  close.block = true;
  if (state.line === startLine) state.line = startLine + 1;
  return true;
}

/** For each `[^` the end of its label: the next bracket or blank. */
const labelEnds = perText((src) => {
  const ends = new Map<number, number>();
  let open: number[] = [];
  for (const m of src.matchAll(/\[\^|[\]\s]/g)) {
    if (m[0] === '[^') open.push(m.index);
    else {
      for (const start of open) ends.set(start, m.index);
      open = [];
    }
  }
  return ends;
});

/** Inline rule for `[^label]` calls of defined footnotes. */
function footnoteCall(state: StateInline, silent: boolean): boolean {
  const { src, posMax: max } = state;
  const start = state.pos;
  if (src.charCodeAt(start) !== OPEN_BRACKET || src.charCodeAt(start + 1) !== CARET) return false;
  const pos = labelEnds(state).get(start) ?? max;
  if (pos === start + 2 || pos >= max || src[pos] !== ']') return false;
  const label = src.slice(start + 2, pos);
  if (!conversion(state.env).footnoteLabels.has(label)) return false;
  if (!silent) {
    const token = state.push(CALL, '', 0);
    token.meta = { label };
  }
  state.pos = pos + 1;
  return true;
}

/** Inline rule for `^[text]`. */
function inlineFootnote(state: StateInline, silent: boolean): boolean {
  const start = state.pos;
  if (state.src.charCodeAt(start) !== CARET || state.src.charCodeAt(start + 1) !== OPEN_BRACKET) return false;
  const end = state.md.helpers.parseLinkLabel(state, start + 1);
  if (end < 0) return false;
  if (!silent) {
    const children: Token[] = [];
    state.md.inline.parse(state.src.slice(start + 2, end), state.md, state.env, children);
    const token = state.push(INLINE_FOOTNOTE, '', 0);
    token.children = children;
  }
  state.pos = end + 1;
  return true;
}

/** Moves definitions out of the token stream into the conversion state (core rule, runs last). */
export function collectFootnotes(tokens: Token[], env: Env, TokenClass: StateCore['Token']): void {
  const state = conversion(env);
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i].type !== DEF_OPEN) continue;
    let depth = 0;
    let end = i;
    for (; end < tokens.length; end++) {
      if (tokens[end].type === DEF_OPEN) depth++;
      else if (tokens[end].type === DEF_CLOSE && --depth === 0) break;
    }
    const label = tokens[i].meta?.label as string;
    const body = tokens.slice(i + 1, end);
    if (!state.footnoteDefs.has(label)) state.footnoteDefs.set(label, body);
    tokens.splice(i, end - i + 1);
    i--;
  }
  if (state.mode === 'preview') {
    const list = new TokenClass(LIST, 'section', 0);
    list.block = true;
    tokens.push(list);
  }
}

function isCall(token: Token | undefined): boolean {
  return !!token && (token.type === CALL || token.type === INLINE_FOOTNOTE);
}

/** Footnote text: a lone paragraph is rendered without its `<p>`. */
function renderBlocks(blocks: Token[], options: Options, env: Env, self: Renderer): string {
  if (blocks.length === 3 && blocks[0].type === 'paragraph_open' && blocks[1].type === 'inline') {
    return self.renderInline(blocks[1].children ?? [], options, env);
  }
  // Line breaks between block tags would show up as line breaks in the footnote area. Those in
  // code belong to the text.
  const parts = self.render(blocks, options, env).trim().split(/(?=<pre)|(?<=<\/pre>)/);
  return parts.map((part) => (part.startsWith('<pre') ? part : part.replace(/(?<=^|>)\n+(?=<|$)/g, ''))).join('');
}

/** Renders footnote text; soft line breaks inside it come out as spaces. */
function asFootnoteText(state: ConversionState, render: () => string): string {
  state.footnoteDepth++;
  try {
    return render();
  } finally {
    state.footnoteDepth--;
  }
}

function renderCall(tokens: Token[], idx: number, options: Options, env: Env, self: Renderer): string {
  const state: ConversionState = conversion(env);
  const token = tokens[idx];
  const label = token.type === CALL ? (token.meta?.label as string) : null;
  const separator = isCall(tokens[idx - 1]);

  if (state.mode === 'render') {
    let body = '';
    if (label === null) body = asFootnoteText(state, () => self.renderInline(token.children ?? [], options, env));
    else if (!state.expanding.has(label)) {
      state.expanding.add(label);
      body = asFootnoteText(state, () => renderBlocks(state.footnoteDefs.get(label) ?? [], options, env, self));
      state.expanding.delete(label);
    }
    return `${separator ? '<span class="footnote-call-separator"></span>' : ''}<footnote>${body}</footnote>`;
  }

  let number = label !== null ? state.previewNumbers.get(label) : undefined;
  if (number === undefined) {
    state.previewNotes.push(label === null ? { inline: token.children ?? [] } : { blocks: state.footnoteDefs.get(label) ?? [] });
    number = state.previewNotes.length;
    if (label !== null) state.previewNumbers.set(label, number);
  }
  return `${separator ? '<sup>,</sup>' : ''}<sup class="footnote-ref">${number}</sup>`;
}

function renderList(_tokens: Token[], _idx: number, options: Options, env: Env, self: Renderer): string {
  const state = conversion(env);
  if (!state.previewNotes.length) return '';
  const items: string[] = [];
  // Footnote text may call further footnotes, which extends the list while it is rendered.
  for (let i = 0; i < state.previewNotes.length; i++) {
    const note = state.previewNotes[i];
    const body = asFootnoteText(state, () =>
      note.inline ? self.renderInline(note.inline, options, env) : renderBlocks(note.blocks ?? [], options, env, self),
    );
    items.push(`<li>${body}</li>`);
  }
  return `<section class="footnotes"><ol class="footnotes-list">${items.join('')}</ol></section>\n`;
}

export function footnotePlugin(md: MarkdownIt): void {
  md.block.ruler.before('reference', 'axiom_footnote_def', footnoteDefinition, { alt: ['paragraph', 'reference'] });
  md.inline.ruler.before('link', 'axiom_footnote_ref', footnoteCall);
  md.inline.ruler.after('axiom_footnote_ref', 'axiom_footnote_inline', inlineFootnote);
  md.renderer.rules[CALL] = (tokens, idx, options, env, self) => renderCall(tokens, idx, options, env ?? {}, self);
  md.renderer.rules[INLINE_FOOTNOTE] = (tokens, idx, options, env, self) => renderCall(tokens, idx, options, env ?? {}, self);
  md.renderer.rules[LIST] = (tokens, idx, options, env, self) => renderList(tokens, idx, options, env ?? {}, self);
  const defaultSoftbreak = md.renderer.rules.softbreak!;
  md.renderer.rules.softbreak = (tokens, idx, options, env, self) =>
    conversion(env).footnoteDepth > 0 ? ' ' : defaultSoftbreak(tokens, idx, options, env, self);
}
