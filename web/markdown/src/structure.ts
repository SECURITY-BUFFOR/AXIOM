// Post-processing of the token stream: task lists, figures, table captions, `#id` links and
// to-do markers.
import type { StateCore, Token } from 'markdown-it';
import { findOpening, forEachInlineList, type MarkdownMode } from './shared';

type TokenClass = StateCore['Token'];

/**
 * Pattern of the to-do markers (TODO, ToDo, TO-DO, To-Do, …) that are words of their own, as in
 * the check before publishing. Global: use with matchAll/replace.
 */
export const TODO_PATTERN = /(?<![\p{L}\p{M}\p{N}_])T[Oo]-?D[Oo](?![\p{L}\p{M}\p{N}_])/gu;

const TASK_MARKER = /^\[([ xX])\](?:[ \t]+|$)/;

/** `- [ ]` / `- [x]` list items. */
export function markTaskItems(tokens: Token[], T: TokenClass): void {
  for (let i = 0; i + 2 < tokens.length; i++) {
    const item = tokens[i];
    if (item.type !== 'list_item_open' || tokens[i + 1].type !== 'paragraph_open' || tokens[i + 2].type !== 'inline') continue;
    const children = tokens[i + 2].children;
    const first = children?.[0];
    if (!children || !first || first.type !== 'text') continue;
    const match = TASK_MARKER.exec(first.content);
    if (!match) continue;

    first.content = first.content.slice(match[0].length);
    if (!first.content) children.shift();
    const checkbox = new T('axiom_task_checkbox', 'input', 0);
    checkbox.meta = { checked: match[1] !== ' ' };
    children.unshift(checkbox);
    item.attrJoin('class', 'task-list-item');

    const list = tokens[findOpeningList(tokens, i)];
    if (list && !String(list.attrGet('class') ?? '').split(' ').includes('contains-task-list')) list.attrJoin('class', 'contains-task-list');
  }
}

function findOpeningList(tokens: Token[], itemIdx: number): number {
  const level = tokens[itemIdx].level - 1;
  for (let i = itemIdx - 1; i >= 0; i--) {
    if (tokens[i].level === level && tokens[i].nesting === 1) return i;
  }
  return -1;
}

/** A paragraph holding only an image becomes a figure; the alt text becomes its caption. */
export function makeFigures(tokens: Token[], T: TokenClass): void {
  for (let i = 0; i + 2 < tokens.length; i++) {
    const open = tokens[i];
    const inline = tokens[i + 1];
    const close = tokens[i + 2];
    if (open.type !== 'paragraph_open' || inline.type !== 'inline' || close.type !== 'paragraph_close') continue;
    const content = (inline.children ?? []).filter((t) => !(t.type === 'softbreak' || (t.type === 'text' && !t.content.trim())));
    if (content.length !== 1 || content[0].type !== 'image') continue;
    const image = content[0];

    open.type = 'figure_open';
    open.tag = 'figure';
    open.hidden = false;
    close.type = 'figure_close';
    close.tag = 'figure';
    close.hidden = false;
    inline.children = [image];

    const altTokens = image.children ?? [];
    if (!altTokens.length) continue;
    const capOpen = new T('figcaption_open', 'figcaption', 1);
    const capInline = new T('inline', '', 0);
    const capClose = new T('figcaption_close', 'figcaption', -1);
    capOpen.block = capClose.block = true;
    capInline.children = [...altTokens];
    capInline.content = image.content;
    capOpen.level = capClose.level = open.level + 1;
    capInline.level = open.level + 2;
    tokens.splice(i + 2, 0, capOpen, capInline, capClose);
    i += 3;
  }
}

const CAPTION_PREFIX = /^(?:Table:[ \t]*|:[ \t]+)/;

/** A paragraph right after a table that starts with `Table:` or `: ` becomes its caption. */
export function makeTableCaptions(tokens: Token[], T: TokenClass): void {
  for (let i = 0; i + 3 < tokens.length; i++) {
    if (tokens[i].type !== 'table_close') continue;
    const para = tokens[i + 1];
    const inline = tokens[i + 2];
    if (para.type !== 'paragraph_open' || para.level !== tokens[i].level || inline.type !== 'inline') continue;
    const first = inline.children?.[0];
    if (!first || first.type !== 'text' || !CAPTION_PREFIX.test(first.content)) continue;

    first.content = first.content.replace(CAPTION_PREFIX, '');
    if (!first.content) inline.children!.shift();
    const tableIdx = findOpening(tokens, i);
    if (tableIdx < 0) continue;
    const table = tokens[tableIdx];
    // Attributes of the caption paragraph (`{#id .class}` at its end) belong to the table.
    for (const [name, value] of para.attrs ?? []) {
      if (name === 'class') table.attrJoin('class', String(value));
      else table.attrSet(name, value);
    }
    tokens.splice(i + 1, 3);
    const capOpen = new T('caption_open', 'caption', 1);
    const capClose = new T('caption_close', 'caption', -1);
    capOpen.block = capClose.block = true;
    capOpen.level = capClose.level = table.level + 1;
    inline.level = table.level + 2;
    tokens.splice(tableIdx + 1, 0, capOpen, inline, capClose);
    i += 3;
  }
}

/** Links to `#id`: class `ref`; in render mode they are rendered as `<ref>` (see index.ts). */
export function markReferences(tokens: Token[], mode: MarkdownMode, T: TokenClass): void {
  forEachInlineList(tokens, (list) => {
    for (let i = 0; i < list.length; i++) {
      const open = list[i];
      if (open.type !== 'link_open') continue;
      const href = String(open.attrGet('href') ?? '');
      if (!href.startsWith('#') || href.length < 2) continue;
      let closeIdx = i + 1;
      while (closeIdx < list.length && list[closeIdx].type !== 'link_close') closeIdx++;
      if (closeIdx >= list.length) continue;
      let target = href.slice(1);
      try {
        target = decodeURIComponent(target);
      } catch {
        // keep the raw id
      }
      open.meta = { ...(open.meta ?? {}), refTarget: target };
      list[closeIdx].meta = { ...(list[closeIdx].meta ?? {}), refTarget: target };
      if (mode === 'preview') {
        open.attrJoin('class', 'ref');
        if (closeIdx === i + 1) {
          const label = new T('text', '', 0);
          label.content = href;
          list.splice(closeIdx, 0, label);
        }
      }
    }
  });
}

/** Wraps to-do markers in text (not code, math, templates or alt text) in `axiom_todo` tokens. */
export function markTodos(tokens: Token[], T: TokenClass): void {
  forEachInlineList(tokens, (list) => {
    for (let i = 0; i < list.length; i++) {
      const t = list[i];
      if (t.type !== 'text') continue;
      const parts: Token[] = [];
      let last = 0;
      for (const m of t.content.matchAll(TODO_PATTERN)) {
        const at = m.index ?? 0;
        if (at > last) parts.push(textToken(T, t.content.slice(last, at), t.level));
        const todo = new T('axiom_todo', 'span', 0);
        todo.content = m[0];
        todo.level = t.level;
        parts.push(todo);
        last = at + m[0].length;
      }
      if (!parts.length) continue;
      if (last < t.content.length) parts.push(textToken(T, t.content.slice(last), t.level));
      list.splice(i, 1, ...parts);
      i += parts.length - 1;
    }
  });
}

function textToken(T: TokenClass, content: string, level: number): Token {
  const token = new T('text', '', 0);
  token.content = content;
  token.level = level;
  return token;
}
