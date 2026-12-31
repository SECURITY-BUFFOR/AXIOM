<template>
  <div class="history-panel d-flex flex-column fill-height">
    <div class="d-flex align-center px-3 py-2">
      <span class="ax-h3">History</span>
      <v-spacer />
      <v-btn icon="mdi-refresh" size="small" variant="text" title="Reload" aria-label="Reload" @click="load(true)" />
      <v-btn icon="mdi-close" size="small" variant="text" aria-label="Close" @click="emit('close')" />
    </div>
    <v-divider />
    <div class="flex-grow-1 overflow-y-auto">
      <v-timeline density="compact" side="end" align="start" justify="auto" truncate-line="both" class="px-2 py-2 history-timeline">
        <v-timeline-item v-for="e in entries" :key="e.id" :dot-color="e.history_user?.color || 'grey'" size="x-small">
          <button type="button" class="history-entry" :disabled="e.history_type === '-'" @click="show(e)">
            <div class="text-body-2">
              <strong>{{ e.history_user?.username || 'Someone' }}</strong>
              {{ e.history_type === '+' ? 'created' : e.history_type === '-' ? 'deleted' : 'edited' }}
            </div>
            <div class="text-caption muted">{{ new Date(e.history_date).toLocaleString() }}</div>
          </button>
        </v-timeline-item>
      </v-timeline>
      <div v-if="!entries.length && !loading" class="text-caption muted pa-3">No history recorded yet.</div>
      <div class="text-center pa-2">
        <v-btn v-if="next" size="small" variant="text" :loading="loading" @click="load(false)">Older</v-btn>
      </div>
    </div>

    <v-dialog v-model="dialog" max-width="960" scrollable>
      <v-card v-if="version">
        <v-card-title class="d-flex align-center">
          Version from {{ new Date(version.history_date).toLocaleString() }}
          <v-spacer />
          <v-chip size="small" variant="tonal" class="mr-2">{{ changed.size }} field{{ changed.size === 1 ? '' : 's' }} differ from now</v-chip>
        </v-card-title>
        <v-card-text>
          <div v-for="f in fields" :key="f.id" class="history-field" :class="{ 'history-field--changed': changed.has(f.id) }">
            <dynamic-field :spec="f" :model-value="version.data?.[f.id]" readonly />
          </div>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="dialog = false">Close</v-btn>
          <v-btn v-if="restore" color="primary" :loading="restoring" :disabled="!changed.size" @click="restoreShown">Restore this version</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { isEqual } from 'lodash-es';
import { api } from '@/api/client';
import type { FieldSpec, UserShort } from '@/api/types';
import { useToastStore } from '@/stores/toast';
import DynamicField from './DynamicField.vue';

type Entry = { id: number; history_date: string; history_type: string; history_user: UserShort | null; object_id: string };
type Version = { history_date: string; data?: Record<string, unknown> };

const props = defineProps<{
  /** `/api/v1/pentestprojects/<id>/findings/<fid>/history-timeline/` */
  timelineUrl: string;
  /** Builds the as-of URL for a date. */
  asOfUrl: (date: string) => string;
  fields: FieldSpec[];
  current: Record<string, unknown>;
  /** Stores these values again; missing when somebody may only look. */
  restore?: (data: Record<string, unknown>) => Promise<void>;
}>();
const emit = defineEmits<{ (e: 'close'): void }>();
const toast = useToastStore();
const entries = ref<Entry[]>([]);
const next = ref<string | null>(null);
const loading = ref(false);
let turn = 0;
const dialog = ref(false);
const version = ref<Version | null>(null);
const restoring = ref(false);

const changed = computed(() => new Set(props.fields.filter((f) => !isEqual(version.value?.data?.[f.id] ?? null, props.current[f.id] ?? null)).map((f) => f.id)));

async function load(reset: boolean) {
  // What was asked for before, perhaps for another finding, is no longer wanted.
  const mine = ++turn;
  loading.value = true;
  try {
    const url = reset || !next.value ? props.timelineUrl : next.value.replace(/^https?:\/\/[^/]+/, '');
    const res = await api<{ next: string | null; results: Entry[] }>('GET', url);
    if (mine !== turn) return;
    entries.value = reset ? res.results : [...entries.value, ...res.results];
    next.value = res.next;
  } catch (e) {
    if (mine === turn) toast.error(e);
  } finally {
    if (mine === turn) loading.value = false;
  }
}
watch(
  () => props.timelineUrl,
  () => {
    entries.value = [];
    next.value = null;
    void load(true);
  },
  { immediate: true },
);

async function show(e: Entry) {
  const from = props.timelineUrl;
  try {
    const then = await api<Version>('GET', props.asOfUrl(encodeURIComponent(e.history_date)));
    if (from !== props.timelineUrl) return;
    version.value = then;
    dialog.value = true;
  } catch (err) {
    toast.error(err);
  }
}
async function restoreShown() {
  if (!version.value?.data || !props.restore || restoring.value) return;
  restoring.value = true;
  try {
    const data: Record<string, unknown> = {};
    for (const f of props.fields) if (changed.value.has(f.id)) data[f.id] = version.value.data[f.id] ?? null;
    await props.restore(data);
    dialog.value = false;
    toast.success('Version restored');
    window.setTimeout(() => load(true), 800);
  } catch (e) {
    toast.error(e, 'The version was not restored');
  } finally {
    restoring.value = false;
  }
}
</script>

<style scoped>
.history-timeline { height: auto; align-content: start; }
.history-entry { display: block; width: 100%; padding: 0; border: 0; background: none; font: inherit; color: inherit; text-align: left; cursor: pointer; }
.history-entry:disabled { cursor: default; }
.history-entry:hover:not(:disabled) { text-decoration: underline; }
.history-field { border-left: 3px solid transparent; padding-left: 8px; }
.history-field--changed { border-left-color: rgb(var(--v-theme-warning)); }
</style>
