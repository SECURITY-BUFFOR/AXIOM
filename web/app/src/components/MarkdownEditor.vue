<template>
  <div ref="host" class="md-editor" :class="{ 'md-editor--readonly': readonly }" :style="{ minHeight: `${(rows || 6) * 1.6}em` }" />
</template>

<script setup lang="ts">
import { spellcheckExtension } from '@/util/spellcheck';
import { useAuthStore } from '@/stores/auth';
// CodeMirror 6 markdown editor. Standalone it works like a v-model text input; with `collabPath`
// and an injected FieldCollab it sends change sets, applies remote changes without touching the
// local undo history, and shows other people's cursors and comment ranges.
import { computed, inject, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { Annotation, Compartment, EditorSelection, EditorState, StateEffect, StateField, Transaction, type Extension } from '@codemirror/state';
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, WidgetType, keymap, placeholder as placeholderExt, drawSelection, dropCursor } from '@codemirror/view';
import { RangeSetBuilder } from '@codemirror/state';
import { defaultKeymap, history, historyKeymap, indentWithTab, redo, undo } from '@codemirror/commands';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import { markdown } from '@codemirror/lang-markdown';
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { tags as t } from '@lezer/highlight';
import { insertLink, toggleWrap } from '@/util/mdCommands';
import { FIELD_COLLAB, type RemoteCursor } from '@/collab/context';
import type { Comment } from '@/api/types';
import { textOn } from '@/plugins/vuetify';

const props = defineProps<{
  modelValue: string;
  readonly?: boolean;
  placeholder?: string;
  rows?: number;
  spellcheck?: boolean;
  collabPath?: string;
  /** Language for the spell checker (project or template language). */
  lang?: string;
}>();
const emit = defineEmits<{
  (e: 'update:modelValue', v: string): void;
  (e: 'upload', files: File[]): void;
  (e: 'selection', range: { from: number; to: number }): void;
  (e: 'comment'): void;
}>();

const collab = inject(FIELD_COLLAB, null);
const serverSpellcheck = !!useAuthStore().settings?.features?.spellcheck;
const live = computed(() => !!collab && !!props.collabPath);
const host = ref<HTMLElement>();
let view: EditorView | null = null;
const remote = Annotation.define<boolean>();
const editable = new Compartment();

// ---- decorations: remote cursors and comment ranges ----

class CursorWidget extends WidgetType {
  constructor(readonly color: string, readonly name: string) {
    super();
  }
  eq(other: CursorWidget) {
    return other.color === this.color && other.name === this.name;
  }
  toDOM() {
    const el = document.createElement('span');
    el.className = 'cm-remote-cursor';
    el.style.borderColor = this.color;
    const label = document.createElement('span');
    label.className = 'cm-remote-cursor-label';
    label.style.background = this.color;
    label.style.color = textOn(this.color);
    label.textContent = this.name;
    el.appendChild(label);
    return el;
  }
  ignoreEvent() {
    return true;
  }
}

const setDecorations = StateEffect.define<DecorationSet>();
const decorationField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(deco, tr) {
    deco = deco.map(tr.changes);
    for (const e of tr.effects) if (e.is(setDecorations)) deco = e.value;
    return deco;
  },
  provide: (f) => EditorView.decorations.from(f),
});

function buildDecorations(len: number, cursors: RemoteCursor[], comments: Comment[]): DecorationSet {
  const ranges = [];
  const clamp = (n: number) => Math.max(0, Math.min(len, n));
  for (const c of comments) {
    if (!c.text_range || c.status === 'resolved') continue;
    const from = clamp(c.text_range.from);
    const to = clamp(c.text_range.to);
    if (to > from) ranges.push(Decoration.mark({ class: 'cm-comment-range', attributes: { title: c.text } }).range(from, to));
  }
  for (const cur of cursors) {
    for (const r of cur.selection.ranges) {
      const from = clamp(Math.min(r.anchor, r.head));
      const to = clamp(Math.max(r.anchor, r.head));
      if (to > from) ranges.push(Decoration.mark({ attributes: { style: `background-color: ${cur.color}33` } }).range(from, to));
      ranges.push(Decoration.widget({ widget: new CursorWidget(cur.color, cur.name), side: 1 }).range(clamp(r.head)));
    }
  }
  return Decoration.set(ranges, true);
}

const cursors = computed(() => (live.value ? collab!.remoteCursors(props.collabPath!) : []));
const comments = computed(() => (live.value ? collab!.comments(props.collabPath!) : []));

function refreshDecorations() {
  if (!view) return;
  view.dispatch({ effects: setDecorations.of(buildDecorations(view.state.doc.length, cursors.value, comments.value)) });
}

// ---- look: follows the Vuetify theme through CSS variables ----

// Caret and selection are drawn by CodeMirror (drawSelection), not the browser, so they need
// explicit colours or they stay black on the dark theme.
const editorTheme = EditorView.theme({
  '&': { color: 'rgb(var(--v-theme-on-surface))', backgroundColor: 'transparent' },
  '.cm-content': { fontFamily: 'var(--ax-font)', fontSize: '15px', lineHeight: '1.7', padding: '10px 0', caretColor: 'rgb(var(--v-theme-on-surface))' },
  '.cm-line': { padding: '0 14px' },
  '.cm-cursor, .cm-dropCursor': { borderLeft: '2px solid rgb(var(--v-theme-on-surface))', marginLeft: '-1px' },
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': { backgroundColor: 'rgba(var(--v-theme-primary), 0.45) !important' },
  '.cm-selectionMatch': { backgroundColor: 'rgba(var(--v-theme-primary), 0.25)' },
  '.cm-placeholder': { color: 'rgba(var(--v-theme-on-surface), 0.6)', fontStyle: 'normal' },
  '.cm-panels': { backgroundColor: 'rgb(var(--v-theme-surface))', color: 'rgb(var(--v-theme-on-surface))', borderColor: 'var(--ax-line)' },
  '.cm-panels input, .cm-panels button': { fontSize: '13px' },
  '.cm-searchMatch': { backgroundColor: 'rgba(var(--v-theme-warning), 0.3)' },
  '.cm-searchMatch-selected': { backgroundColor: 'rgba(var(--v-theme-warning), 0.55)' },
  '.cm-scroller': { fontFamily: 'var(--ax-font)' },
});

// Markdown syntax: structure is visible but quiet; markers are dimmed, code is monospace.
const markdownHighlight = HighlightStyle.define([
  { tag: t.heading1, fontWeight: '600', fontSize: '1.3em' },
  { tag: t.heading2, fontWeight: '600', fontSize: '1.18em' },
  { tag: [t.heading3, t.heading4, t.heading5, t.heading6], fontWeight: '600' },
  { tag: t.strong, fontWeight: '600' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: t.strikethrough, textDecoration: 'line-through' },
  { tag: [t.link], textDecoration: 'underline' },
  { tag: [t.url], color: 'rgba(var(--v-theme-on-surface), 0.65)', textDecoration: 'underline' },
  { tag: [t.processingInstruction, t.meta, t.contentSeparator], color: 'rgba(var(--v-theme-on-surface), 0.6)' },
  { tag: t.monospace, fontFamily: 'var(--ax-mono)', fontSize: '0.9em', backgroundColor: 'rgba(var(--v-theme-on-surface), 0.06)' },
  { tag: t.quote, color: 'rgba(var(--v-theme-on-surface), 0.72)', fontStyle: 'italic' },
  { tag: [t.labelName, t.string], color: 'rgb(var(--v-theme-info))' },
  { tag: [t.comment], color: 'rgba(var(--v-theme-on-surface), 0.65)' },
  { tag: [t.keyword, t.typeName], color: 'rgb(var(--v-theme-info))' },
]);

// TODO markers stand out in red, like in the rendered preview (only the visible part is scanned).
const todoMark = Decoration.mark({ class: 'cm-todo' });
const highlightTodos = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = this.build(view);
    }
    update(u: ViewUpdate) {
      if (u.docChanged || u.viewportChanged) this.decorations = this.build(u.view);
    }
    build(view: EditorView) {
      const b = new RangeSetBuilder<Decoration>();
      for (const { from, to } of view.visibleRanges) {
        const text = view.state.doc.sliceString(from, to);
        for (const m of text.matchAll(/T[Oo]-?D[Oo]/g)) b.add(from + m.index!, from + m.index! + m[0].length, todoMark);
      }
      return b.finish();
    }
  },
  { decorations: (v) => v.decorations },
);

// Formatting shortcuts (also on the toolbar).
const formatKeymap = keymap.of([
  { key: 'Mod-b', run: (v) => toggleWrap(v, '**') },
  { key: 'Mod-i', run: (v) => toggleWrap(v, '_') },
  { key: 'Mod-e', run: (v) => toggleWrap(v, '`') },
  { key: 'Mod-k', run: (v) => insertLink(v) },
  { key: 'Mod-Alt-m', run: () => (emit('comment'), true) },
]);

// ---- editor ----

function extensions(): Extension[] {
  return [
    history(),
    drawSelection(),
    dropCursor(),
    highlightSelectionMatches(),
    formatKeymap,
    keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
    markdown(),
    syntaxHighlighting(markdownHighlight),
    highlightTodos,
    editorTheme,
    EditorView.lineWrapping,
    // LanguageTool when the server has a spell checker, else the browser's.
    EditorView.contentAttributes.of({ spellcheck: props.spellcheck === false || serverSpellcheck ? 'false' : 'true' }),
    serverSpellcheck && props.spellcheck !== false && !props.readonly ? spellcheckExtension(() => props.lang || 'auto') : [],
    editable.of([EditorState.readOnly.of(!!props.readonly), EditorView.editable.of(!props.readonly)]),
    props.placeholder ? placeholderExt(props.placeholder) : [],
    decorationField,
    EditorView.domEventHandlers({
      paste(e) {
        const files = Array.from(e.clipboardData?.files ?? []).filter((f) => f.type.startsWith('image/'));
        if (!files.length) return false;
        e.preventDefault();
        emit('upload', files);
        return true;
      },
      drop(e) {
        const files = Array.from(e.dataTransfer?.files ?? []);
        if (!files.length) return false;
        e.preventDefault();
        emit('upload', files);
        return true;
      },
      focus() {
        if (live.value && view) collab!.setAwareness(props.collabPath!, view.state.selection);
        return false;
      },
    }),
    EditorView.updateListener.of((u) => {
      if (u.docChanged && !u.transactions.some((t) => t.annotation(remote))) {
        if (live.value) {
          const taken = u.transactions.every((tr) => !tr.docChanged || collab!.updateText(props.collabPath!, tr.changes, tr.state.selection));
          if (!taken) queueMicrotask(() => showStored(props.modelValue));
        } else {
          emit('update:modelValue', u.state.doc.toString());
        }
      }
      if (u.selectionSet) {
        const r = u.state.selection.main;
        emit('selection', { from: r.from, to: r.to });
        if (live.value && u.view.hasFocus && !u.docChanged) collab!.setAwareness(props.collabPath!, u.state.selection);
      }
    }),
  ];
}

/** Replace the whole document when it is not the stored text; not recorded in history. */
function showStored(value: string | null | undefined) {
  const text = (value ?? '').replace(/\r\n?/g, '\n');
  if (!view || text === view.state.doc.toString()) return;
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: text },
    annotations: [remote.of(true), Transaction.addToHistory.of(false)],
  });
}

let unsubscribe: (() => void) | null = null;
function subscribe() {
  unsubscribe?.();
  unsubscribe = null;
  if (!live.value) return;
  unsubscribe = collab!.onRemoteChanges(props.collabPath!, (changes) => {
    if (!view) return;
    if (view.state.doc.length !== changes.length) {
      // Out of sync (should not happen): the watcher below reloads from the store.
      return;
    }
    view.dispatch({ changes, annotations: [remote.of(true), Transaction.addToHistory.of(false)] });
  });
}

onMounted(() => {
  view = new EditorView({
    parent: host.value!,
    state: EditorState.create({ doc: props.modelValue ?? '', extensions: extensions() }),
  });
  subscribe();
  refreshDecorations();
});
onBeforeUnmount(() => {
  unsubscribe?.();
  view?.destroy();
  view = null;
});

watch(() => props.modelValue, showStored);
watch(() => props.collabPath, subscribe);
watch(
  () => props.readonly,
  (ro) => view?.dispatch({ effects: editable.reconfigure([EditorState.readOnly.of(!!ro), EditorView.editable.of(!ro)]) }),
);
watch([cursors, comments], refreshDecorations, { deep: true });

/** Insert text at the cursor (replacing the selection) as a normal local edit. */
function insertText(text: string) {
  if (!view) return;
  const r = view.state.selection.main;
  view.dispatch({ changes: { from: r.from, to: r.to, insert: text }, selection: EditorSelection.cursor(r.from + text.length), scrollIntoView: true });
  view.focus();
}
function selectionRange() {
  const r = view?.state.selection.main;
  return r ? { from: r.from, to: r.to } : { from: 0, to: 0 };
}
/** Replace every occurrence of `search` (one local edit, so it is undoable and synced). */
function replaceAll(search: string, replacement: string): number {
  if (!view || !search) return 0;
  const text = view.state.doc.toString();
  const changes = [];
  for (let i = text.indexOf(search); i >= 0; i = text.indexOf(search, i + search.length)) changes.push({ from: i, to: i + search.length, insert: replacement });
  if (changes.length) view.dispatch({ changes, userEvent: 'input.replace' });
  return changes.length;
}
defineExpose({
  insertText,
  replaceAll,
  selectionRange,
  focus: () => view?.focus(),
  /** Run a formatting command from the toolbar. */
  run: (cmd: (v: EditorView) => boolean) => (view ? cmd(view) : false),
  undo: () => (view ? undo(view) : false),
  redo: () => (view ? redo(view) : false),
});
</script>

<style>
.md-editor { display: flex; flex-direction: column; min-width: 0; }
.md-editor .cm-editor { flex: 1; outline: none; }
.md-editor .cm-scroller { overflow: auto; }
.md-editor--readonly .cm-content { caret-color: transparent; }
.cm-todo { background-color: rgb(var(--v-theme-sev-critical)); color: rgb(var(--v-theme-on-sev-critical)); padding: 0 0.2em; font-weight: 600; }
.cm-comment-range { background-color: rgba(var(--v-theme-warning), 0.22); border-bottom: 2px solid rgba(var(--v-theme-warning), 0.85); }
.cm-remote-cursor { position: relative; border-left: 2px solid; margin-left: -1px; margin-right: -1px; }
.cm-remote-cursor-label { position: absolute; top: -1.35em; left: -2px; font-size: 10px; line-height: 1.3; padding: 0 4px; white-space: nowrap; pointer-events: none; font-family: var(--ax-font); }
</style>
