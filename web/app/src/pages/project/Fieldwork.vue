<template>
  <div
    class="fw"
    :class="{ 'fw--dropping': osDrag }"
    @dragenter="onOsDragEnter"
    @dragover="onOsDragOver"
    @dragleave="onOsDragLeave"
    @drop="onOsDrop"
  >
    <div class="fw-head">
      <nav class="fw-path" aria-label="Folder">
        <template v-for="(c, i) in path" :key="c.id ?? 'root'">
          <v-icon v-if="i > 0" icon="mdi-chevron-right" size="16" class="muted" />
          <router-link
            :to="folderRoute(c.id)"
            class="fw-crumb"
            :class="{ 'fw-crumb--current': i === path.length - 1, 'fw-crumb--target': moveTarget === (c.id ?? 'root') }"
            @dragover="onItemDragOver($event, c.id ?? 'root')"
            @dragleave="moveTarget = null"
            @drop.stop="onItemDrop($event, c.id)"
          >
            <v-icon v-if="i === 0" icon="mdi-folder-open-outline" size="18" class="mr-1" />{{ c.name }}
          </router-link>
        </template>
      </nav>
      <v-spacer />
      <v-text-field v-model="filter" placeholder="Filter" prepend-inner-icon="mdi-magnify" density="compact" variant="solo-filled" flat clearable hide-details class="fw-filter" />
      <template v-if="canWrite">
        <v-btn variant="tonal" prepend-icon="mdi-folder-plus-outline" @click="startNewFolder">New folder</v-btn>
        <v-menu>
          <template #activator="{ props: p }">
            <v-btn v-bind="p" color="primary" prepend-icon="mdi-upload">Upload</v-btn>
          </template>
          <v-list>
            <v-list-item prepend-icon="mdi-file-upload-outline" title="Files…" @click="fileInput?.click()" />
            <v-list-item prepend-icon="mdi-folder-upload-outline" title="Folder…" @click="folderInput?.click()" />
          </v-list>
        </v-menu>
      </template>
      <v-btn variant="text" prepend-icon="mdi-download" :href="archiveUrl(folderId)" :disabled="!items.length">Download {{ folderId ? 'folder' : 'all' }}</v-btn>
      <input ref="fileInput" type="file" multiple hidden @change="onPick" />
      <input ref="folderInput" type="file" multiple webkitdirectory hidden @change="onPick" />
    </div>

    <div v-if="selected.size" class="fw-bulk">
      <span>{{ selected.size }} selected</span>
      <v-spacer />
      <v-btn v-if="canWrite" size="small" variant="text" color="error" prepend-icon="mdi-delete-outline" @click="confirmDelete([...selected])">Delete</v-btn>
      <v-btn size="small" variant="text" @click="selected.clear()">Clear selection</v-btn>
    </div>

    <div class="fw-table-wrap">
      <table v-if="rows.length || newFolder !== null" class="fw-table">
        <thead>
          <tr>
            <th class="fw-check"><v-checkbox-btn :model-value="allSelected" :indeterminate="!!selected.size && !allSelected" density="compact" aria-label="Select all" @update:model-value="toggleAll" /></th>
            <th>
              <button type="button" class="fw-sort" @click="setSort('name')">Name<v-icon v-if="sort.key === 'name'" :icon="sort.desc ? 'mdi-arrow-down' : 'mdi-arrow-up'" size="14" /></button>
            </th>
            <th class="fw-num">
              <button type="button" class="fw-sort" @click="setSort('size')">Size<v-icon v-if="sort.key === 'size'" :icon="sort.desc ? 'mdi-arrow-down' : 'mdi-arrow-up'" size="14" /></button>
            </th>
            <th class="hide-sm">Added by</th>
            <th class="hide-sm">
              <button type="button" class="fw-sort" @click="setSort('updated')">Modified<v-icon v-if="sort.key === 'updated'" :icon="sort.desc ? 'mdi-arrow-down' : 'mdi-arrow-up'" size="14" /></button>
            </th>
            <th class="fw-actions" />
          </tr>
        </thead>
        <tbody>
          <tr v-if="newFolder !== null" class="fw-row">
            <td />
            <td colspan="5">
              <div class="d-flex align-center" style="gap: 8px">
                <v-icon icon="mdi-folder" color="primary" size="20" />
                <v-text-field
                  v-model="newFolder"
                  autofocus
                  density="compact"
                  hide-details
                  placeholder="Folder name"
                  style="max-width: 360px"
                  @keydown.enter="createFolder"
                  @keydown.esc="newFolder = null"
                />
                <v-btn size="small" color="primary" :disabled="!newFolder?.trim()" @click="createFolder">Create</v-btn>
                <v-btn size="small" variant="text" @click="newFolder = null">Cancel</v-btn>
              </div>
            </td>
          </tr>
          <tr
            v-for="it in rows"
            :key="it.id"
            class="fw-row"
            :class="{ 'fw-row--selected': selected.has(it.id), 'fw-row--target': moveTarget === it.id, 'fw-row--dragging': dragIds.includes(it.id) }"
            :draggable="canWrite && renaming !== it.id"
            @dragstart="onItemDragStart($event, it)"
            @dragend="onItemDragEnd"
            @dragover="it.kind === 'folder' && onItemDragOver($event, it.id)"
            @dragleave="moveTarget = null"
            @drop.stop="it.kind === 'folder' && onItemDrop($event, it.id)"
            @dblclick="open(it)"
          >
            <td class="fw-check"><v-checkbox-btn :model-value="selected.has(it.id)" density="compact" :aria-label="`Select ${it.name}`" @update:model-value="toggle(it.id)" /></td>
            <td class="fw-name">
              <v-icon :icon="iconFor(it)" :color="it.kind === 'folder' ? 'primary' : undefined" size="20" class="mr-2" :class="{ muted: it.kind !== 'folder' }" />
              <v-text-field
                v-if="renaming === it.id"
                v-model="renameValue"
                autofocus
                density="compact"
                hide-details
                style="max-width: 420px"
                @keydown.enter="commitRename(it)"
                @keydown.esc="renaming = null"
                @blur="commitRename(it)"
                @click.stop
              />
              <button v-else type="button" class="fw-link" @click="open(it)">{{ it.name }}</button>
            </td>
            <td class="fw-num mono">{{ it.kind === 'folder' ? folderCount(it.id) : bytes(it.size) }}</td>
            <td class="hide-sm muted">{{ it.created_by?.username ?? '' }}</td>
            <td class="hide-sm muted" :title="dateTime(it.updated)">{{ relative(it.updated) }}</td>
            <td class="fw-actions">
              <v-menu location="bottom end">
                <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-dots-horizontal" size="small" variant="text" :aria-label="`Actions for ${it.name}`" /></template>
                <v-list>
                  <v-list-item v-if="it.kind === 'file'" prepend-icon="mdi-download" title="Download" :href="downloadUrl(it.id)" />
                  <v-list-item v-else prepend-icon="mdi-download" title="Download as archive" :href="archiveUrl(it.id)" />
                  <template v-if="canWrite">
                    <v-list-item prepend-icon="mdi-rename-outline" title="Rename" @click="startRename(it)" />
                    <v-list-item prepend-icon="mdi-folder-move-outline" title="Move to…" @click="startMove([it.id])" />
                    <v-divider class="my-1" />
                    <v-list-item prepend-icon="mdi-delete-outline" title="Delete" base-color="error" @click="confirmDelete([it.id])" />
                  </template>
                </v-list>
              </v-menu>
            </td>
          </tr>
        </tbody>
      </table>
      <div v-else-if="loaded" class="fw-empty">
        <v-icon icon="mdi-folder-outline" size="44" class="muted mb-2" />
        <div class="mb-1">{{ filter ? `Nothing matches “${filter}”.` : folderId ? 'This folder is empty.' : 'No fieldwork files yet.' }}</div>
        <div v-if="canWrite && !filter" class="ax-meta mb-3">Drop scan output, screenshots or other evidence here, or use Upload.</div>
        <v-btn v-if="canWrite && !filter" color="primary" variant="tonal" prepend-icon="mdi-upload" @click="fileInput?.click()">Upload files</v-btn>
      </div>
      <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
    </div>

    <div v-if="uploads.length" class="fw-uploads" role="status" aria-live="polite">
      <div class="d-flex align-center mb-1">
        <span class="font-weight-medium">Uploads</span>
        <v-spacer />
        <v-btn v-if="!uploading" size="x-small" variant="text" @click="uploads = []">Close</v-btn>
      </div>
      <div v-for="u in uploads" :key="u.key" class="fw-upload">
        <span class="text-truncate" style="min-width: 0; flex: 1">{{ u.name }}</span>
        <v-icon v-if="u.error" icon="mdi-alert-circle-outline" color="error" size="16" :title="u.error" />
        <v-icon v-else-if="u.done" icon="mdi-check" color="success" size="16" />
        <v-progress-linear v-else :model-value="u.progress * 100" color="primary" height="4" rounded style="width: 80px; flex: none" />
      </div>
    </div>

    <div v-if="osDrag" class="fw-dropzone" aria-hidden="true">
      <v-icon icon="mdi-upload" size="36" />
      <div>Drop to upload into {{ path[path.length - 1].name }}</div>
    </div>

    <v-dialog v-model="moveDialog" max-width="440">
      <v-card title="Move to">
        <v-card-text>
          <v-list density="compact" class="fw-move-list">
            <v-list-item :active="moveDest === null" prepend-icon="mdi-folder-open-outline" title="Fieldwork (top level)" @click="moveDest = null" />
            <v-list-item
              v-for="f in moveChoices"
              :key="f.item.id"
              :active="moveDest === f.item.id"
              prepend-icon="mdi-folder-outline"
              :title="f.item.name"
              :style="{ paddingLeft: `${16 + f.depth * 18}px` }"
              @click="moveDest = f.item.id"
            />
          </v-list>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="moveDialog = false">Cancel</v-btn>
          <v-btn color="primary" variant="flat" @click="doMove(moveIds, moveDest)">Move</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>

    <v-dialog v-model="deleteDialog" max-width="440">
      <v-card :title="deleteIds.length === 1 ? 'Delete this item?' : `Delete ${deleteIds.length} items?`">
        <v-card-text>
          {{ deleteSummary }} Folders are deleted with everything in them. This cannot be undone.
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="deleteDialog = false">Cancel</v-btn>
          <v-btn color="error" variant="flat" @click="doDelete">Delete</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>

    <v-dialog v-model="previewOpen" max-width="1200">
      <v-card v-if="preview">
        <div class="d-flex align-center pa-3" style="gap: 8px">
          <span class="font-weight-medium text-truncate">{{ preview.name }}</span>
          <v-spacer />
          <v-btn variant="text" prepend-icon="mdi-download" :href="downloadUrl(preview.id)">Download</v-btn>
          <v-btn icon="mdi-close" variant="text" aria-label="Close" @click="previewOpen = false" />
        </div>
        <img :src="`${downloadUrl(preview.id)}?inline`" :alt="preview.name" class="fw-preview-img" />
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api, ApiError, apiUpload } from '@/api/client';
import type { FieldworkItem } from '@/api/types';
import { useProjectStore } from '@/stores/project';
import { useToastStore } from '@/stores/toast';
import { bytes, dateTime, relative } from '@/util/format';

const route = useRoute();
const router = useRouter();
const store = useProjectStore();
const toast = useToastStore();
const projectId = computed(() => String(route.params.projectId));
const folderId = computed(() => (route.params.folderId ? String(route.params.folderId) : null));
const base = computed(() => `/api/v1/pentestprojects/${projectId.value}/fieldwork`);
const canWrite = computed(() => !store.readonly);

const items = ref<FieldworkItem[]>([]);
const loaded = ref(false);
const byId = computed(() => new Map(items.value.map((i) => [i.id, i])));
const filter = ref<string | null>('');

async function load() {
  try {
    items.value = await api<FieldworkItem[]>('GET', `${base.value}/`);
    loaded.value = true;
    for (const id of [...selected]) if (!byId.value.has(id)) selected.delete(id);
    if (folderId.value && !byId.value.has(folderId.value)) void router.replace(folderRoute(null));
  } catch (e) {
    toast.error(e);
  }
}
// Others may add files too: refresh while the page is visible.
let timer: number | undefined;
onMounted(() => {
  void load();
  timer = window.setInterval(() => {
    if (document.visibilityState === 'visible' && !uploading.value && renaming.value === null) void load();
  }, 5000);
});
onBeforeUnmount(() => window.clearInterval(timer));
watch(projectId, () => {
  loaded.value = false;
  void load();
});

const folderRoute = (id: string | null) => ({ name: 'project-fieldwork', params: { projectId: projectId.value, folderId: id ?? '' } });
const downloadUrl = (id: string) => `${base.value}/${id}/download/`;
const archiveUrl = (id: string | null) => `${base.value}/archive/${id ? `?folder=${id}` : ''}`;

const path = computed(() => {
  const out: { id: string | null; name: string }[] = [];
  for (let cur = folderId.value ? byId.value.get(folderId.value) : undefined; cur; cur = cur.parent ? byId.value.get(cur.parent) : undefined) out.unshift({ id: cur.id, name: cur.name });
  return [{ id: null, name: 'Fieldwork' }, ...out];
});

// ---- listing ----
const sort = reactive({ key: 'name' as 'name' | 'size' | 'updated', desc: false });
function setSort(key: 'name' | 'size' | 'updated') {
  if (sort.key === key) sort.desc = !sort.desc;
  else Object.assign(sort, { key, desc: key !== 'name' });
}
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
const rows = computed(() => {
  const q = (filter.value || '').trim().toLowerCase();
  // With a filter, search the whole tree below the current folder.
  const inScope = (it: FieldworkItem) => {
    if (!q) return it.parent === folderId.value;
    if (!it.name.toLowerCase().includes(q)) return false;
    for (let p = it.parent; p; p = byId.value.get(p)?.parent ?? null) if (p === folderId.value) return true;
    return folderId.value === null;
  };
  const list = items.value.filter(inScope);
  const dir = sort.desc ? -1 : 1;
  return list.sort((a, b) => {
    if (a.kind !== b.kind) return a.kind === 'folder' ? -1 : 1;
    if (sort.key === 'size') return (a.size - b.size) * dir || collator.compare(a.name, b.name);
    if (sort.key === 'updated') return a.updated.localeCompare(b.updated) * dir;
    return collator.compare(a.name, b.name) * dir;
  });
});
function folderCount(id: string) {
  const n = items.value.filter((i) => i.parent === id).length;
  return n === 1 ? '1 item' : `${n} items`;
}
const IMAGE = /\.(png|jpe?g|gif|webp)$/i;
function iconFor(it: FieldworkItem) {
  if (it.kind === 'folder') return 'mdi-folder';
  const n = it.name.toLowerCase();
  if (IMAGE.test(n)) return 'mdi-file-image-outline';
  if (/\.(xml|json|ya?ml|csv|nessus|gnmap|nmap|txt|log|md)$/.test(n)) return 'mdi-file-document-outline';
  if (/\.(pcap|pcapng|cap)$/.test(n)) return 'mdi-lan';
  if (/\.(zip|tar|gz|tgz|7z|rar)$/.test(n)) return 'mdi-folder-zip-outline';
  if (/\.pdf$/.test(n)) return 'mdi-file-pdf-box';
  return 'mdi-file-outline';
}
const preview = ref<FieldworkItem | null>(null);
const previewOpen = ref(false);
function open(it: FieldworkItem) {
  if (it.kind === 'folder') {
    filter.value = '';
    void router.push(folderRoute(it.id));
  } else if (IMAGE.test(it.name)) {
    preview.value = it;
    previewOpen.value = true;
  } else {
    window.location.href = downloadUrl(it.id);
  }
}

// ---- selection ----
const selected = reactive(new Set<string>());
const allSelected = computed(() => rows.value.length > 0 && rows.value.every((r) => selected.has(r.id)));
function toggle(id: string) {
  if (selected.has(id)) selected.delete(id);
  else selected.add(id);
}
function toggleAll(on: boolean | null) {
  for (const r of rows.value) on ? selected.add(r.id) : selected.delete(r.id);
}
watch(folderId, () => selected.clear());

// ---- folders, rename ----
const newFolder = ref<string | null>(null);
function startNewFolder() {
  newFolder.value = '';
}
async function createFolder() {
  const name = (newFolder.value || '').trim();
  if (!name) return;
  try {
    await api('POST', `${base.value}/folders/`, { name, parent: folderId.value });
    newFolder.value = null;
    await load();
  } catch (e) {
    toast.error(e);
  }
}
const renaming = ref<string | null>(null);
const renameValue = ref('');
function startRename(it: FieldworkItem) {
  renaming.value = it.id;
  renameValue.value = it.name;
}
async function commitRename(it: FieldworkItem) {
  if (renaming.value !== it.id) return;
  renaming.value = null;
  const name = renameValue.value.trim();
  if (!name || name === it.name) return;
  try {
    await api('PATCH', `${base.value}/${it.id}/`, { name });
    await load();
  } catch (e) {
    toast.error(e);
  }
}

// ---- move ----
const moveDialog = ref(false);
const moveIds = ref<string[]>([]);
const moveDest = ref<string | null>(null);
function startMove(ids: string[]) {
  moveIds.value = ids;
  moveDest.value = folderId.value;
  moveDialog.value = true;
}
/** Folders the selection can go to (not into itself or below). */
const moveChoices = computed(() => {
  const banned = new Set(moveIds.value);
  const out: { item: FieldworkItem; depth: number }[] = [];
  const walk = (parent: string | null, depth: number) => {
    const folders = items.value.filter((i) => i.kind === 'folder' && i.parent === parent && !banned.has(i.id)).sort((a, b) => collator.compare(a.name, b.name));
    for (const f of folders) {
      out.push({ item: f, depth });
      walk(f.id, depth + 1);
    }
  };
  walk(null, 0);
  return out;
});
async function doMove(ids: string[], dest: string | null) {
  moveDialog.value = false;
  const failed: string[] = [];
  for (const id of ids) {
    if (byId.value.get(id)?.parent === dest || id === dest) continue;
    try {
      await api('PATCH', `${base.value}/${id}/`, { parent: dest });
    } catch (e) {
      failed.push(e instanceof ApiError ? e.messages.join(' ') : String(e));
    }
  }
  if (failed.length) toast.error(failed.join('\n'));
  selected.clear();
  await load();
}

// Drag rows onto a folder row or a breadcrumb to move them.
const dragIds = ref<string[]>([]);
const moveTarget = ref<string | null>(null);
function onItemDragStart(e: DragEvent, it: FieldworkItem) {
  dragIds.value = selected.has(it.id) ? [...selected] : [it.id];
  e.dataTransfer?.setData('text/x-axiom-fieldwork', dragIds.value.join(','));
  if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
}
function onItemDragEnd() {
  dragIds.value = [];
  moveTarget.value = null;
}
function onItemDragOver(e: DragEvent, target: string) {
  if (!dragIds.value.length || dragIds.value.includes(target)) return;
  e.preventDefault();
  moveTarget.value = target;
}
function onItemDrop(e: DragEvent, target: string | null) {
  if (!dragIds.value.length) return;
  e.preventDefault();
  const ids = dragIds.value;
  onItemDragEnd();
  void doMove(ids, target);
}

// ---- delete ----
const deleteDialog = ref(false);
const deleteIds = ref<string[]>([]);
const deleteSummary = computed(() => {
  const names = deleteIds.value.map((id) => byId.value.get(id)?.name).filter(Boolean);
  return names.length <= 3 ? `“${names.join('”, “')}” will be deleted.` : `${names.slice(0, 3).join(', ')} and ${names.length - 3} more will be deleted.`;
});
function confirmDelete(ids: string[]) {
  deleteIds.value = ids;
  deleteDialog.value = true;
}
async function doDelete() {
  deleteDialog.value = false;
  for (const id of deleteIds.value) {
    try {
      await api('DELETE', `${base.value}/${id}/`);
    } catch (e) {
      if (!(e instanceof ApiError && e.status === 404)) toast.error(e);
    }
  }
  selected.clear();
  await load();
}

// ---- upload: picker, folder picker, or files dropped from the desktop ----
type Upload = { key: number; name: string; progress: number; done: boolean; error: string };
const uploads = ref<Upload[]>([]);
const uploading = ref(false);
const fileInput = ref<HTMLInputElement>();
const folderInput = ref<HTMLInputElement>();
let uploadKey = 0;

/** Create (or reuse) the folders of a relative path below `parent`; returns the last folder's id. */
async function ensureFolders(parent: string | null, dirs: string[]): Promise<string | null> {
  let cur = parent;
  for (const name of dirs) {
    // Names are unique per folder ignoring case (server rule).
    const existing = items.value.find((i) => i.kind === 'folder' && i.parent === cur && i.name.toLowerCase() === name.toLowerCase());
    if (existing) {
      cur = existing.id;
      continue;
    }
    const created = await api<FieldworkItem>('POST', `${base.value}/folders/`, { name, parent: cur });
    items.value.push(created);
    cur = created.id;
  }
  return cur;
}

async function uploadFiles(files: { file: File; dirs: string[] }[]) {
  if (!canWrite.value || !files.length) return;
  uploading.value = true;
  const target = folderId.value;
  const entries = files.map(({ file, dirs }) => ({ file, dirs, u: reactive<Upload>({ key: uploadKey++, name: [...dirs, file.name].join('/'), progress: 0, done: false, error: '' }) }));
  uploads.value = [...uploads.value.filter((u) => !u.done), ...entries.map((e) => e.u)];
  for (const { file, dirs, u } of entries) {
    try {
      const parent = await ensureFolders(target, dirs);
      const fd = new FormData();
      if (parent) fd.append('parent', parent);
      fd.append('file', file, file.name);
      await apiUpload(`${base.value}/upload/`, fd, (p) => (u.progress = p));
      u.done = true;
    } catch (e) {
      u.error = e instanceof ApiError ? e.messages.join(' ') : String(e);
    }
  }
  uploading.value = false;
  await load();
  if (uploads.value.every((u) => u.done)) setTimeout(() => (uploads.value = uploads.value.filter((u) => !u.done)), 2500);
}

function onPick(e: Event) {
  const input = e.target as HTMLInputElement;
  const files = Array.from(input.files ?? []).map((file) => {
    const rel = (file as File & { webkitRelativePath?: string }).webkitRelativePath || '';
    return { file, dirs: rel ? rel.split('/').slice(0, -1) : [] };
  });
  input.value = '';
  void uploadFiles(files);
}

const osDrag = ref(false);
let dragDepth = 0;
const isOsFileDrag = (e: DragEvent) => !dragIds.value.length && Array.from(e.dataTransfer?.types ?? []).includes('Files');
function onOsDragEnter(e: DragEvent) {
  if (!isOsFileDrag(e) || !canWrite.value) return;
  dragDepth++;
  osDrag.value = true;
}
function onOsDragOver(e: DragEvent) {
  if (!isOsFileDrag(e) || !canWrite.value) return;
  e.preventDefault();
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
}
function onOsDragLeave(e: DragEvent) {
  if (!isOsFileDrag(e)) return;
  dragDepth = Math.max(0, dragDepth - 1);
  if (!dragDepth) osDrag.value = false;
}

/** Walk dropped folders (webkitGetAsEntry) so their structure is kept. */
async function collect(entry: FileSystemEntry, dirs: string[], out: { file: File; dirs: string[] }[]) {
  if (entry.isFile) {
    const file = await new Promise<File>((res, rej) => (entry as FileSystemFileEntry).file(res, rej));
    out.push({ file, dirs });
  } else if (entry.isDirectory) {
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    for (;;) {
      const batch = await new Promise<FileSystemEntry[]>((res, rej) => reader.readEntries(res, rej));
      if (!batch.length) break;
      for (const child of batch) await collect(child, [...dirs, entry.name], out);
    }
  }
}
async function onOsDrop(e: DragEvent) {
  if (!isOsFileDrag(e) || !canWrite.value) return;
  e.preventDefault();
  dragDepth = 0;
  osDrag.value = false;
  const out: { file: File; dirs: string[] }[] = [];
  const entries = Array.from(e.dataTransfer?.items ?? [])
    .map((i) => i.webkitGetAsEntry?.())
    .filter((x): x is FileSystemEntry => !!x);
  if (entries.length) for (const en of entries) await collect(en, [], out);
  else for (const f of Array.from(e.dataTransfer?.files ?? [])) out.push({ file: f, dirs: [] });
  void uploadFiles(out);
}
</script>

<style scoped>
.fw { position: relative; padding: 20px 32px 64px; min-height: 100%; }
.fw-head { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; margin-bottom: 16px; }
.fw-path { display: flex; align-items: center; gap: 2px; min-width: 0; flex-wrap: wrap; }
.fw-crumb { display: inline-flex; align-items: center; font-size: 18px; font-weight: 600; color: rgba(var(--v-theme-on-surface), 0.6); text-decoration: none; padding: 2px 6px; border-radius: var(--ax-radius-sm); }
.fw-crumb:hover { background: var(--ax-hover); color: rgb(var(--v-theme-on-surface)); }
.fw-crumb--current { color: rgb(var(--v-theme-on-surface)); }
.fw-crumb--target { background: var(--ax-selected); outline: 2px dashed rgb(var(--v-theme-primary)); }
.fw-filter { max-width: 240px; }
.fw-filter :deep(.v-field) { border-radius: var(--ax-radius); --v-input-control-height: 36px; }
.fw-bulk { display: flex; align-items: center; gap: 8px; padding: 6px 12px; margin-bottom: 8px; border-radius: var(--ax-radius); background: var(--ax-selected); font-size: 14px; }
.fw-table-wrap { background: rgb(var(--v-theme-surface)); border: 1px solid var(--ax-line); border-radius: var(--ax-radius); overflow-x: auto; }
.fw-table { width: 100%; border-collapse: collapse; font-size: 14px; }
.fw-table th { text-align: left; font-weight: 600; font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.6); padding: 8px 12px; border-bottom: 1px solid var(--ax-line); white-space: nowrap; }
.fw-table td { padding: 4px 12px; border-bottom: 1px solid var(--ax-line); height: 44px; }
.fw-table tbody tr:last-child td { border-bottom: 0; }
.fw-row:hover { background: var(--ax-hover); }
.fw-row--selected { background: var(--ax-selected); }
.fw-row--target { background: var(--ax-selected); outline: 2px dashed rgb(var(--v-theme-primary)); outline-offset: -2px; }
.fw-row--dragging { opacity: 0.45; }
.fw-check { width: 44px; padding-right: 0 !important; }
.fw-name { display: flex; align-items: center; min-width: 240px; }
.fw-link { border: 0; background: none; padding: 0; color: inherit; font: inherit; cursor: pointer; text-align: left; overflow-wrap: anywhere; }
.fw-link:hover { color: rgb(var(--v-theme-primary)); text-decoration: underline; }
.fw-num { text-align: right; white-space: nowrap; width: 110px; }
.fw-actions { width: 52px; text-align: right; }
.fw-sort { border: 0; background: none; font: inherit; color: inherit; cursor: pointer; display: inline-flex; align-items: center; gap: 2px; padding: 0; }
.fw-empty { display: flex; flex-direction: column; align-items: center; padding: 56px 16px; text-align: center; }
.fw-uploads { position: fixed; right: 24px; bottom: 24px; width: 340px; max-height: 40vh; overflow-y: auto; z-index: 10; padding: 12px 14px; border-radius: var(--ax-radius); background: rgb(var(--v-theme-surface)); border: 1px solid var(--ax-line); box-shadow: 0 8px 24px rgba(0, 0, 0, 0.18); font-size: 13px; }
.fw-upload { display: flex; align-items: center; gap: 8px; padding: 3px 0; }
.fw-dropzone { position: absolute; inset: 8px; z-index: 5; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px; border: 2px dashed rgb(var(--v-theme-primary)); border-radius: var(--ax-radius); background: rgba(var(--v-theme-primary), 0.08); color: rgb(var(--v-theme-primary)); font-weight: 600; pointer-events: none; }
.fw-move-list { max-height: 360px; overflow-y: auto; }
.fw-preview-img { display: block; max-width: 100%; max-height: 78vh; margin: 0 auto; object-fit: contain; background: rgba(var(--v-theme-on-surface), 0.04); }
@media (max-width: 760px) {
  .fw { padding: 16px; }
  .hide-sm { display: none; }
}
</style>
