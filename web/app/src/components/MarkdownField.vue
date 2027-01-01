<template>
  <div class="markdown-field" :class="{ 'markdown-field--fullscreen': fullscreen }">
    <div v-if="label || helpText" class="md-label">
      <span>{{ label }}</span>
    </div>
    <div class="md-box" :class="{ 'md-box--focus': focused }" @focusin="focused = true" @focusout="focused = false">
      <div class="md-toolbar" role="toolbar" :aria-label="`${label || 'Text'} formatting`">
        <template v-if="!readonly && mode !== 'preview'">
          <tool-btn icon="mdi-format-bold" title="Bold" keys="Ctrl+B" @click="run((v) => toggleWrap(v, '**'))" />
          <tool-btn icon="mdi-format-italic" title="Italic" keys="Ctrl+I" @click="run((v) => toggleWrap(v, '_'))" />
          <tool-btn icon="mdi-format-strikethrough-variant" title="Strikethrough" @click="run((v) => toggleWrap(v, '~~'))" />
          <tool-btn icon="mdi-code-tags" title="Inline code" keys="Ctrl+E" @click="run((v) => toggleWrap(v, '`'))" />
          <tool-btn class="hide-narrow" icon="mdi-format-superscript" title="Footnote" @click="run((v) => toggleWrap(v, '^[', ']'))" />
          <span class="md-sep" />
          <tool-btn icon="mdi-format-list-bulleted" title="Bullet list" @click="run((v) => toggleLinePrefix(v, '- '))" />
          <tool-btn icon="mdi-format-list-numbered" title="Numbered list" @click="run((v) => toggleLinePrefix(v, '', true))" />
          <tool-btn class="hide-narrow" icon="mdi-format-list-checks" title="Checklist" @click="run((v) => toggleLinePrefix(v, '- [ ] '))" />
          <tool-btn class="hide-narrow" icon="mdi-format-quote-open" title="Quote" @click="run((v) => toggleLinePrefix(v, '> '))" />
          <tool-btn class="hide-narrow" icon="mdi-code-block-tags" title="Code block" @click="run((v) => insertBlock(v, CODE_BLOCK, 4))" />
          <tool-btn class="hide-narrow" icon="mdi-table" title="Table" @click="run((v) => insertBlock(v, TABLE_TEMPLATE, 2))" />
          <span class="md-sep" />
          <tool-btn icon="mdi-link-variant" title="Link" keys="Ctrl+K" @click="run(insertLink)" />
          <v-menu v-if="hasReferences" :close-on-content-click="true" max-height="360">
            <template #activator="{ props: p }">
              <tool-btn v-bind="p" icon="mdi-alpha-f-box-outline" title="Reference a finding" />
            </template>
            <v-list>
              <v-list-subheader>Reference a finding</v-list-subheader>
              <v-list-item v-for="f in referenceItems" :key="f.id" :title="f.title" @click="run((v) => insertText(v, `[](#${f.id})`))">
                <template #prepend><span class="sev-dot mr-3" :class="`sev-bg-${f.level}`" /></template>
              </v-list-item>
            </v-list>
          </v-menu>
          <tool-btn v-if="uploadUrl" icon="mdi-image-plus-outline" title="Insert image" :loading="uploading" @click="pickImage" />
          <tool-btn v-if="canEditImages" icon="mdi-image-edit-outline" :title="imageAtCursor ? 'Edit image' : 'Put the cursor on an image to edit it'" :disabled="!imageAtCursor" @click="imageAtCursor && openImageEditor(imageAtCursor)" />
          <span class="md-sep hide-narrow" />
          <tool-btn class="hide-narrow" icon="mdi-undo" title="Undo" keys="Ctrl+Z" @click="editor?.undo()" />
          <tool-btn class="hide-narrow" icon="mdi-redo" title="Redo" keys="Ctrl+Shift+Z" @click="editor?.redo()" />
        </template>
        <tool-btn v-if="canComment" icon="mdi-comment-plus-outline" :title="hasSelection ? 'Comment on selection' : 'Select text to comment on it'" keys="Ctrl+Alt+M" :disabled="!hasSelection" @click="openComment" />
        <v-spacer />
        <div class="md-modes" role="radiogroup" aria-label="View">
          <button v-for="m in MODES" :key="m.value" type="button" role="radio" :aria-checked="mode === m.value" class="md-mode" :class="{ 'md-mode--on': mode === m.value }" @click="setMode(m.value)">
            {{ m.label }}
          </button>
        </div>
        <tool-btn :icon="fullscreen ? 'mdi-fullscreen-exit' : 'mdi-fullscreen'" :title="fullscreen ? 'Exit full screen' : 'Full screen'" keys="Esc" @click="toggleFullscreen" />
      </div>
      <div class="md-panes" :class="[`md-panes--${mode}`, { 'md-panes--sized': !!panesHeight && !fullscreen }]" :style="panesStyle">
        <markdown-editor
          v-show="mode !== 'preview'"
          ref="editor"
          class="md-pane md-pane--editor"
          :lang="spellLang"
          :model-value="modelValue ?? ''"
          :readonly="readonly"
          :rows="rows"
          :placeholder="placeholder"
          :collab-path="collabPath"
          @update:model-value="emit('update:modelValue', $event)"
          @upload="upload"
          @selection="selection = $event"
          @comment="hasSelection && canComment && openComment()"
        />
        <div v-if="mode !== 'edit'" ref="previewEl" :class="['md-pane md-pane--preview markdown-preview', { 'md-pane--images': canEditImages }]" @click="onPreviewClick" v-html="html" />
      </div>
      <div
        v-if="!fullscreen"
        class="md-resize"
        role="separator"
        aria-orientation="horizontal"
        aria-label="Drag to change the height"
        title="Drag to change the height, double-click to fit the text"
        @pointerdown="startHeightResize"
        @dblclick="panesHeight = null"
      />
    </div>
    <div v-if="helpText" class="md-help">{{ helpText }}</div>
    <input ref="fileInput" type="file" accept="image/*" multiple hidden @change="onFiles" />
    <image-editor v-if="imageTarget" v-model="imageOpen" :src="imageTarget.src" :name="imageTarget.name" @save="saveEditedImage" />

    <v-dialog v-model="commentDialog" max-width="480">
      <v-card title="Add comment">
        <v-card-text>
          <blockquote v-if="quoted" class="comment-quote mb-3">{{ quoted }}</blockquote>
          <v-textarea v-model="commentText" label="Comment" rows="3" auto-grow autofocus @keydown.ctrl.enter="submitComment" />
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="commentDialog = false">Cancel</v-btn>
          <v-btn color="primary" :loading="commentBusy" :disabled="!commentText.trim()" @click="submitComment">Add comment</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, defineComponent, h, inject, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { VBtn, VTooltip } from 'vuetify/components';
import { renderMarkdown } from '@/util/markdown';
import { api } from '@/api/client';
import { useToastStore } from '@/stores/toast';
import type { Finding, UploadedFile } from '@/api/types';
import { FIELD_COLLAB } from '@/collab/context';
import { reportingCollab } from '@/collab/reporting';
import { decoded } from '@/util/format';
import { findingRisk } from '@/util/cvss';
import { CODE_BLOCK, insertBlock, insertLink, insertText, TABLE_TEMPLATE, toggleLinePrefix, toggleWrap } from '@/util/mdCommands';
import { uiSettings, type EditorMode } from '@/stores/settings';
import MarkdownEditor from './MarkdownEditor.vue';
import ImageEditor from './ImageEditor.vue';
import { useProjectStore } from '@/stores/project';
import type { EditorView } from '@codemirror/view';

const props = defineProps<{
  modelValue: string | null | undefined;
  label?: string;
  helpText?: string | null;
  readonly?: boolean;
  rows?: number;
  placeholder?: string;
  /** POST endpoint for image uploads (multipart `file`); images are referenced via `resource`. */
  uploadUrl?: string;
  /** Base URL that resolves `/images/name/…` in the preview. */
  imageBase?: string;
  /** Field path in a collaboration session (enables live editing, cursors and comments). */
  collabPath?: string;
}>();
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>();

/** Compact icon button with a tooltip naming the action and its shortcut. */
const ToolBtn = defineComponent({
  inheritAttrs: false,
  props: { icon: { type: String, required: true }, title: { type: String, required: true }, keys: { type: String, default: '' }, disabled: Boolean, loading: Boolean },
  emits: ['click'],
  setup(p, { attrs, emit: e }) {
    return () =>
      h(VTooltip, { text: p.keys ? `${p.title} (${p.keys})` : p.title, location: 'top' }, {
        activator: ({ props: tp }: { props: Record<string, unknown> }) =>
          h(VBtn, {
            ...attrs,
            ...tp,
            icon: p.icon,
            size: 'small',
            variant: 'text',
            density: 'comfortable',
            class: ['md-tool', attrs.class],
            disabled: p.disabled,
            loading: p.loading,
            'aria-label': p.title,
            onMousedown: (ev: MouseEvent) => ev.preventDefault(), // keep the editor selection
            onClick: (ev: MouseEvent) => e('click', ev),
          }),
      });
  },
});

const MODES: { value: EditorMode; label: string }[] = [
  { value: 'edit', label: 'Write' },
  { value: 'split', label: 'Split' },
  { value: 'preview', label: 'Preview' },
];

const toast = useToastStore();
const collab = inject(FIELD_COLLAB, null);
const mode = ref<EditorMode>(uiSettings.markdownMode);
const fullscreen = ref(false);
const focused = ref(false);
const fileInput = ref<HTMLInputElement>();
const uploading = ref(false);
const spellLang = computed(() => useProjectStore().project?.language || 'auto');
const editor = ref<InstanceType<typeof MarkdownEditor>>();
const selection = ref({ from: 0, to: 0 });
const hasSelection = computed(() => selection.value.to > selection.value.from);
const canComment = computed(() => !!collab && collab.supportsComments && !!props.collabPath && !props.readonly);

function setMode(m: EditorMode) {
  mode.value = m;
  uiSettings.markdownMode = m; // the next field opens the way you last used one
}
function run(cmd: (v: EditorView) => boolean) {
  editor.value?.run(cmd);
}

// Full screen: Escape leaves it; preview side by side is the useful layout there.
let modeBeforeFullscreen: EditorMode = 'edit';
function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && fullscreen.value) toggleFullscreen();
}
function toggleFullscreen() {
  fullscreen.value = !fullscreen.value;
  if (fullscreen.value) {
    modeBeforeFullscreen = mode.value;
    if (mode.value === 'edit') mode.value = 'split';
    window.addEventListener('keydown', onKey);
  } else {
    mode.value = modeBeforeFullscreen;
    window.removeEventListener('keydown', onKey);
  }
  void nextTick(() => editor.value?.focus());
}
onBeforeUnmount(() => window.removeEventListener('keydown', onKey));

// ---- height: grows with the text; drag the bottom edge for a fixed height (both panes scroll) ----
const panesHeight = ref<number | null>(null);
const panesStyle = computed(() => {
  if (fullscreen.value) return {};
  if (panesHeight.value) return { height: `${panesHeight.value}px` };
  return { minHeight: `${(props.rows || 12) * 1.7 + 1.4}em` };
});
function startHeightResize(e: PointerEvent) {
  const panes = (e.currentTarget as HTMLElement).previousElementSibling as HTMLElement;
  const startY = e.clientY;
  const startH = panes.getBoundingClientRect().height;
  const move = (ev: PointerEvent) => (panesHeight.value = Math.max(120, Math.round(startH + ev.clientY - startY)));
  const up = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    document.body.style.userSelect = '';
  };
  document.body.style.userSelect = 'none';
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
}

// Findings of the open project, for "reference a finding" (sections and findings only).
const hasReferences = computed(() => /^(sections|findings)\./.test(props.collabPath ?? '') && Object.keys(reportingCollab.state.data?.findings ?? {}).length > 0);
/** Only read by the open menu. */
const referenceItems = computed(() => {
  const findings = Object.values(reportingCollab.state.data?.findings ?? {}) as Finding[];
  return findings
    .map((f) => ({ id: f.id, title: (f.data.title as string) || 'Untitled finding', level: findingRisk(f.data).level }))
    .sort((a, b) => a.title.localeCompare(b.title));
});

const html = computed(() => (mode.value === 'edit' ? '' : renderMarkdown(props.modelValue ?? '', props.imageBase)));
const previewEl = ref<HTMLElement>();
let diagramCounter = 0;
/** Drawings by their source: every key press gives a new preview, and most diagrams in it are the same. */
const diagrams = new Map<string, string>();

/** Replace mermaid sources in the preview with rendered diagrams (library loaded on first use). */
async function renderDiagrams() {
  await nextTick();
  const all = Array.from(previewEl.value?.querySelectorAll<HTMLElement>('pre.mermaid-src') ?? []);
  const blocks = all.filter((block) => {
    const svg = diagrams.get(block.textContent || '');
    if (svg) showDiagram(block, svg);
    return !svg;
  });
  if (!blocks.length) return;
  const { default: mermaid } = await import('mermaid');
  mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: 'neutral', htmlLabels: false, flowchart: { htmlLabels: false } });
  for (const block of blocks) {
    const source = block.textContent || '';
    try {
      const { svg } = await mermaid.render(`md-preview-${diagramCounter++}`, source);
      showDiagram(block, svg);
      diagrams.set(source, svg);
      // Each state of a diagram that somebody is typing is one more.
      if (diagrams.size > 50) diagrams.delete(diagrams.keys().next().value!);
    } catch (e) {
      block.classList.add('mermaid-error');
      block.title = (e as Error).message;
    }
  }
}
function showDiagram(block: HTMLElement, svg: string) {
  const holder = document.createElement('div');
  holder.className = 'mermaid-preview';
  holder.innerHTML = svg;
  block.replaceWith(holder);
}
watch([html, mode], () => {
  if (mode.value !== 'edit') void renderDiagrams();
}, { immediate: true });

function pickImage() {
  fileInput.value?.click();
}

async function upload(files: FileList | File[]) {
  if (!props.uploadUrl || props.readonly) return;
  uploading.value = true;
  try {
    for (const f of Array.from(files)) {
      if (!f.type.startsWith('image/')) continue;
      const fd = new FormData();
      fd.append('file', f, f.name);
      try {
        const res = await api<UploadedFile>('POST', props.uploadUrl, fd);
        // Somebody went on to another text while the picture was on its way.
        if (!editor.value) toast.push(`${f.name} was uploaded but not inserted, because the text is no longer open.`, 'warning');
        else editor.value.insertText(`\n![${f.name.replace(/\.[^.]+$/, '')}](${res.resource})\n`);
      } catch (e) {
        toast.error(e, 'Upload failed');
      }
    }
  } finally {
    uploading.value = false;
  }
}

function onFiles(e: Event) {
  const input = e.target as HTMLInputElement;
  if (input.files) void upload(input.files);
  input.value = '';
}

// ---- image editor: preview click or cursor on `![…](/images/name/…)` ----
const canEditImages = computed(() => !!props.uploadUrl && !!props.imageBase && !props.readonly);
const IMAGE_RE = /!\[[^\]]*\]\((\/images\/name\/[^\s)]+)(?:\s+"[^"]*")?\)/g;
const imageAtCursor = computed(() => {
  if (!canEditImages.value) return null;
  const text = props.modelValue ?? '';
  const pos = selection.value.from;
  for (const m of text.matchAll(IMAGE_RE)) if (m.index! <= pos && pos <= m.index! + m[0].length) return m[1];
  return null;
});
const imageOpen = ref(false);
const imageTarget = ref<{ src: string; orig: string; name: string } | null>(null);
function openImageEditor(orig: string) {
  imageTarget.value = { src: `${props.imageBase}${orig}`, orig, name: decoded(orig.split('/').pop() || 'image') };
  imageOpen.value = true;
}
function onPreviewClick(e: MouseEvent) {
  const img = (e.target as HTMLElement).closest('img');
  if (!img || !canEditImages.value) return;
  const src = img.getAttribute('src') || '';
  const prefix = `${props.imageBase}/images/name/`;
  if (src.startsWith(prefix)) openImageEditor(src.slice(props.imageBase!.length));
}
/** Upload the edited image as a new file and point this field's references at it. */
async function saveEditedImage(blob: Blob) {
  const t = imageTarget.value;
  if (!t || !props.uploadUrl || uploading.value) return;
  uploading.value = true;
  try {
    const base = t.name.replace(/\.[^.]+$/, '').replace(/-edited(-\d+)?$/, '');
    const fd = new FormData();
    fd.append('file', new File([blob], `${base}-edited.png`, { type: 'image/png' }));
    const res = await api<UploadedFile>('POST', props.uploadUrl, fd);
    if (!editor.value) throw new Error('The text with the image is no longer open.');
    const n = editor.value.replaceAll(`(${t.orig}`, `(${res.resource}`);
    if (!n) editor.value.insertText(`\n![${base}](${res.resource})\n`);
    imageOpen.value = false;
    toast.success('Image saved');
  } catch (e) {
    toast.error(e, 'The image could not be saved');
  } finally {
    uploading.value = false;
  }
}

// ---- comments ----
const commentDialog = ref(false);
const commentText = ref('');
const commentBusy = ref(false);
const commentRange = ref<{ from: number; to: number } | null>(null);
const quoted = computed(() => {
  const r = commentRange.value;
  if (!r) return '';
  const s = (props.modelValue ?? '').slice(r.from, r.to);
  return s.length > 300 ? s.slice(0, 300) + '…' : s;
});
function openComment() {
  commentRange.value = editor.value?.selectionRange() ?? null;
  commentText.value = '';
  commentDialog.value = true;
}
// The passage stays the same one when others type above it meanwhile.
watch(commentDialog, (open, _, onCleanup) => {
  if (!open || !collab || !props.collabPath) return;
  onCleanup(
    collab.onRemoteChanges(props.collabPath, (changes) => {
      const r = commentRange.value;
      if (r) commentRange.value = { from: changes.mapPos(r.from, 1), to: changes.mapPos(r.to, -1) };
    }),
  );
});
async function submitComment() {
  if (!collab || !props.collabPath || !commentText.value.trim() || commentBusy.value) return;
  commentBusy.value = true;
  try {
    const range = () => (commentRange.value && commentRange.value.to > commentRange.value.from ? commentRange.value : null);
    await collab.createComment(props.collabPath, range, commentText.value.trim());
    commentDialog.value = false;
  } catch (e) {
    toast.error(e);
  } finally {
    commentBusy.value = false;
  }
}
</script>

<style scoped>
.markdown-field { margin-bottom: 4px; }
.md-label { font-size: 14px; font-weight: 600; margin: 0 0 6px; }
.md-help { font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.6); margin: 6px 0 0 2px; }
.md-box {
  border: 1px solid rgba(var(--v-theme-on-surface), 0.5); background: rgb(var(--v-theme-surface));
  transition: border-color 0.15s, box-shadow 0.15s; overflow: hidden;
}
.md-box:hover { border-color: rgb(var(--v-theme-on-surface)); }
.md-box--focus, .md-box--focus:hover { border-color: rgb(var(--v-theme-on-surface)); box-shadow: 0 0 0 1px rgb(var(--v-theme-on-surface)); }
.md-toolbar {
  display: flex; align-items: center; gap: 1px; padding: 3px 6px; min-height: 38px; flex-wrap: wrap;
  border-bottom: 1px solid var(--ax-line);
}
.md-toolbar :deep(.md-tool) { color: rgba(var(--v-theme-on-surface), 0.7); }
.md-toolbar :deep(.md-tool .v-icon) { font-size: 19px; }
.md-sep { width: 1px; height: 18px; background: var(--ax-line); margin: 0 6px; }
.md-modes { display: inline-flex; margin-right: 4px; }
.md-mode {
  font: 16px/24px var(--ax-machine); color: rgba(var(--v-theme-on-surface), 0.75); padding: 0 8px; border: 0; background: none; cursor: pointer;
}
.md-mode:hover { color: rgb(var(--v-theme-on-surface)); }
.md-mode--on, .md-mode--on:hover { background: rgb(var(--v-theme-primary)); color: rgb(var(--v-theme-on-primary)); }
.md-panes { display: flex; min-height: 0; }
.md-panes--sized > .md-pane { overflow: auto; }
.md-panes--sized .md-pane--editor :deep(.cm-editor) { height: 100%; }
.md-resize { height: 8px; cursor: ns-resize; border-top: 1px solid var(--ax-line); background: rgba(var(--v-theme-on-surface), 0.02); position: relative; }
.md-resize::after { content: ''; position: absolute; left: 50%; top: 2px; width: 32px; height: 3px; margin-left: -16px; background: rgba(var(--v-theme-on-surface), 0.2); }
.md-resize:hover::after { background: rgb(var(--v-theme-primary)); }
.md-panes--edit .md-pane--editor, .md-panes--preview .md-pane--preview { flex: 1; }
.md-panes--split > .md-pane { flex: 1 1 50%; }
.md-pane { min-width: 0; }
.md-pane--preview { padding: 12px 16px; min-height: 120px; overflow: auto; }
.md-pane--images :deep(img[src*='/images/name/']) { cursor: pointer; outline: 2px solid transparent; outline-offset: 2px; transition: outline-color 0.15s; }
.md-pane--images :deep(img[src*='/images/name/']:hover) { outline-color: rgb(var(--v-theme-primary)); }
.md-panes--split .md-pane--preview { border-left: 1px solid var(--ax-line); background: rgb(var(--v-theme-background)); }
.markdown-field--fullscreen { position: fixed; inset: 0; z-index: 2000; background: rgb(var(--v-theme-background)); padding: 16px 24px 24px; display: flex; flex-direction: column; margin: 0; }
.markdown-field--fullscreen .md-box { flex: 1; display: flex; flex-direction: column; min-height: 0; }
.markdown-field--fullscreen .md-panes { flex: 1; }
.markdown-field--fullscreen .md-pane--editor :deep(.cm-editor) { height: 100%; }
.markdown-field--fullscreen .md-pane--editor { overflow: hidden; }
.comment-quote { border-left: 3px solid rgb(var(--v-theme-warning)); padding: 4px 10px; font-size: 13px; white-space: pre-wrap; opacity: 0.85; }
@media (max-width: 760px) {
  .md-toolbar :deep(.hide-narrow) { display: none !important; }
  .md-panes--split { flex-direction: column; }
  .md-panes--split .md-pane--preview { border-left: 0; border-top: 1px solid var(--ax-line); }
}
</style>
