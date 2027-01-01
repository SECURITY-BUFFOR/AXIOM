// Highlighting of to-do markers (TODO, To-Do, …) while editing.
//
// * `vTodoHighlight`: directive for plain text inputs (v-text-field / v-textarea). A mirror element
//   with the same box and font sits under the transparent input and marks the matches; see the
//   `.todo-mirror` / `.todo-field` styles in styles.scss.
// * `todoHighlighter`: CodeMirror 6 extension that marks the matches with class `cm-todo`.
import type { Directive } from 'vue';
import { RangeSetBuilder } from '@codemirror/state';
import { Decoration, type DecorationSet, type EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view';
import { TODO_PATTERN, TODO_PATTERN_SOURCE } from '@axiom/markdown';

export { TODO_PATTERN };

// ---- plain inputs ----

interface MirrorState {
  field: HTMLInputElement | HTMLTextAreaElement;
  mirror: HTMLDivElement;
  observer: ResizeObserver | null;
  sync: () => void;
  scroll: () => void;
}

const mirrors = new WeakMap<HTMLElement, MirrorState>();

const COPIED_STYLES = [
  'fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'letterSpacing', 'wordSpacing', 'textTransform', 'textIndent',
  'textAlign', 'lineHeight', 'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft',
  'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth', 'boxSizing', 'tabSize',
] as const;

function escapeHtml(text: string): string {
  return text.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!);
}

function markedHtml(text: string): string {
  let html = '';
  let last = 0;
  for (const m of text.matchAll(new RegExp(TODO_PATTERN_SOURCE, 'gu'))) {
    const at = m.index ?? 0;
    html += `${escapeHtml(text.slice(last, at))}<mark>${escapeHtml(m[0])}</mark>`;
    last = at + m[0].length;
  }
  // A trailing newline in a textarea needs content after it to take up a line.
  return `${html}${escapeHtml(text.slice(last))}${text.endsWith('\n') ? ' ' : ''}`;
}

function layoutMirror(s: MirrorState): void {
  const { field, mirror } = s;
  const cs = getComputedStyle(field);
  for (const prop of COPIED_STYLES) mirror.style[prop] = cs[prop];
  const isInput = field instanceof HTMLInputElement;
  mirror.style.whiteSpace = isInput ? 'pre' : 'pre-wrap';
  mirror.style.overflowWrap = isInput ? 'normal' : 'break-word';
  mirror.style.top = `${field.offsetTop}px`;
  mirror.style.left = `${field.offsetLeft}px`;
  mirror.style.width = `${field.offsetWidth}px`;
  mirror.style.height = `${field.offsetHeight}px`;
  if (isInput) {
    // Inputs centre their single line vertically; a line box as tall as the content box does too.
    const inner = field.clientHeight - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom);
    if (inner > 0) mirror.style.lineHeight = `${inner}px`;
  }
}

function syncMirror(s: MirrorState): void {
  const value = s.field.value;
  const hasMarkers = new RegExp(TODO_PATTERN_SOURCE, 'u').test(value);
  s.mirror.hidden = !hasMarkers;
  if (!hasMarkers) return;
  layoutMirror(s);
  s.mirror.innerHTML = markedHtml(value);
  s.scroll();
}

function attach(el: HTMLElement): void {
  const field = el.matches('input, textarea') ? (el as HTMLInputElement) : el.querySelector<HTMLInputElement | HTMLTextAreaElement>('textarea:not([readonly][aria-hidden]), input');
  const parent = field?.parentElement;
  if (!field || !parent) return;

  const mirror = document.createElement('div');
  mirror.className = 'todo-mirror';
  mirror.setAttribute('aria-hidden', 'true');
  mirror.hidden = true;
  if (getComputedStyle(parent).position === 'static') parent.style.position = 'relative';
  parent.insertBefore(mirror, field);
  field.classList.add('todo-field');

  const state: MirrorState = {
    field,
    mirror,
    observer: null,
    sync: () => syncMirror(state),
    scroll: () => {
      mirror.scrollTop = field.scrollTop;
      mirror.scrollLeft = field.scrollLeft;
    },
  };
  field.addEventListener('input', state.sync);
  field.addEventListener('scroll', state.scroll);
  if (typeof ResizeObserver !== 'undefined') {
    state.observer = new ResizeObserver(state.sync);
    state.observer.observe(field);
  }
  mirrors.set(el, state);
  state.sync();
}

function detach(el: HTMLElement): void {
  const s = mirrors.get(el);
  if (!s) return;
  s.field.removeEventListener('input', s.sync);
  s.field.removeEventListener('scroll', s.scroll);
  s.observer?.disconnect();
  s.field.classList.remove('todo-field');
  s.mirror.remove();
  mirrors.delete(el);
}

/** `v-todo-highlight` on a text field or textarea (or a component that contains one). */
export const vTodoHighlight: Directive<HTMLElement> = {
  mounted: attach,
  // The value can change without an input event (v-model from the store, collaboration).
  updated(el) {
    const s = mirrors.get(el);
    if (!s) return;
    if (!s.field.isConnected || !el.contains(s.field)) {
      detach(el);
      attach(el);
    } else {
      // Vuetify writes the new value to the DOM in the same flush; read it afterwards.
      queueMicrotask(s.sync);
    }
  },
  beforeUnmount: detach,
};

// ---- CodeMirror ----

const todoMark = Decoration.mark({ class: 'cm-todo' });

function todoDecorations(view: EditorView): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  for (const { from, to } of view.visibleRanges) {
    const text = view.state.doc.sliceString(from, to);
    for (const m of text.matchAll(new RegExp(TODO_PATTERN_SOURCE, 'gu'))) {
      const at = from + (m.index ?? 0);
      builder.add(at, at + m[0].length, todoMark);
    }
  }
  return builder.finish();
}

/** CodeMirror extension marking to-do markers in the visible part of the document. */
export const todoHighlighter = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = todoDecorations(view);
    }
    update(update: ViewUpdate) {
      if (update.docChanged || update.viewportChanged) this.decorations = todoDecorations(update.view);
    }
  },
  { decorations: (plugin) => plugin.decorations },
);
