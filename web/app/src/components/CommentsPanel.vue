<template>
  <div class="comments-panel d-flex flex-column fill-height">
    <div class="d-flex align-center px-3 py-2">
      <span class="ax-h3">Comments</span>
      <v-spacer />
      <v-switch v-model="showResolved" label="Resolved" density="compact" hide-details color="primary" class="flex-grow-0" />
      <v-btn icon="mdi-close" size="small" variant="text" @click="emit('close')" />
    </div>
    <v-divider />
    <div class="flex-grow-1 overflow-y-auto pa-2">
      <div v-if="!visible.length" class="text-caption muted pa-2">
        No {{ showResolved ? '' : 'open ' }}comments. Select text in a field and use
        <v-icon icon="mdi-comment-plus-outline" size="14" /> to add one.
      </div>
      <v-card v-for="c in visible" :key="c.id" variant="outlined" class="mb-2" :class="{ 'comment-resolved': c.status === 'resolved' }">
        <div class="pa-2">
          <div class="d-flex align-center flex-wrap text-caption mb-1" style="gap: 2px 6px">
            <v-avatar size="18" :style="{ background: c.user?.color || '#888', color: textOn(c.user?.color || '#888888'), fontSize: '11px' }">{{ initial(c.user?.username) }}</v-avatar>
            <strong>{{ c.user?.name || c.user?.username || 'Deleted user' }}</strong>
            <span class="muted">{{ formatTime(c.created) }}</span>
            <v-chip size="x-small" variant="tonal" class="ml-auto">{{ fieldLabel(c.path) }}</v-chip>
          </div>
          <blockquote v-if="c.text_original" class="comment-quote mb-1" :class="{ 'comment-quote--lost': !c.text_range }">{{ c.text_original }}</blockquote>
          <div v-if="editing === c.id">
            <v-textarea v-model="editText" rows="2" auto-grow density="compact" hide-details class="mb-1" />
            <div class="d-flex justify-end" style="gap: 4px">
              <v-btn size="x-small" variant="text" @click="editing = null">Cancel</v-btn>
              <v-btn size="x-small" color="primary" :disabled="!editText.trim()" @click="saveEdit(c)">Save</v-btn>
            </div>
          </div>
          <div v-else class="comment-text">{{ c.text }}</div>

          <div v-for="a in c.answers" :key="a.id" class="comment-answer mt-2">
            <div class="d-flex align-center text-caption" style="gap: 6px">
              <strong>{{ a.user?.name || a.user?.username || 'Deleted user' }}</strong>
              <span class="muted">{{ formatTime(a.created) }}</span>
              <v-spacer />
              <v-btn v-if="!readonly && isOwn(a)" icon="mdi-delete-outline" size="x-small" variant="text" density="compact" title="Delete reply" @click="deleteAnswer(c, a.id)" />
            </div>
            <div class="comment-text">{{ a.text }}</div>
          </div>

          <div v-if="!readonly" class="d-flex align-center mt-2" style="gap: 4px">
            <v-text-field v-model="replies[c.id]" placeholder="Reply…" density="compact" hide-details variant="outlined" @keydown.enter.prevent="reply(c)" />
            <v-btn icon="mdi-send" size="small" variant="text" aria-label="Send reply" :disabled="!replies[c.id]?.trim()" @click="reply(c)" />
            <v-menu>
              <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-dots-vertical" size="small" variant="text" aria-label="More actions" /></template>
              <v-list density="compact">
                <v-list-item v-if="c.status === 'open'" prepend-icon="mdi-check" title="Resolve" @click="setStatus(c, 'resolved')" />
                <v-list-item v-else prepend-icon="mdi-restore" title="Reopen" @click="setStatus(c, 'open')" />
                <v-list-item v-if="isOwn(c)" prepend-icon="mdi-pencil" title="Edit" @click="startEdit(c)" />
                <v-list-item v-if="isOwn(c)" prepend-icon="mdi-delete" title="Delete" @click="remove(c)" />
              </v-list>
            </v-menu>
          </div>
        </div>
      </v-card>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, reactive, ref } from 'vue';
import { api } from '@/api/client';
import type { Comment, FieldSpec, UserShort } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { textOn } from '@/plugins/vuetify';

const props = defineProps<{ projectId: string; comments: Comment[]; fields: FieldSpec[]; readonly?: boolean }>();
const emit = defineEmits<{ (e: 'close'): void }>();
const auth = useAuthStore();
const toast = useToastStore();
const showResolved = ref(false);
const replies = reactive<Record<string, string>>({});
const editing = ref<string | null>(null);
const editText = ref('');

const visible = computed(() => props.comments.filter((c) => showResolved.value || c.status === 'open'));
const base = computed(() => `/api/v1/pentestprojects/${props.projectId}/comments`);
/** The author and project administrators can change and delete it. */
const isOwn = ({ user }: { user?: UserShort | null }) => user?.id === auth.user?.id || auth.isAdmin || !!auth.user?.scope.includes('project_admin');
const initial = (s?: string) => (s?.[0] ?? '?').toUpperCase();
const formatTime = (s: string) => new Date(s).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });

/** Label of the field a comment is on (`findings.<id>.data.a.[0].b` → "A › 1 › B"). */
function fieldLabel(path: string): string {
  const parts = path.split('.').slice(3);
  const out: string[] = [];
  let fields: FieldSpec[] | undefined = props.fields;
  let current: FieldSpec | undefined;
  for (const p of parts) {
    const idx = /^\[(\d+)\]$/.exec(p);
    if (idx) {
      out.push(String(Number(idx[1]) + 1));
      current = current?.items;
      fields = current?.properties;
      continue;
    }
    current = fields?.find((f) => f.id === p);
    out.push(current?.label || p);
    fields = current?.properties;
  }
  return out.join(' › ');
}

const busy = ref(false);
/** One after the other: a second press of Enter would send the same answer again. */
async function run(fn: () => Promise<unknown>) {
  if (busy.value) return;
  busy.value = true;
  try {
    await fn();
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
const reply = (c: Comment) =>
  run(async () => {
    const text = replies[c.id]?.trim();
    if (!text) return;
    await api('POST', `${base.value}/${c.id}/answers/`, { text });
    replies[c.id] = '';
  });
const deleteAnswer = (c: Comment, id: string) => run(() => api('DELETE', `${base.value}/${c.id}/answers/${id}/`));
const setStatus = (c: Comment, status: string) => run(() => api('POST', `${base.value}/${c.id}/resolve/`, { status }));
const remove = (c: Comment) => run(() => api('DELETE', `${base.value}/${c.id}/`));
function startEdit(c: Comment) {
  editing.value = c.id;
  editText.value = c.text;
}
const saveEdit = (c: Comment) =>
  run(async () => {
    await api('PATCH', `${base.value}/${c.id}/`, { text: editText.value.trim() });
    editing.value = null;
  });
</script>

<style scoped>
.comment-quote { border-left: 3px solid rgba(255, 170, 0, 0.9); padding: 2px 8px; font-size: 12px; white-space: pre-wrap; opacity: 0.85; max-height: 6em; overflow: hidden; }
.comment-quote--lost { text-decoration: line-through; opacity: 0.6; }
.comment-text { white-space: pre-wrap; font-size: 14px; }
.comment-answer { border-left: 2px solid rgba(var(--v-theme-on-surface), 0.12); padding-left: 8px; }
.comment-resolved { opacity: 0.6; }
</style>
