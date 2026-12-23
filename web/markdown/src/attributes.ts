// Attribute blocks `{#id .class key=value}`.
//
// * Directly after an image or a link (no space): attributes of that image/link.
// * At the end of a heading or paragraph (after a space, or alone on the paragraph's last line):
//   attributes of that heading/paragraph (of the list item when the paragraph is hidden in a
//   tight list).
// * A paragraph that holds nothing but an attribute block: attributes of the block right before
//   it (table, list, block quote, code block, paragraph, heading…).
// * After the language of a code fence: attributes of the code block.
//
// An escaped brace (`\{`, `&#123;`) is text and never starts a block. Template directives
// (`v-…`) are not attributes: a block that has one stays text.
import type { Token } from 'markdown-it';
import { findOpening } from './shared';

export type AttrList = [string, string][];

const NAME_RE = /^(?!v-)[A-Za-z_][\w.:-]*$/i;

/** Stands in for an escaped `{` while attribute blocks are read (a noncharacter, never in text). */
const ESCAPED_BRACE = '\uFDD0';

/** Marks escaped braces; runs before markdown-it joins them with the text around them. */
export function hideEscapedBraces(list: Token[]): void {
  for (const t of list) if (t.type === 'text_special' && t.content === '{') t.content = ESCAPED_BRACE;
}

/** Puts the escaped braces back once every attribute block has been read. */
export function restoreEscapedBraces(tokens: Token[]): void {
  for (const t of tokens) {
    if (t.type === 'text') t.content = t.content.replaceAll(ESCAPED_BRACE, '{');
    for (const attr of t.attrs ?? []) attr[1] = String(attr[1]).replaceAll(ESCAPED_BRACE, '{');
    if (t.children) restoreEscapedBraces(t.children);
  }
}

/**
 * Parses an attribute block that starts with `{` at `start`. Returns the attributes and the index
 * after the closing `}`, or null when the text there is not a valid attribute block.
 */
export function parseAttrBlock(text: string, start = 0): { attrs: AttrList; end: number } | null {
  if (text[start] !== '{' || text[start + 1] === '{') return null;
  const attrs: AttrList = [];
  let i = start + 1;
  let marked = false; // at least one #id, .class or key=value
  for (;;) {
    while (text[i] === ' ' || text[i] === '\t') i++;
    if (i >= text.length) return null;
    if (text[i] === '}') break;
    const ch = text[i];
    if (ch === '#' || ch === '.') {
      let j = i + 1;
      while (j < text.length && !/[\s{}]/.test(text[j])) j++;
      const value = text.slice(i + 1, j);
      if (!value) return null;
      attrs.push([ch === '#' ? 'id' : 'class', value]);
      marked = true;
      i = j;
      continue;
    }
    let j = i;
    while (j < text.length && !/[\s{}=]/.test(text[j])) j++;
    const name = text.slice(i, j);
    if (!NAME_RE.test(name)) return null;
    i = j;
    if (text[i] !== '=') {
      attrs.push([name, '']);
      continue;
    }
    i++;
    let value: string;
    const quote = text[i];
    if (quote === '"' || quote === "'") {
      const close = text.indexOf(quote, i + 1);
      if (close < 0) return null;
      value = text.slice(i + 1, close);
      i = close + 1;
    } else {
      let k = i;
      while (k < text.length && !/[\s{}]/.test(text[k])) k++;
      value = text.slice(i, k);
      if (!value) return null;
      i = k;
    }
    attrs.push([name, value]);
    marked = true;
  }
  if (!marked) return null;
  return { attrs, end: i + 1 };
}

/** Finds an attribute block that ends the text (trailing spaces allowed). */
export function trailingAttrBlock(text: string): { attrs: AttrList; start: number } | null {
  const trimmed = text.replace(/\s+$/, '');
  if (!trimmed.endsWith('}')) return null;
  for (let at = trimmed.lastIndexOf('{'); at >= 0; at = at > 0 ? trimmed.lastIndexOf('{', at - 1) : -1) {
    const parsed = parseAttrBlock(trimmed, at);
    if (parsed && parsed.end === trimmed.length) return { attrs: parsed.attrs, start: at };
  }
  return null;
}

export function applyAttrs(token: Token, attrs: AttrList): void {
  for (const [name, value] of attrs) {
    if (name === 'class') token.attrJoin('class', value);
    else token.attrSet(name, value);
  }
}

/** Attribute blocks directly after images and links. */
export function applyInlineAttrs(list: Token[]): void {
  for (let i = 0; i < list.length - 1; i++) {
    const t = list[i];
    if (t.type !== 'image' && t.type !== 'link_close') continue;
    const next = list[i + 1];
    if (next.type !== 'text') continue;
    const parsed = parseAttrBlock(next.content, 0);
    if (!parsed) continue;
    let target: Token | null = t;
    if (t.type === 'link_close') {
      target = null;
      for (let j = i - 1; j >= 0; j--) {
        if (list[j].type === 'link_open') {
          target = list[j];
          break;
        }
      }
    }
    if (!target) continue;
    applyAttrs(target, parsed.attrs);
    const rest = next.content.slice(parsed.end);
    if (rest) {
      const copy = Object.assign(Object.create(Object.getPrototypeOf(next)), next) as Token;
      copy.content = rest;
      list[i + 1] = copy;
    } else {
      list.splice(i + 1, 1);
    }
  }
}

/** Removes an attribute block that ends the inline content and returns its attributes. */
function takeTrailingAttrs(inline: Token): AttrList | null {
  const children = inline.children;
  if (!children?.length) return null;
  const lastIdx = children.length - 1;
  const last = children[lastIdx];
  if (last.type !== 'text') return null;
  const found = trailingAttrBlock(last.content);
  if (!found) return null;
  const before = last.content.slice(0, found.start);
  const startsLine = lastIdx === 0 || children[lastIdx - 1].type === 'softbreak';
  if (before ? !/\s$/.test(before) : !startsLine) return null;

  const kept = before.replace(/\s+$/, '');
  if (kept) {
    const copy = Object.assign(Object.create(Object.getPrototypeOf(last)), last) as Token;
    copy.content = kept;
    children[lastIdx] = copy;
  } else {
    children.pop();
    if (children.length && children[children.length - 1].type === 'softbreak') children.pop();
  }
  const inSource = trailingAttrBlock(inline.content);
  if (inSource) inline.content = inline.content.slice(0, inSource.start).replace(/\s+$/, '');
  return found.attrs;
}

const STANDALONE_TARGETS = new Set(['fence', 'code_block', 'hr', 'axiom_math_block']);

/** The block that ends right before index `idx` at the same level, or null. */
function previousBlock(tokens: Token[], idx: number): Token | null {
  const prev = tokens[idx - 1];
  const level = tokens[idx].level;
  if (!prev || prev.level !== level) return null;
  if (prev.nesting === 0) return STANDALONE_TARGETS.has(prev.type) ? prev : null;
  if (prev.nesting !== -1 || prev.type.startsWith('axiom_footnote')) return null;
  const open = findOpening(tokens, idx - 1);
  return open >= 0 ? tokens[open] : null;
}

/** The list item that holds the token at `idx` (for hidden paragraphs in tight lists). */
function enclosingListItem(tokens: Token[], idx: number): Token | null {
  const level = tokens[idx].level - 1;
  for (let i = idx - 1; i >= 0; i--) {
    if (tokens[i].level === level && tokens[i].nesting === 1) return tokens[i].type === 'list_item_open' ? tokens[i] : null;
  }
  return null;
}

/** Heading, paragraph and stand-alone attribute blocks. */
export function applyBlockAttrs(tokens: Token[]): void {
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i];
    const inline = tokens[i + 1];
    if (!inline || inline.type !== 'inline') continue;

    if (t.type === 'heading_open') {
      const attrs = takeTrailingAttrs(inline);
      if (attrs) applyAttrs(t, attrs);
      continue;
    }
    if (t.type !== 'paragraph_open') continue;

    const children = inline.children ?? [];
    if (children.length === 1 && children[0].type === 'text') {
      const whole = children[0].content.trim();
      const parsed = whole.startsWith('{') ? parseAttrBlock(whole, 0) : null;
      if (parsed && parsed.end === whole.length) {
        const target = previousBlock(tokens, i);
        if (target) {
          applyAttrs(target, parsed.attrs);
          tokens.splice(i, 3);
          i--;
          continue;
        }
      }
    }
    const attrs = takeTrailingAttrs(inline);
    if (!attrs) continue;
    const target = t.hidden ? enclosingListItem(tokens, i) : t;
    if (target) applyAttrs(target, attrs);
  }
}

/** Splits a fence info string into the language and the attributes that follow it. */
export function parseFenceInfo(info: string): { lang: string; attrs: AttrList } {
  const trimmed = info.trim();
  const brace = trimmed.indexOf('{');
  const head = brace >= 0 ? trimmed.slice(0, brace).trim() : trimmed;
  let attrs: AttrList = [];
  if (brace >= 0) {
    const parsed = parseAttrBlock(trimmed, brace);
    if (parsed) attrs = parsed.attrs;
  }
  const lang = head.split(/\s+/)[0] ?? '';
  return { lang, attrs };
}
