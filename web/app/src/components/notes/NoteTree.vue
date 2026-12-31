<template>
  <div
    ref="treeEl"
    class="note-tree"
    role="tree"
    :aria-label="ariaLabel"
    @dragover="onDragOver"
    @dragleave="onDragLeave"
    @drop="onDrop"
  >
    <div
      v-for="row in rows"
      :key="row.note.id"
      :ref="(el) => setRowEl(row.note.id, el as HTMLElement | null)"
      class="note-row"
      :class="{
        'note-row--active': row.note.id === selectedId,
        'note-row--dragging': dragging && subtree.has(row.note.id),
        'note-row--target': drop?.parent === row.note.id,
      }"
      :style="{ paddingLeft: `${PAD + row.depth * INDENT}px` }"
      role="treeitem"
      :aria-level="row.depth + 1"
      :aria-expanded="row.hasChildren ? !row.collapsed : undefined"
      :aria-selected="row.note.id === selectedId"
      :tabindex="row.note.id === tabRow ? 0 : -1"
      :draggable="canMove(row.note.id)"
      @click="emit('select', row.note.id)"
      @keydown="onKey($event, row)"
      @focus="focusId = row.note.id"
      @dragstart="onDragStart($event, row.note.id)"
      @dragend="onDragEnd"
    >
      <span v-for="d in row.depth" :key="d" class="note-guide" :style="{ left: `${PAD + (d - 1) * INDENT + 11}px` }" />
      <button
        v-if="row.hasChildren"
        type="button"
        class="note-twisty"
        tabindex="-1"
        :aria-label="row.collapsed ? 'Expand' : 'Collapse'"
        @click.stop="setNoteCollapsed(row.note.id, !row.collapsed)"
      >
        <v-icon :icon="row.collapsed ? 'mdi-chevron-right' : 'mdi-chevron-down'" size="16" />
      </button>
      <span v-else class="note-twisty" />
      <button
        v-if="row.note.checked !== null"
        type="button"
        class="note-check"
        tabindex="-1"
        :disabled="readonly"
        :aria-label="row.note.checked ? 'Mark as not done' : 'Mark as done'"
        @click.stop="emit('check', row.note.id, !row.note.checked)"
      >
        <v-icon :icon="row.note.checked ? 'mdi-checkbox-marked' : 'mdi-checkbox-blank-outline'" size="16" />
      </button>
      <span v-else-if="row.note.icon_emoji" class="note-emoji">{{ row.note.icon_emoji }}</span>
      <v-icon v-else :icon="iconFor(row)" size="16" class="note-icon" />
      <span class="note-text">
        <span class="note-title" :class="{ 'note-title--done': row.note.checked }">{{ row.note.title || 'Untitled' }}</span>
        <span v-if="row.note.assignee" class="note-assignee">@{{ row.note.assignee.username }}</span>
      </span>
      <collab-avatars v-if="clientsFor(row.note.id).length" :clients="clientsFor(row.note.id)" :size="16" :max="2" class="mr-1" />
      <v-icon v-if="row.note.has_pending_share_files" icon="mdi-file-alert-outline" size="14" color="warning" title="Shared note references files awaiting approval" class="mr-1" />
      <v-icon v-else-if="row.note.is_shared" icon="mdi-share-variant-outline" size="14" title="Shared" class="mr-1 muted" />
      <v-menu v-if="!readonly || canExport || canShare" location="bottom end">
        <template #activator="{ props: p }">
          <button v-bind="p" type="button" class="note-menu" tabindex="-1" aria-label="Note actions" @click.stop>
            <v-icon icon="mdi-dots-horizontal" size="16" />
          </button>
        </template>
        <v-list>
          <template v-if="!readonly && !structureLocked">
            <v-list-item prepend-icon="mdi-note-plus-outline" title="New sub-note" @click="emit('create', row.note.id, 'text')" />
            <v-list-item prepend-icon="mdi-draw" title="New sub-drawing" @click="emit('create', row.note.id, 'excalidraw')" />
            <v-divider class="my-1" />
            <v-list-item v-if="canMove(row.note.id)" prepend-icon="mdi-format-indent-increase" title="Indent" subtitle="Alt+→" :disabled="!canIndent(row)" @click="moveBy(row.note.id, 'indent')" />
            <v-list-item v-if="canMove(row.note.id)" prepend-icon="mdi-format-indent-decrease" title="Outdent" subtitle="Alt+←" :disabled="!canOutdent(row)" @click="moveBy(row.note.id, 'outdent')" />
            <v-list-item v-if="!isRoot(row.note.id)" prepend-icon="mdi-content-copy" title="Duplicate" @click="emit('copy', row.note.id)" />
          </template>
          <v-list-item v-if="canExport && row.note.type === 'text'" prepend-icon="mdi-file-pdf-box" title="Export PDF" @click="emit('export', row.note.id)" />
          <v-list-item v-if="canShare" prepend-icon="mdi-share-variant-outline" title="Share…" @click="emit('share', row.note.id)" />
          <template v-if="!readonly && !structureLocked && !isRoot(row.note.id)">
            <v-divider class="my-1" />
            <v-list-item prepend-icon="mdi-delete-outline" title="Delete" base-color="error" @click="emit('delete', row.note.id)" />
          </template>
        </v-list>
      </v-menu>
    </div>
    <div v-if="drop" class="note-drop-line" :style="{ top: `${drop.y}px`, left: `${PAD + drop.depth * INDENT + 6}px` }" aria-hidden="true" />
    <div v-if="filter && !rows.length" class="note-empty">No notes match “{{ filter }}”.</div>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue';
import type { CollabClientInfo, Note } from '@/api/types';
import { isNoteCollapsed, setNoteCollapsed, uiSettings } from '@/stores/settings';
import CollabAvatars from '@/components/CollabAvatars.vue';

export type NotePlacement = { id: string; parent: string | null; order: number };

const props = defineProps<{
  notes: Record<string, Note>;
  selectedId: string | null;
  readonly?: boolean;
  /** Share links cannot reorganise the tree. */
  structureLocked?: boolean;
  canShare?: boolean;
  canExport?: boolean;
  /** Shared root: shown but never moved; everything stays inside it. */
  rootId?: string | null;
  filter?: string;
  clientsFor: (noteId: string) => CollabClientInfo[];
  ariaLabel?: string;
}>();
const emit = defineEmits<{
  (e: 'select', id: string): void;
  (e: 'create', parent: string | null, type: 'text' | 'excalidraw'): void;
  (e: 'reorder', items: NotePlacement[]): void;
  (e: 'check', id: string, value: boolean): void;
  (e: 'copy', id: string): void;
  (e: 'delete', id: string): void;
  (e: 'export', id: string): void;
  (e: 'share', id: string): void;
}>();

const INDENT = 18;
const PAD = 6;

// ---- tree model ----
const parentOf = (n: Note) => (n.parent && props.notes[n.parent] ? n.parent : null);
const children = computed(() => {
  const m = new Map<string | null, Note[]>();
  for (const n of Object.values(props.notes)) {
    const p = parentOf(n);
    if (!m.has(p)) m.set(p, []);
    m.get(p)!.push(n);
  }
  for (const list of m.values()) list.sort((a, b) => a.order - b.order || a.created.localeCompare(b.created));
  return m;
});
const kids = (id: string | null) => children.value.get(id) ?? [];

/** Notes matching the filter plus their ancestors (so matches stay in context). */
const visibleByFilter = computed<Set<string> | null>(() => {
  const q = (props.filter || '').trim().toLowerCase();
  if (!q) return null;
  const keep = new Set<string>();
  for (const n of Object.values(props.notes)) {
    if (!`${n.title} ${n.text ?? ''}`.toLowerCase().includes(q)) continue;
    for (let cur: Note | undefined = n; cur && !keep.has(cur.id); cur = cur.parent ? props.notes[cur.parent] : undefined) keep.add(cur.id);
  }
  return keep;
});

type Row = { note: Note; depth: number; hasChildren: boolean; collapsed: boolean };
const rows = computed<Row[]>(() => {
  void uiSettings.collapsedNotes.length; // re-run when expand state changes
  const out: Row[] = [];
  const filter = visibleByFilter.value;
  const walk = (parent: string | null, depth: number) => {
    for (const n of kids(parent)) {
      if (filter && !filter.has(n.id)) continue;
      const hasChildren = kids(n.id).length > 0;
      const collapsed = hasChildren && !filter && isNoteCollapsed(n.id);
      out.push({ note: n, depth, hasChildren, collapsed });
      if (hasChildren && !collapsed) walk(n.id, depth + 1);
    }
  };
  walk(null, 0);
  return out;
});

const isRoot = (id: string) => !!props.rootId && id === props.rootId;
const canMove = (id: string) => !props.readonly && !props.structureLocked && !isRoot(id) && !props.filter;
const iconFor = (row: Row) => (row.note.type === 'excalidraw' ? 'mdi-draw' : row.hasChildren ? 'mdi-folder-outline' : 'mdi-note-text-outline');

function descendants(id: string): Set<string> {
  const out = new Set<string>([id]);
  const stack = [id];
  while (stack.length) for (const c of kids(stack.pop()!)) if (!out.has(c.id)) (out.add(c.id), stack.push(c.id));
  return out;
}

/** Placements that put `id` under `parent` at `index` (renumbers both sibling lists 1..n). */
function placements(id: string, parent: string | null, index: number): NotePlacement[] {
  const note = props.notes[id];
  const oldParent = parentOf(note);
  const items: NotePlacement[] = [];
  const target = kids(parent).filter((n) => n.id !== id);
  target.splice(Math.max(0, Math.min(index, target.length)), 0, note);
  target.forEach((n, i) => items.push({ id: n.id, parent, order: i + 1 }));
  if (oldParent !== parent) kids(oldParent).filter((n) => n.id !== id).forEach((n, i) => items.push({ id: n.id, parent: oldParent, order: i + 1 }));
  return items;
}

// ---- keyboard ----
const focusId = ref<string | null>(null);
const rowEls = new Map<string, HTMLElement>();
function setRowEl(id: string, el: HTMLElement | null) {
  if (el) rowEls.set(id, el);
  else rowEls.delete(id);
}
/** The row that Tab goes to: the last one with the focus, unless it was deleted, collapsed or filtered out. */
const tabRow = computed(() => [focusId.value, props.selectedId].find((id) => rows.value.some((r) => r.note.id === id)) ?? rows.value[0]?.note.id);
/** The menu of a row, as a click on its button opens it, with the focus on the first entry. */
async function openMenu(id: string) {
  const button = rowEls.get(id)?.querySelector<HTMLElement>('.note-menu');
  if (!button) return;
  button.click();
  // The menu takes a few frames to appear, and only then takes the focus.
  for (let i = 0; i < 20; i++) {
    await new Promise(requestAnimationFrame);
    const first = document.getElementById(button.getAttribute('aria-owns') ?? '')?.querySelector<HTMLElement>('.v-list-item');
    first?.focus();
    if (first && document.activeElement === first) return;
  }
}
function focusRow(id: string | undefined) {
  if (!id) return;
  focusId.value = id;
  rowEls.get(id)?.focus();
}

function canIndent(row: Row) {
  const sibs = kids(parentOf(row.note));
  return sibs.findIndex((n) => n.id === row.note.id) > 0;
}
function canOutdent(row: Row) {
  const p = parentOf(row.note);
  return !!p && p !== props.rootId;
}
function moveBy(id: string, dir: 'up' | 'down' | 'indent' | 'outdent') {
  const note = props.notes[id];
  const parent = parentOf(note);
  const sibs = kids(parent);
  const i = sibs.findIndex((n) => n.id === id);
  if (dir === 'up' && i > 0) emit('reorder', placements(id, parent, i - 1));
  else if (dir === 'down' && i < sibs.length - 1) emit('reorder', placements(id, parent, i + 1));
  else if (dir === 'indent' && i > 0) {
    const newParent = sibs[i - 1].id;
    setNoteCollapsed(newParent, false);
    emit('reorder', placements(id, newParent, kids(newParent).length));
  } else if (dir === 'outdent' && parent && parent !== props.rootId) {
    const grand = parentOf(props.notes[parent]);
    emit('reorder', placements(id, grand, kids(grand).findIndex((n) => n.id === parent) + 1));
  }
}

function onKey(e: KeyboardEvent, row: Row) {
  if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
    e.preventDefault();
    return void openMenu(row.note.id);
  }
  const idx = rows.value.findIndex((r) => r.note.id === row.note.id);
  if (e.altKey && canMove(row.note.id)) {
    const dir = ({ ArrowUp: 'up', ArrowDown: 'down', ArrowRight: 'indent', ArrowLeft: 'outdent' } as const)[e.key as 'ArrowUp'];
    if (dir) {
      e.preventDefault();
      moveBy(row.note.id, dir);
      return;
    }
  }
  switch (e.key) {
    case 'ArrowDown':
      e.preventDefault();
      focusRow(rows.value[idx + 1]?.note.id);
      break;
    case 'ArrowUp':
      e.preventDefault();
      focusRow(rows.value[idx - 1]?.note.id);
      break;
    case 'ArrowRight':
      e.preventDefault();
      if (row.collapsed) setNoteCollapsed(row.note.id, false);
      else if (row.hasChildren) focusRow(rows.value[idx + 1]?.note.id);
      break;
    case 'ArrowLeft':
      e.preventDefault();
      if (row.hasChildren && !row.collapsed) setNoteCollapsed(row.note.id, true);
      else focusRow(parentOf(row.note) ?? undefined);
      break;
    case 'Enter':
    case ' ':
      e.preventDefault();
      emit('select', row.note.id);
      break;
  }
}

// ---- drag and drop: the gap between rows sets the position, pointer x sets the depth ----
const treeEl = ref<HTMLElement>();
const dragging = ref<string | null>(null);
const subtree = ref<Set<string>>(new Set());
const drop = ref<{ parent: string | null; index: number; depth: number; y: number } | null>(null);
let expandTimer: number | undefined;
let expandFor: string | null = null;

function onDragStart(e: DragEvent, id: string) {
  if (!canMove(id)) return;
  dragging.value = id;
  subtree.value = descendants(id);
  e.dataTransfer?.setData('text/x-axiom-note', id);
  if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
}
function onDragEnd() {
  dragging.value = null;
  drop.value = null;
  window.clearTimeout(expandTimer);
  expandFor = null;
}
function onDragLeave(e: DragEvent) {
  if (!treeEl.value?.contains(e.relatedTarget as Node | null)) drop.value = null;
}

function onDragOver(e: DragEvent) {
  const moving = dragging.value;
  if (!moving || !treeEl.value) return;
  const treeRect = treeEl.value.getBoundingClientRect();
  // Rows the note can land between: everything except the dragged subtree.
  const candidates = rows.value.filter((r) => !subtree.value.has(r.note.id));
  // Gap index g: insert before candidates[g].
  let g = candidates.length;
  let hovered: Row | null = null;
  for (let i = 0; i < candidates.length; i++) {
    const el = rowEls.get(candidates[i].note.id);
    if (!el) continue;
    const r = el.getBoundingClientRect();
    if (e.clientY < r.top + r.height / 2) {
      g = i;
      if (e.clientY >= r.top) hovered = candidates[i];
      break;
    }
    if (e.clientY < r.bottom) hovered = candidates[i];
  }
  const prev = candidates[g - 1] ?? null;
  const next = candidates[g] ?? null;
  const rootDepth = props.rootId ? 1 : 0;
  const maxDepth = prev ? prev.depth + 1 : rootDepth;
  const minDepth = Math.max(rootDepth, next ? next.depth : rootDepth);
  const wanted = Math.round((e.clientX - treeRect.left - PAD - 12) / INDENT);
  const depth = Math.max(Math.min(wanted, maxDepth), Math.min(minDepth, maxDepth));
  if (!prev && props.rootId) return; // nothing goes above the shared root

  // Parent at that depth: prev itself (first child) or one of prev's ancestors.
  let parent: string | null = null;
  let index = 0;
  if (prev) {
    if (depth === prev.depth + 1) {
      parent = prev.note.id;
      index = 0;
    } else {
      let anchor: Note = prev.note;
      for (let d = prev.depth; d > depth; d--) anchor = props.notes[anchor.parent!];
      parent = parentOf(anchor);
      index = kids(parent).filter((n) => n.id !== moving).findIndex((n) => n.id === anchor.id) + 1;
    }
  }
  e.preventDefault();
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
  const yEl = prev ? rowEls.get(prev.note.id) : next ? rowEls.get(next.note.id) : null;
  const yRect = yEl?.getBoundingClientRect();
  const y = yRect ? (prev ? yRect.bottom : yRect.top) - treeRect.top + treeEl.value.scrollTop : 0;
  drop.value = { parent, index, depth, y };

  // Hovering a collapsed note for a moment opens it.
  const target = hovered && hovered.collapsed ? hovered.note.id : null;
  if (target !== expandFor) {
    window.clearTimeout(expandTimer);
    expandFor = target;
    if (target) expandTimer = window.setTimeout(() => setNoteCollapsed(target, false), 700);
  }
}

function onDrop(e: DragEvent) {
  e.preventDefault();
  const moving = dragging.value;
  const target = drop.value;
  onDragEnd();
  if (!moving || !target) return;
  const note = props.notes[moving];
  const samePlace = parentOf(note) === target.parent && kids(target.parent).findIndex((n) => n.id === moving) === target.index;
  if (samePlace) return;
  if (target.parent) setNoteCollapsed(target.parent, false);
  emit('reorder', placements(moving, target.parent, target.index));
}
onBeforeUnmount(() => window.clearTimeout(expandTimer));
</script>

<style scoped>
.note-tree { position: relative; padding: 2px 0 24px; min-height: 100%; }
.note-row {
  position: relative; display: flex; align-items: center; gap: 4px; min-height: 32px; padding-right: 4px; margin: 0 6px;
  cursor: pointer; font-size: 14px; color: rgba(var(--v-theme-on-surface), 0.88); outline-offset: -2px;
}
.note-row:hover { background: var(--ax-hover); }
.note-row--active { background: rgb(var(--v-theme-primary)); --v-theme-on-surface: var(--v-theme-on-primary); color: rgb(var(--v-theme-on-surface)); }
.note-row--target { background: var(--ax-selected); }
.note-row--dragging { opacity: 0.4; }
.note-row[draggable='true']:active { cursor: grabbing; }
/* Indent guides: one hairline per ancestor level */
.note-guide { position: absolute; top: 0; bottom: 0; width: 1px; background: var(--ax-line); pointer-events: none; }
.note-twisty, .note-check, .note-menu {
  display: inline-flex; align-items: center; justify-content: center; width: 22px; height: 22px; flex-shrink: 0;
  border: 0; background: none; padding: 0; color: rgba(var(--v-theme-on-surface), 0.6); cursor: pointer;
}
.note-twisty:hover, .note-check:hover:not(:disabled), .note-menu:hover { background: rgba(var(--v-theme-on-surface), 0.08); color: rgb(var(--v-theme-on-surface)); }
.note-check:disabled { cursor: default; }
.note-emoji { width: 22px; text-align: center; flex-shrink: 0; font-size: 15px; }
.note-icon { width: 22px; flex-shrink: 0; opacity: 0.55; }
.note-text { flex: 1; min-width: 0; display: flex; align-items: baseline; gap: 6px; }
.note-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.note-title--done { text-decoration: line-through; color: rgba(var(--v-theme-on-surface), 0.62); }
.note-assignee { font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.62); white-space: nowrap; }
.note-menu { opacity: 0; }
.note-row:hover .note-menu, .note-row--active .note-menu, .note-row:focus-visible .note-menu, .note-menu[aria-expanded='true'] { opacity: 1; }
.note-drop-line { position: absolute; right: 8px; height: 2px; margin-top: -1px; background: rgb(var(--v-theme-primary)); pointer-events: none; z-index: 2; }
.note-drop-line::before { content: ''; position: absolute; left: -4px; top: -3px; width: 8px; height: 8px; border: 2px solid rgb(var(--v-theme-primary)); background: rgb(var(--v-theme-surface)); }
.note-empty { font-size: 13px; color: rgba(var(--v-theme-on-surface), 0.6); padding: 8px 16px; }
</style>
