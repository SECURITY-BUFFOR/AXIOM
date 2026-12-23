<template>
  <div v-if="form && store.design" class="page">
    <div class="page-header">
      <h1 class="ax-h1">General</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
    </div>
    <div class="ax-two-col">
      <v-card class="pa-5">
        <h2 class="ax-section-title mb-4">Design</h2>
        <v-text-field v-model="form.name" label="Name" class="mb-4" />
        <div class="d-flex flex-wrap mb-4" style="gap: 16px">
          <v-select v-model="form.language" :items="languages" item-title="name" item-value="code" label="Language" hint="Default language of projects using this design" persistent-hint style="flex: 1 1 220px" />
          <div style="flex: 1 1 200px"><status-select v-model="form.status" /></div>
        </div>
        <v-combobox v-model="form.tags" label="Tags" multiple chips closable-chips />
      </v-card>

      <div>
        <v-card class="pa-5 mb-4">
          <h2 class="ax-section-title mb-3">About</h2>
          <dl class="facts">
            <dt>Scope</dt><dd class="text-capitalize">{{ store.design.scope }}</dd>
            <dt>Used by</dt><dd>{{ store.design.usage_count }} {{ store.design.usage_count === 1 ? 'project' : 'projects' }}</dd>
            <dt>Report sections</dt><dd>{{ store.design.report_sections.length }} ({{ reportFieldCount }} fields)</dd>
            <dt>Finding fields</dt><dd>{{ store.design.finding_fields.length }}</dd>
            <dt>Created</dt><dd :title="dateTime(store.design.created)">{{ relative(store.design.created) }}</dd>
            <dt>Changed</dt><dd :title="dateTime(store.design.updated)">{{ relative(store.design.updated) }}</dd>
          </dl>
        </v-card>
        <v-card class="pa-5">
          <h2 class="ax-section-title mb-3">Actions</h2>
          <div class="d-flex flex-wrap" style="gap: 8px">
            <v-btn variant="outlined" prepend-icon="mdi-download" @click="exportDesign">Export</v-btn>
            <v-btn variant="outlined" prepend-icon="mdi-content-copy" @click="copy">Duplicate</v-btn>
            <v-btn variant="outlined" prepend-icon="mdi-note-plus-outline" @click="notesInput?.click()">Import default notes</v-btn>
            <input ref="notesInput" type="file" accept=".tar.gz,.tgz,application/gzip" hidden @change="importNotes" />
            <confirm-dialog title="Delete design?" text="Projects using this design keep their own copy. This cannot be undone." button-text="Delete" :action="remove">
              <template #activator="{ props: p }"><v-btn v-bind="p" color="error" variant="outlined" prepend-icon="mdi-delete-outline">Delete</v-btn></template>
            </confirm-dialog>
          </div>
          <p class="ax-meta mt-3 mb-0">Default notes are added to every new project that uses this design; import them from a notes export.</p>
        </v-card>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useRouter } from 'vue-router';
import { cloneDeep } from 'lodash-es';
import { api, apiBlob, download } from '@/api/client';
import type { Design } from '@/api/types';
import { useDesignStore } from '@/stores/design';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useAutoSave } from '@/composables/autosave';
import { dateTime, exportFilename, relative } from '@/util/format';
import SaveState from '@/components/SaveState.vue';
import StatusSelect from '@/components/StatusSelect.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';

type Form = Pick<Design, 'name' | 'language' | 'status' | 'tags'>;
const router = useRouter();
const store = useDesignStore();
const auth = useAuthStore();
const toast = useToastStore();
const form = ref<Form | null>(null);
const reportFieldCount = computed(() => store.design?.report_sections.reduce((n, s) => n + s.fields.length, 0) ?? 0);
const languages = computed(() => (auth.settings?.languages || []).filter((l) => l.enabled));
const pick = (d: Design): Form => cloneDeep({ name: d.name, language: d.language, status: d.status, tags: d.tags });
watch(() => store.design?.id, () => { if (store.design) form.value = pick(store.design); }, { immediate: true });
const save = useAutoSave(form, async (f) => pick(await store.save(f)));

const notesInput = ref<HTMLInputElement | null>(null);
async function importNotes(ev: Event) {
  const input = ev.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = '';
  if (!file) return;
  const formData = new FormData();
  formData.append('file', file);
  try {
    const added = await api<unknown[]>('POST', `/api/v1/projecttypes/${store.design!.id}/import-notes/`, formData);
    toast.success(`${added.length} default notes added`);
  } catch (e) {
    toast.error(e);
  }
}

async function exportDesign() {
  try {
    const { blob } = await apiBlob('POST', `/api/v1/projecttypes/${store.design!.id}/export/`, {});
    download(blob, exportFilename('design', store.design!.name));
  } catch (e) {
    toast.error(e);
  }
}
async function copy() {
  try {
    const d = await api<Design>('POST', `/api/v1/projecttypes/${store.design!.id}/copy/`, { name: `${store.design!.name} (copy)` });
    await router.push({ name: 'design', params: { designId: d.id } });
  } catch (e) {
    toast.error(e);
  }
}
async function remove() {
  try {
    await api('DELETE', `/api/v1/projecttypes/${store.design!.id}/`);
    await router.push({ name: 'designs' });
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.facts { display: grid; grid-template-columns: max-content 1fr; gap: 8px 24px; margin: 0; font-size: 14px; }
.facts dt { color: rgba(var(--v-theme-on-surface), 0.6); }
.facts dd { margin: 0; }
</style>
