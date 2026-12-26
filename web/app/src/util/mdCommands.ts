// Markdown formatting commands for the CodeMirror 6 editor (toolbar buttons and shortcuts).
// Each command takes the editor view, edits the document as one undoable step and returns
// whether it did anything (the CodeMirror command convention).
import { EditorSelection, type ChangeSpec, type SelectionRange } from '@codemirror/state';
import type { EditorView } from '@codemirror/view';

/** Fenced code block; the cursor goes to the empty line inside (offset 4). */
export const CODE_BLOCK = '```\n\n```';

/** Two-column table; offset 2 selects the first header cell. */
export const TABLE_TEMPLATE = '| Column 1 | Column 2 |\n| -------- | -------- |\n| Cell     | Cell     |';

function canEdit(view: EditorView): boolean {
  return !view.state.readOnly;
}

function finish(view: EditorView): true {
  view.focus();
  return true;
}

const WORD_CHAR = /[\p{L}\p{N}_'-]/u;

/** The word around an empty cursor, or the cursor itself when it is not inside a word. */
function wordAt(view: EditorView, pos: number): { from: number; to: number } {
  const line = view.state.doc.lineAt(pos);
  let from = pos;
  let to = pos;
  while (from > line.from && WORD_CHAR.test(line.text[from - line.from - 1])) from--;
  while (to < line.to && WORD_CHAR.test(line.text[to - line.from])) to++;
  return { from, to };
}

/**
 * Wraps each selection in `before`…`after` (bold `**`, italic `_`, code `` ` ``, footnote `^[`…`]`),
 * or removes the markers when the selection is already wrapped. An empty cursor inside a word
 * wraps that word; elsewhere the markers are inserted with the cursor between them.
 */
export function toggleWrap(view: EditorView, before: string, after: string = before): boolean {
  if (!canEdit(view)) return false;
  const { state } = view;
  const doc = state.doc;
  const tx = state.changeByRange((range: SelectionRange) => {
    let { from, to } = range;
    if (range.empty) ({ from, to } = wordAt(view, range.head));

    const selected = doc.sliceString(from, to);
    // Markers just outside the selection: `**|text|**`.
    if (doc.sliceString(from - before.length, from) === before && doc.sliceString(to, to + after.length) === after && from - before.length >= 0) {
      return {
        changes: [
          { from: from - before.length, to: from, insert: '' },
          { from: to, to: to + after.length, insert: '' },
        ],
        range: EditorSelection.range(from - before.length, to - before.length),
      };
    }
    // Markers inside the selection: `|**text**|`.
    if (selected.length >= before.length + after.length && selected.startsWith(before) && selected.endsWith(after)) {
      const inner = selected.slice(before.length, selected.length - after.length);
      return { changes: { from, to, insert: inner }, range: EditorSelection.range(from, from + inner.length) };
    }
    if (from === to) {
      return { changes: { from, insert: before + after }, range: EditorSelection.cursor(from + before.length) };
    }
    const keepCursor = range.empty;
    return {
      changes: [
        { from, insert: before },
        { from: to, insert: after },
      ],
      range: keepCursor
        ? EditorSelection.cursor(range.head + before.length)
        : EditorSelection.range(from + before.length, to + before.length),
    };
  });
  view.dispatch(state.update(tx, { scrollIntoView: true, userEvent: 'input.format' }));
  return finish(view);
}

// Line prefixes the list/quote commands recognise.
const TASK_RE = /^(\s*)[-*+] \[[ xX]\] /;
const BULLET_RE = /^(\s*)[-*+] (?!\[[ xX]\] )/;
const NUMBER_RE = /^(\s*)\d+[.)] /;
const QUOTE_RE = /^(\s*)> ?/;

function prefixPattern(prefix: string, numbered: boolean): RegExp {
  if (numbered) return NUMBER_RE;
  if (/^[-*+] \[[ xX]\] $/.test(prefix)) return TASK_RE;
  if (/^[-*+] $/.test(prefix)) return BULLET_RE;
  if (/^> ?$/.test(prefix)) return QUOTE_RE;
  const escaped = prefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`^(\\s*)${escaped}`);
}

const isListPattern = (re: RegExp) => re === TASK_RE || re === BULLET_RE || re === NUMBER_RE;

/**
 * Toggles a line prefix on every line touched by the selection: bullet (`- `), task (`- [ ] `),
 * quote (`> `) or, with `numbered`, `1. `, `2. `, …. When every non-empty line already has the
 * prefix it is removed; otherwise it is added, replacing another list marker on the line.
 */
export function toggleLinePrefix(view: EditorView, prefix: string, numbered = false): boolean {
  if (!canEdit(view)) return false;
  const { state } = view;
  const doc = state.doc;
  const pattern = prefixPattern(prefix, numbered);

  const lineNumbers = new Set<number>();
  for (const r of state.selection.ranges) {
    const first = doc.lineAt(r.from).number;
    // A selection that ends at the start of a line does not include that line.
    const lastLine = doc.lineAt(r.to);
    const last = r.to > r.from && lastLine.from === r.to ? lastLine.number - 1 : lastLine.number;
    for (let n = first; n <= Math.max(first, last); n++) lineNumbers.add(n);
  }
  const lines = [...lineNumbers].sort((a, b) => a - b).map((n) => doc.line(n));
  const content = lines.length > 1 ? lines.filter((l) => l.text.trim()) : lines;
  if (!content.length) return false;

  const remove = content.every((l) => pattern.test(l.text));
  const changes: ChangeSpec[] = [];
  let counter = 1;
  for (const line of content) {
    if (remove) {
      const m = pattern.exec(line.text)!;
      changes.push({ from: line.from + m[1].length, to: line.from + m[0].length, insert: '' });
      continue;
    }
    const insert = numbered ? `${counter++}. ` : prefix;
    // Switching between list kinds replaces the old marker instead of stacking markers.
    const existing = isListPattern(pattern) ? [TASK_RE, BULLET_RE, NUMBER_RE].map((re) => re.exec(line.text)).find(Boolean) : null;
    const indent = /^\s*/.exec(line.text)![0].length;
    if (existing) changes.push({ from: line.from + existing[1].length, to: line.from + existing[0].length, insert });
    else changes.push({ from: line.from + indent, insert });
  }
  // Map the selection so a cursor sitting where a prefix is inserted (an empty line, or the start
  // of a line) ends up after the new prefix, ready to type the item text.
  const changeSet = state.changes(changes);
  view.dispatch(state.update({ changes: changeSet, selection: state.selection.map(changeSet, 1), scrollIntoView: true, userEvent: 'input.format' }));
  return finish(view);
}

/**
 * Inserts a block (code block, table…) as its own paragraph at the cursor. `cursorOffset` is the
 * position inside `text` where the cursor goes; if text follows there up to the next cell border
 * it is selected so typing replaces it. A selection is placed inside the block when the block has
 * an empty line at the offset (a code block wraps the selected lines); otherwise the block goes
 * after the selection.
 */
export function insertBlock(view: EditorView, text: string, cursorOffset: number): boolean {
  if (!canEdit(view)) return false;
  const { state } = view;
  const doc = state.doc;
  const range = state.selection.main;
  const slotIsEmptyLine = text[cursorOffset - 1] === '\n' && text[cursorOffset] === '\n';
  const wrapSelection = !range.empty && slotIsEmptyLine;

  let from: number;
  let to: number;
  let block: string;
  if (wrapSelection) {
    from = doc.lineAt(range.from).from;
    to = doc.lineAt(range.to).to;
    block = text.slice(0, cursorOffset) + doc.sliceString(from, to) + text.slice(cursorOffset);
  } else {
    from = to = range.empty ? range.head : doc.lineAt(range.to).to;
    block = text;
  }

  // Blank line before and after, unless the block already sits at a line boundary with one.
  const lineBefore = doc.lineAt(from);
  const textBefore = doc.sliceString(lineBefore.from, from);
  let lead = '';
  if (textBefore.trim()) lead = '\n\n';
  else if (!textBefore && lineBefore.number > 1 && doc.line(lineBefore.number - 1).text.trim()) lead = '\n';
  const lineAfter = doc.lineAt(to);
  const textAfter = doc.sliceString(to, lineAfter.to);
  let trail = '';
  if (textAfter.trim()) trail = '\n\n';
  else if (lineAfter.number < doc.lines && doc.line(lineAfter.number + 1).text.trim()) trail = '\n';

  const start = from + lead.length;
  const anchor = start + cursorOffset;
  let head: number;
  if (wrapSelection) {
    head = anchor + (to - from);
  } else {
    let end = cursorOffset;
    while (end < block.length && block[end] !== '|' && block[end] !== '\n') end++;
    while (end > cursorOffset && block[end - 1] === ' ') end--;
    head = start + end;
  }
  view.dispatch(
    state.update({
      changes: { from, to, insert: lead + block + trail },
      selection: EditorSelection.range(anchor, head),
      scrollIntoView: true,
      userEvent: 'input.format',
    }),
  );
  return finish(view);
}

const URL_RE = /^(https?:\/\/|mailto:|www\.|\/|#)\S*$/i;

/**
 * Turns the selection into a link. Selected text becomes the link text with `url` selected for
 * typing or pasting; a selected URL becomes the target with `text` selected; with nothing
 * selected `[text](url)` is inserted with `text` selected.
 */
export function insertLink(view: EditorView): boolean {
  if (!canEdit(view)) return false;
  const { state } = view;
  const tx = state.changeByRange((range: SelectionRange) => {
    const selected = state.doc.sliceString(range.from, range.to);
    let insert: string;
    let selFrom: number;
    let selTo: number;
    if (selected && URL_RE.test(selected.trim())) {
      insert = `[text](${selected.trim()})`;
      selFrom = 1;
      selTo = 5;
    } else {
      const label = selected || 'text';
      insert = `[${label}](url)`;
      selFrom = selected ? label.length + 3 : 1;
      selTo = selected ? selFrom + 3 : 1 + label.length;
    }
    return {
      changes: { from: range.from, to: range.to, insert },
      range: EditorSelection.range(range.from + selFrom, range.from + selTo),
    };
  });
  view.dispatch(state.update(tx, { scrollIntoView: true, userEvent: 'input.format' }));
  return finish(view);
}

/** Replaces the selection with `text` and puts the cursor after it. */
export function insertText(view: EditorView, text: string): boolean {
  if (!canEdit(view)) return false;
  const { state } = view;
  const tx = state.changeByRange((range: SelectionRange) => ({
    changes: { from: range.from, to: range.to, insert: text },
    range: EditorSelection.cursor(range.from + text.length),
  }));
  view.dispatch(state.update(tx, { scrollIntoView: true, userEvent: 'input' }));
  return finish(view);
}
