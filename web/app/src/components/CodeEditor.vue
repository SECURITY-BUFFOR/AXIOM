<template>
  <div ref="host" class="code-editor-cm" />
</template>

<script setup lang="ts">
// CodeMirror for design code: HTML (Vue template), CSS and JSON with highlighting, folding,
// bracket matching, completion of tags and closing tags, search and lint diagnostics.
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { Compartment, EditorSelection, EditorState, type Extension } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, dropCursor, highlightSpecialChars } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, syntaxHighlighting, HighlightStyle } from '@codemirror/language';
import { closeBrackets, closeBracketsKeymap, autocompletion, completionKeymap } from '@codemirror/autocomplete';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import { linter, lintGutter, lintKeymap, type Diagnostic } from '@codemirror/lint';
import { html } from '@codemirror/lang-html';
import { css } from '@codemirror/lang-css';
import { json } from '@codemirror/lang-json';
import { tags as t } from '@lezer/highlight';

const props = defineProps<{
  modelValue: string;
  language: 'html' | 'css' | 'json';
  readonly?: boolean;
  /** Diagnostics for the current text (re-run shortly after each change). */
  lint?: (view: EditorView) => Diagnostic[];
}>();
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>();

const host = ref<HTMLElement>();
let view: EditorView | null = null;
const editable = new Compartment();

const theme = EditorView.theme({
  '&': { height: '100%', fontSize: '13px', color: 'rgb(var(--v-theme-on-surface))', backgroundColor: 'rgb(var(--v-theme-surface))' },
  '.cm-scroller': { fontFamily: 'var(--ax-mono)', lineHeight: '1.6' },
  '.cm-content': { caretColor: 'rgb(var(--v-theme-primary))', padding: '8px 0' },
  '.cm-cursor, .cm-dropCursor': { borderLeft: '2px solid rgb(var(--v-theme-primary))' },
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': { backgroundColor: 'rgba(var(--v-theme-primary), 0.24) !important' },
  '.cm-gutters': { backgroundColor: 'rgba(var(--v-theme-on-surface), 0.03)', color: 'rgba(var(--v-theme-on-surface), 0.4)', borderRight: '1px solid var(--ax-line)' },
  '.cm-activeLine': { backgroundColor: 'rgba(var(--v-theme-on-surface), 0.035)' },
  '.cm-activeLineGutter': { backgroundColor: 'rgba(var(--v-theme-on-surface), 0.06)', color: 'rgb(var(--v-theme-on-surface))' },
  '.cm-matchingBracket': { backgroundColor: 'rgba(var(--v-theme-primary), 0.2)', outline: 'none' },
  '.cm-selectionMatch': { backgroundColor: 'rgba(var(--v-theme-primary), 0.12)' },
  '.cm-tooltip': { backgroundColor: 'rgb(var(--v-theme-surface))', border: '1px solid var(--ax-line)', borderRadius: '6px', fontFamily: 'var(--ax-font)' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'rgba(var(--v-theme-primary), 0.18)', color: 'inherit' },
  '.cm-diagnostic': { fontFamily: 'var(--ax-font)', fontSize: '13px' },
  '.cm-panels': { backgroundColor: 'rgb(var(--v-theme-surface-variant))', color: 'rgb(var(--v-theme-on-surface))' },
  '.cm-foldPlaceholder': { backgroundColor: 'rgba(var(--v-theme-on-surface), 0.1)', border: 'none', color: 'inherit' },
});

// Colours chosen to read in both themes; tags dimmed, values and attributes distinct.
const highlight = HighlightStyle.define([
  { tag: [t.tagName, t.angleBracket], color: 'rgb(var(--v-theme-primary))' },
  { tag: t.attributeName, color: 'rgb(var(--v-theme-info))' },
  { tag: [t.attributeValue, t.string], color: 'rgb(var(--v-theme-success))' },
  { tag: [t.comment, t.meta], color: 'rgba(var(--v-theme-on-surface), 0.5)', fontStyle: 'italic' },
  { tag: [t.propertyName], color: 'rgb(var(--v-theme-info))' },
  { tag: [t.number, t.unit, t.bool, t.null, t.atom], color: 'rgb(var(--v-theme-warning))' },
  { tag: [t.keyword, t.definitionKeyword, t.modifier, t.operatorKeyword], color: 'rgb(var(--v-theme-sev-critical))' },
  { tag: [t.className, t.labelName], color: 'rgb(var(--v-theme-sev-medium))' },
  { tag: [t.variableName, t.definition(t.variableName)], color: 'rgb(var(--v-theme-on-surface))' },
  { tag: t.invalid, color: 'rgb(var(--v-theme-error))' },
]);

function language(): Extension {
  if (props.language === 'css') return css();
  if (props.language === 'json') return json();
  return html({ selfClosingTags: true });
}

onMounted(() => {
  const extensions: Extension[] = [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightSpecialChars(),
    history(),
    foldGutter(),
    drawSelection(),
    dropCursor(),
    indentOnInput(),
    bracketMatching(),
    closeBrackets(),
    autocompletion(),
    highlightActiveLine(),
    highlightSelectionMatches(),
    keymap.of([...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, ...completionKeymap, ...lintKeymap, indentWithTab]),
    language(),
    syntaxHighlighting(highlight),
    theme,
    editable.of([EditorState.readOnly.of(!!props.readonly)]),
    EditorView.updateListener.of((u) => {
      if (u.docChanged) emit('update:modelValue', u.state.doc.toString());
    }),
  ];
  if (props.lint) extensions.push(lintGutter(), linter((v) => props.lint!(v), { delay: 500 }));
  view = new EditorView({ parent: host.value!, state: EditorState.create({ doc: props.modelValue ?? '', extensions }) });
});
onBeforeUnmount(() => {
  view?.destroy();
  view = null;
});

watch(
  () => props.modelValue,
  (v) => {
    if (view && (v ?? '') !== view.state.doc.toString()) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: v ?? '' } });
    }
  },
);
watch(
  () => props.readonly,
  (ro) => view?.dispatch({ effects: editable.reconfigure([EditorState.readOnly.of(!!ro)]) }),
);

/** Put the cursor on a line (1-based) and show it, e.g. from a render message. */
function gotoLine(line: number) {
  if (!view) return;
  const l = view.state.doc.line(Math.max(1, Math.min(line, view.state.doc.lines)));
  view.dispatch({ selection: EditorSelection.cursor(l.from), scrollIntoView: true });
  view.focus();
}
defineExpose({ gotoLine, focus: () => view?.focus() });
</script>

<style scoped>
.code-editor-cm { height: 100%; min-height: 0; overflow: hidden; }
.code-editor-cm :deep(.cm-editor) { height: 100%; outline: none; }
</style>
