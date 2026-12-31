<template>
  <div class="notes-ws" :class="{ 'notes-ws--open': selectedId }">
    <aside class="notes-sidebar" :style="{ width: `${uiSettings.notesSidebarWidth}px` }" aria-label="Notes">
      <div class="notes-sidebar-head">
        <collab-state-chip :session="session as unknown as CollabSession<object>" />
        <v-spacer />
        <collab-avatars :clients="session.others()" :size="20" />
        <v-menu v-if="canExport || (!readonly && !structureLocked)">
          <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-dots-horizontal" size="small" variant="text" aria-label="Export and import" /></template>
          <v-list>
            <v-list-item v-if="canExport" prepend-icon="mdi-export" title="Export all notes" @click="exportArchive(null)" />
            <v-list-item v-if="canExport && selectedId" prepend-icon="mdi-export-variant" title="Export this note" @click="exportArchive(selectedId)" />
            <v-list-item v-if="!readonly && !structureLocked" prepend-icon="mdi-import" title="Import notes…" @click="importInput?.click()" />
          </v-list>
        </v-menu>
        <input ref="importInput" type="file" accept=".tar.gz,.tgz,application/gzip" hidden @change="importArchive" />
      </div>
      <div class="d-flex align-center px-3 pb-2" style="gap: 6px">
        <v-text-field
          v-model="filter"
          placeholder="Filter notes"
          prepend-inner-icon="mdi-magnify"
          density="compact"
          variant="outlined"
          clearable
          hide-details
          class="notes-search"
        />
        <v-menu v-if="!readonly && !structureLocked">
          <template #activator="{ props: p }">
            <v-btn v-bind="p" icon="mdi-plus" size="small" color="primary" aria-label="New note" />
          </template>
          <v-list>
            <v-list-item prepend-icon="mdi-note-plus-outline" title="New note" @click="create(rootId ?? null, 'text')" />
            <v-list-item prepend-icon="mdi-draw" title="New drawing" @click="create(rootId ?? null, 'excalidraw')" />
            <template v-if="selectedId">
              <v-divider class="my-1" />
              <v-list-item prepend-icon="mdi-note-plus-outline" title="New sub-note here" @click="create(selectedId, 'text')" />
            </template>
          </v-list>
        </v-menu>
      </div>
      <div class="notes-scroll">
        <note-tree
          :notes="notesById"
          :selected-id="selectedId"
          :readonly="readonly"
          :structure-locked="structureLocked"
          :can-share="canShare"
          :can-export="canExport"
          :root-id="rootId"
          :filter="filter || ''"
          :clients-for="(id: string) => session.others(`notes.${id}`)"
          aria-label="Notes"
          @select="(id) => router.push(routeTo(id))"
          @create="create"
          @reorder="reorder"
          @check="(id, v) => session.updateKey(`notes.${id}.checked`, v)"
          @copy="copy"
          @delete="(id) => (deleteId = id)"
          @export="exportPdf"
          @share="(id) => (shareId = id)"
        />
        <div v-if="session.state.data && !Object.keys(notesById).length" class="notes-empty">
          No notes yet.
          <v-btn v-if="!readonly && !structureLocked" variant="text" color="primary" size="small" class="px-1" @click="create(rootId ?? null, 'text')">Create the first note</v-btn>
        </div>
      </div>
      <div v-if="!readonly && !structureLocked" class="notes-hint">Drag to reorder. Drag right to nest under the note above.</div>
    </aside>
    <div
      class="ax-resizer"
      :class="{ 'ax-resizer--active': resizing }"
      role="separator"
      tabindex="0"
      aria-orientation="vertical"
      aria-label="Resize notes list"
      @pointerdown="startResize"
      @keydown="onResizeKey"
    />

    <div class="notes-main">
      <router-link :to="routeTo(null)" class="phone-back"><v-icon icon="mdi-arrow-left" size="18" />All notes</router-link>
      <div v-if="note" class="note-page">
        <div class="note-head">
          <v-menu v-if="!(readonly || isRoot)" :close-on-content-click="true">
            <template #activator="{ props: p }">
              <button v-bind="p" type="button" class="note-emoji-btn" :aria-label="note.icon_emoji ? 'Change icon' : 'Add icon'">
                <span v-if="note.icon_emoji">{{ note.icon_emoji }}</span>
                <v-icon v-else :icon="note.type === 'excalidraw' ? 'mdi-draw' : 'mdi-emoticon-outline'" size="22" class="muted" />
              </button>
            </template>
            <v-card class="pa-2" width="264">
              <div class="emoji-grid">
                <button v-for="e in EMOJIS" :key="e" type="button" class="emoji-cell" @click="session.updateKey(`notes.${note.id}.icon_emoji`, e)">{{ e }}</button>
              </div>
              <v-text-field
                placeholder="Or type any emoji"
                density="compact"
                hide-details
                maxlength="8"
                class="mt-2"
                @click.stop
                @keydown.enter="($event.target as HTMLInputElement).value && session.updateKey(`notes.${note.id}.icon_emoji`, ($event.target as HTMLInputElement).value.trim())"
              />
              <v-btn v-if="note.icon_emoji" block variant="text" size="small" class="mt-1" @click="session.updateKey(`notes.${note.id}.icon_emoji`, null)">Remove icon</v-btn>
            </v-card>
          </v-menu>
          <span v-else-if="note.icon_emoji" class="note-emoji-btn">{{ note.icon_emoji }}</span>
          <input
            class="note-title-input"
            :value="note.title"
            placeholder="Untitled"
            :readonly="readonly || isRoot"
            aria-label="Note title"
            @input="session.setText(`notes.${note.id}.title`, ($event.target as HTMLInputElement).value)"
            @focus="session.setAwareness(`notes.${note.id}.title`)"
          />
        </div>
        <div class="note-meta">
          <collab-avatars :clients="session.others(`notes.${note.id}`)" />
          <v-btn
            v-if="note.checked !== null || (!readonly && !isRoot)"
            size="small"
            :variant="note.checked ? 'tonal' : 'text'"
            :color="note.checked ? 'success' : undefined"
            :prepend-icon="note.checked === null ? 'mdi-checkbox-blank-outline' : note.checked ? 'mdi-checkbox-marked' : 'mdi-checkbox-blank-outline'"
            :disabled="readonly || isRoot"
            @click="toggleCheck"
          >
            {{ note.checked === null ? 'Add checkbox' : note.checked ? 'Done' : 'To do' }}
          </v-btn>
          <v-btn v-if="note.checked !== null && !readonly && !isRoot" size="small" variant="text" icon="mdi-close" density="comfortable" title="Remove checkbox" aria-label="Remove checkbox" @click="session.updateKey(`notes.${note.id}.checked`, null)" />
          <v-autocomplete
            v-if="members"
            :model-value="note.assignee ?? null"
            :items="members"
            item-title="username"
            item-value="id"
            placeholder="Unassigned"
            prepend-inner-icon="mdi-account-outline"
            density="compact"
            hide-details
            :clearable="!readonly"
            return-object
            :readonly="readonly"
            style="width: 200px; flex: 0 0 auto"
            aria-label="Assignee"
            @update:model-value="session.updateKey(`notes.${note.id}.assignee`, $event ?? null)"
          />
          <v-spacer />
          <v-btn v-if="canShare" size="small" variant="text" prepend-icon="mdi-share-variant-outline" @click="shareId = note.id">Share</v-btn>
          <v-btn v-if="canExport && note.type === 'text'" size="small" variant="text" prepend-icon="mdi-file-pdf-box" @click="exportPdf(note.id)">Export PDF</v-btn>
        </div>
        <!-- A new editor for each note: the old one could undo, and put a picture, into the wrong note. -->
        <markdown-field
          v-if="note.type === 'text'"
          :key="note.id"
          :model-value="note.text"
          :readonly="readonly"
          :upload-url="readonly ? undefined : uploadUrl"
          :image-base="imageBase"
          :collab-path="`notes.${note.id}.text`"
          :rows="20"
          placeholder="Write notes in markdown…"
        />
        <excalidraw-editor v-else :key="note.id" :ws-path="`${wsBase}/${note.id}/excalidraw/`" :rest-path="`${apiBase}/${note.id}/excalidraw/`" :readonly="readonly" />
      </div>
      <div v-else-if="session.state.data" class="notes-placeholder">
        {{ selectedId ? 'This note no longer exists.' : 'Select a note or create one.' }}
      </div>
      <div v-else-if="session.state.connection === 'denied'" class="notes-placeholder">You do not have access to these notes.</div>
      <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
    </div>

    <share-dialog v-if="shareId" :model-value="!!shareId" :note-api="`${apiBase}/${shareId}`" :title="notesById[shareId]?.title" :readonly="readonly" @update:model-value="!$event && (shareId = null)" />
    <v-dialog :model-value="!!deleteId" max-width="420" @update:model-value="!$event && (deleteId = null)">
      <v-card title="Delete note?">
        <v-card-text>“{{ notesById[deleteId ?? '']?.title || 'Untitled' }}” and all its sub-notes will be deleted.</v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="deleteId = null">Cancel</v-btn>
          <v-btn color="error" variant="flat" @click="remove">Delete</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, provide, ref, watch } from 'vue';
import { useRouter, type RouteLocationRaw } from 'vue-router';
import { api, apiBlob, download } from '@/api/client';
import type { Note, UserShort } from '@/api/types';
import type { CollabSession, NotesData } from '@/collab/session';
import { FIELD_COLLAB, fieldCollabFor } from '@/collab/context';
import { useToastStore } from '@/stores/toast';
import CollabAvatars from '@/components/CollabAvatars.vue';
import MarkdownField from '@/components/MarkdownField.vue';
import CollabStateChip from '@/components/CollabState.vue';
import NoteTree, { type NotePlacement } from './NoteTree.vue';
import { uiSettings } from '@/stores/settings';
import { usePanelResize } from '@/composables/resize';
import ShareDialog from './ShareDialog.vue';
import ExcalidrawEditor from './ExcalidrawEditor.vue';

const props = defineProps<{
  session: CollabSession<NotesData>;
  /** REST base without trailing slash (`/api/v1/pentestprojects/<id>/notes`). */
  apiBase: string;
  /** Websocket base of the notebook (drawings live at `<wsBase>/<note>/excalidraw/`). */
  wsBase: string;
  uploadUrl?: string;
  imageBase?: string;
  members?: UserShort[] | null;
  canShare?: boolean;
  canExport?: boolean;
  /** Shared root (share links): its title is locked and it cannot be moved or deleted. */
  rootId?: string | null;
  /** Share links cannot reorganise the tree. */
  structureLocked?: boolean;
  selectedId: string | null;
  routeTo: (id: string | null) => RouteLocationRaw;
}>();

provide(FIELD_COLLAB, fieldCollabFor(props.session as unknown as CollabSession<object>));
const router = useRouter();
const toast = useToastStore();
const shareId = ref<string | null>(null);
const deleteId = ref<string | null>(null);

const notesById = computed<Record<string, Note>>(() => (props.session.state.data?.notes ?? {}) as Record<string, Note>);
const byParent = computed(() => {
  const m = new Map<string | null, Note[]>();
  for (const n of Object.values(notesById.value)) {
    const p = n.parent && notesById.value[n.parent] ? n.parent : null;
    if (!m.has(p)) m.set(p, []);
    m.get(p)!.push(n);
  }
  for (const list of m.values()) list.sort((a, b) => a.order - b.order || a.created.localeCompare(b.created));
  return m;
});
const topLevel = computed(() => byParent.value.get(null) ?? []);
const note = computed(() => (props.selectedId ? notesById.value[props.selectedId] : undefined));
const readonly = computed(() => !props.session.canWrite);
const isRoot = computed(() => !!props.rootId && note.value?.id === props.rootId);

// Open the first note when the page is opened without one, once: later tree changes (someone
// else adding a note) must not pull the view away from what the user picked. A phone shows the
// list first: there the note would cover it.
let autoOpened = window.matchMedia('(max-width: 760px)').matches;
watch(
  [() => props.selectedId, topLevel],
  ([sel, top]) => {
    if (sel) autoOpened = true;
    if (autoOpened || !top.length) return;
    autoOpened = true;
    void router.replace(props.routeTo(top[0].id));
  },
  { immediate: true },
);
watch(() => props.selectedId, (id) => props.session.setAwareness(id ? `notes.${id}` : null), { immediate: true });
onBeforeUnmount(() => props.session.setAwareness(null));
onBeforeUnmount(props.session.onRefused((message) => toast.push(message, 'warning')));

async function run<T>(fn: () => Promise<T>): Promise<T | undefined> {
  try {
    return await fn();
  } catch (e) {
    toast.error(e);
    return undefined;
  }
}

/** Resolves when the live session has the note (or after `ms`), so opening it never shows the
 * previous note's fields in the meantime. */
function noteArrived(id: string, ms = 3000): Promise<void> {
  if (notesById.value[id]) return Promise.resolve();
  return new Promise((resolve) => {
    const timer = window.setTimeout(done, ms);
    const stop = watch(() => !!notesById.value[id], (has) => has && done());
    function done() {
      window.clearTimeout(timer);
      stop();
      resolve();
    }
  });
}

async function create(parent: string | null, type: 'text' | 'excalidraw') {
  const n = await run(() =>
    api<Note>('POST', `${props.apiBase}/`, { title: '', parent, type, ...(type === 'excalidraw' ? { excalidraw_data: { elements: [] } } : {}) }),
  );
  if (!n) return;
  await noteArrived(n.id);
  await router.push(props.routeTo(n.id));
}

/** Send new positions from the tree (drag and drop or keyboard moves). */
async function reorder(items: NotePlacement[]) {
  await run(() => api('POST', `${props.apiBase}/sort/`, items));
}

function toggleCheck() {
  const n = note.value;
  if (!n) return;
  props.session.updateKey(`notes.${n.id}.checked`, n.checked === null ? false : !n.checked);
}

const filter = ref<string | null>('');
const { resizing, startResize, onKey: onResizeKey } = usePanelResize(
  () => uiSettings.notesSidebarWidth,
  (w) => (uiSettings.notesSidebarWidth = w),
  { min: 220, max: 520 },
);
const EMOJIS = ['📌', '📝', '✅', '⚠️', '🔥', '🐞', '🔑', '🔒', '🌐', '🖥️', '🗄️', '📡', '🧪', '🕵️', '💡', '❓', '📎', '🧩', '🚩', '⭐', '📁', '🧰', '🎯', '🛡️'];

async function copy(id: string) {
  const n = await run(() => api<Note>('POST', `${props.apiBase}/${id}/copy/`, {}));
  if (!n) return;
  await noteArrived(n.id);
  await router.push(props.routeTo(n.id));
}

async function remove() {
  const id = deleteId.value;
  deleteId.value = null;
  if (!id) return;
  await run(() => api('DELETE', `${props.apiBase}/${id}/`));
  if (props.selectedId && !notesById.value[props.selectedId]) await router.push(props.routeTo(null));
}

const importInput = ref<HTMLInputElement | null>(null);

/** `notes/v1` archive of the notebook or of one note with its sub-notes. */
async function exportArchive(id: string | null) {
  await run(async () => {
    await props.session.settle();
    const { blob } = await apiBlob('POST', id ? `${props.apiBase}/${id}/export/` : `${props.apiBase}/export/`, {});
    download(blob, `notes${id ? '-' + (notesById.value[id]?.title || id).replace(/[^\w.-]+/g, '_') : ''}.tar.gz`);
  });
}

async function importArchive(ev: Event) {
  const input = ev.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = '';
  if (!file) return;
  const form = new FormData();
  form.append('file', file);
  const created = await run(() => api<Note[]>('POST', `${props.apiBase}/import/`, form));
  if (created) {
    toast.success(`${created.length} note${created.length === 1 ? '' : 's'} imported`);
    const first = created.find((n) => !created.some((p) => p.id === n.parent));
    if (first) await router.push(props.routeTo(first.id));
  }
}

async function exportPdf(id: string) {
  await run(async () => {
    await props.session.settle();
    const { blob, filename } = await apiBlob('POST', `${props.apiBase}/${id}/export-pdf/`, {});
    download(blob, filename || 'note.pdf');
  });
}
</script>

<style scoped>
.notes-ws { display: flex; height: 100%; min-height: 0; }
.notes-sidebar { display: flex; flex-direction: column; flex-shrink: 0; min-height: 0; background: rgb(var(--v-theme-surface)); border-right: 1px solid var(--ax-line); }
.notes-sidebar-head { display: flex; align-items: center; gap: 4px; padding: 8px 8px 6px; min-height: 44px; }
.notes-search :deep(.v-field) { font-size: 13px; --v-input-control-height: 34px; }
.notes-scroll { flex: 1; overflow-y: auto; min-height: 0; }
.notes-empty { font-size: 13px; color: rgba(var(--v-theme-on-surface), 0.6); padding: 8px 16px; }
.notes-hint { font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.62); padding: 8px 14px 10px; border-top: 1px solid var(--ax-line); }
.notes-main { flex: 1; min-width: 0; overflow-y: auto; background: rgb(var(--v-theme-background)); }
.note-page { max-width: 1600px; margin: 0 auto; padding: 28px 32px 96px; }
.note-head { display: flex; align-items: center; gap: 10px; }
.note-emoji-btn { display: inline-flex; align-items: center; justify-content: center; width: 40px; height: 40px; font-size: 26px; border: 0; background: none; cursor: pointer; flex-shrink: 0; }
button.note-emoji-btn:hover { background: var(--ax-hover); }
.note-title-input { flex: 1; min-width: 0; font: 600 26px/1.25 var(--ax-font); letter-spacing: -0.01em; color: rgb(var(--v-theme-on-surface)); border: 0; outline: 0; background: none; padding: 4px 0; }
.note-title-input::placeholder { color: rgba(var(--v-theme-on-surface), 0.35); }
.note-meta { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; margin: 10px 0 18px; padding-bottom: 14px; border-bottom: 1px solid var(--ax-line); }
.notes-placeholder { padding: 64px 32px; text-align: center; color: rgba(var(--v-theme-on-surface), 0.6); }
.emoji-grid { display: grid; grid-template-columns: repeat(6, 1fr); gap: 2px; }
.emoji-cell { font-size: 20px; height: 38px; border: 0; background: none; cursor: pointer; }
.emoji-cell:hover { background: var(--ax-hover); }
@media (max-width: 760px) {
  .notes-ws { flex-direction: column; }
  .notes-sidebar { width: auto !important; flex: 1; border-right: 0; }
  .notes-ws--open .notes-sidebar, .notes-ws:not(.notes-ws--open) .notes-main { display: none; }
  .ax-resizer, .notes-hint { display: none; }
  .note-page { padding: 16px; }
}
</style>
