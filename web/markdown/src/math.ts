// Math: `$…$` inline, `$$` fenced display blocks and ```math fences, rendered with KaTeX.
import katex from 'katex';
import type { MarkdownIt } from 'markdown-it';
import type { StateBlock, StateInline, Token } from 'markdown-it';
import { attrsHtml, conversion, escapeHtml, rememberedSearch, vPre, type ConversionState } from './shared';

const DOLLAR = 0x24;
const BACKSLASH = 0x5c;

function isSpace(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d;
}
function isDigit(code: number): boolean {
  return code >= 0x30 && code <= 0x39;
}

/** KaTeX HTML for `tex`; invalid input gives KaTeX's error output with the message as tooltip. */
export function renderTex(tex: string, displayMode: boolean): string {
  try {
    return katex.renderToString(tex, { displayMode, throwOnError: false, output: 'html', strict: 'ignore' });
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    return `<span class="katex-error" title="${escapeHtml(message)}">${escapeHtml(tex)}</span>`;
  }
}

export function displayMathHtml(tex: string, state: ConversionState, token: Token | null): string {
  return `<div${attrsHtml(token, 'math-display')}${vPre(state)}>${renderTex(tex, true)}</div>\n`;
}

const nextDoubleDollar = rememberedSearch((src, from) => src.indexOf('$$', from));

/** The next `$` that can end a formula: no space before it, no digit after it. */
const nextClosingDollar = rememberedSearch((src, from) => {
  for (let i = src.indexOf('$', from); i >= 0; i = src.indexOf('$', i + 1)) {
    const before = src.charCodeAt(i - 1);
    if (before !== BACKSLASH && !isSpace(before) && !isDigit(src.charCodeAt(i + 1))) return i;
  }
  return -1;
});

function mathInline(state: StateInline, silent: boolean): boolean {
  const { src, posMax: max } = state;
  const start = state.pos;
  if (src.charCodeAt(start) !== DOLLAR) return false;

  // `$$…$$` inside a paragraph: display style, kept inline.
  if (src.charCodeAt(start + 1) === DOLLAR) {
    const close = nextDoubleDollar(state, start + 2);
    if (close < 0 || close + 2 > max || !src.slice(start + 2, close).trim()) return false;
    if (!silent) {
      const token = state.push('axiom_math_inline', '', 0);
      token.content = src.slice(start + 2, close);
      token.meta = { display: true };
    }
    state.pos = close + 2;
    return true;
  }

  // `$…$`: no space after the opening either.
  if (start + 1 >= max || isSpace(src.charCodeAt(start + 1))) return false;
  const close = nextClosingDollar(state, start + 1);
  if (close < 0 || close >= max) return false;
  if (!silent) {
    const token = state.push('axiom_math_inline', '', 0);
    token.content = src.slice(start + 1, close);
    token.meta = { display: false };
  }
  state.pos = close + 1;
  return true;
}

function lineText(state: StateBlock, line: number): string {
  return state.src.slice(state.bMarks[line] + state.tShift[line], state.eMarks[line]);
}

function mathBlock(state: StateBlock, startLine: number, endLine: number, silent: boolean): boolean {
  if (state.sCount[startLine] - state.blkIndent >= 4) return false;
  if (lineText(state, startLine).trim() !== '$$') return false;

  let closeLine = -1;
  for (let line = startLine + 1; line < endLine; line++) {
    const text = lineText(state, line);
    if (text.length && state.sCount[line] < state.blkIndent) break;
    if (text.trim() === '$$' && state.sCount[line] - state.blkIndent < 4) {
      closeLine = line;
      break;
    }
  }
  if (closeLine < 0) return false;
  if (silent) return true;

  const token = state.push('axiom_math_block', 'div', 0);
  token.block = true;
  token.content = state.getLines(startLine + 1, closeLine, state.sCount[startLine], false);
  token.map = [startLine, closeLine + 1];
  token.markup = '$$';
  state.line = closeLine + 1;
  return true;
}

export function mathPlugin(md: MarkdownIt): void {
  md.inline.ruler.before('escape', 'axiom_math_inline', mathInline);
  md.block.ruler.before('fence', 'axiom_math_block', mathBlock, { alt: ['paragraph', 'reference', 'blockquote', 'list'] });

  md.renderer.rules.axiom_math_inline = (tokens, idx, _options, env) => {
    const token = tokens[idx];
    const state = conversion(env);
    const display = !!token.meta?.display;
    const cls = display ? 'math-inline math-inline-display' : 'math-inline';
    return `<span class="${cls}"${vPre(state)}>${renderTex(token.content, display)}</span>`;
  };
  md.renderer.rules.axiom_math_block = (tokens, idx, _options, env) =>
    displayMathHtml(tokens[idx].content, conversion(env), tokens[idx]);
}
