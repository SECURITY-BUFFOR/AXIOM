<template>
  <div v-if="form && fields" class="tpl-page">
    <aside class="tpl-fields" aria-label="Template fields">
      <div class="pa-3">
        <v-autocomplete
          v-model="uiSettings.templateFieldsDesign"
          :items="designItems"
          item-title="name"
          item-value="id"
          label="Show fields of"
          density="compact"
          hide-details
          :loading="designLoading"
        />
        <p class="ax-meta mt-2 mb-0">Pick the design the template is written for to see exactly its finding fields.</p>
      </div>
      <v-divider />
      <v-list class="tpl-field-list" density="compact">
        <v-list-item
          v-for="f in availableFields"
          :key="f.id"
          :title="f.label || f.id"
          :subtitle="f.label && f.label !== f.id ? f.id : undefined"
          :class="{ 'tpl-field--hidden': isHidden(f) }"
          @click="toggleField(f)"
        >
          <template #append>
            <v-icon v-if="f.origin === 'core' || f.id === 'title'" icon="mdi-lock-outline" size="16" class="muted" title="Always shown" />
            <v-icon v-else :icon="isHidden(f) ? 'mdi-eye-off-outline' : 'mdi-eye-outline'" size="18" :class="{ muted: isHidden(f) }" />
          </template>
        </v-list-item>
      </v-list>
    </aside>

    <div class="tpl-main">
      <read-only-bar v-if="lock.refused.value && mayEdit" :refused="lock.refused.value" what="template" />
      <div class="page-header">
        <h1 class="ax-h2 text-truncate" style="min-width: 0; flex: 1">{{ (current?.data.title as string) || 'Untitled template' }}</h1>
        <save-state :state="save.state.value" />
        <v-btn variant="outlined" size="small" prepend-icon="mdi-download" @click="exportTemplate">Export</v-btn>
        <confirm-dialog v-if="canEdit" title="Delete template?" button-text="Delete" :action="remove">
          <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="outlined" color="error" prepend-icon="mdi-delete-outline">Delete</v-btn></template>
        </confirm-dialog>
      </div>
      <v-combobox v-model="form.tags" label="Tags" multiple chips closable-chips :readonly="!canEdit" class="mb-4" />
      <div class="d-flex align-center mb-3" style="gap: 8px">
        <v-tabs v-model="lang" density="compact">
          <v-tab v-for="t in form.translations" :key="t.language" :value="t.language">{{ t.language }}<v-icon v-if="t.is_main" icon="mdi-star" size="14" class="ml-1" /></v-tab>
        </v-tabs>
        <v-menu v-if="canEdit">
          <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" prepend-icon="mdi-plus">Translation</v-btn></template>
          <v-list>
            <v-list-item v-for="l in missingLanguages" :key="l.code" :title="l.name" @click="addTranslation(l.code)" />
          </v-list>
        </v-menu>
      </div>
      <div v-if="current">
        <div class="d-flex align-center mb-4 flex-wrap" style="gap: 12px">
          <status-select v-model="current.status" :readonly="!canEdit" />
          <span v-if="current.risk_level" class="d-inline-flex align-center" style="gap: 6px"><span class="sev-badge" :class="`sev-bg-${current.risk_level}`">{{ current.risk_score?.toFixed(1) ?? '–' }}</span><span class="ax-meta text-capitalize">{{ current.risk_level }}</span></span>
          <v-spacer />
          <v-btn v-if="canEdit && !current.is_main" size="small" variant="text" @click="makeMain">Make main translation</v-btn>
          <confirm-dialog v-if="canEdit && !current.is_main" title="Remove translation?" :text="`The texts in ${current.language} are deleted.`" button-text="Remove" :action="removeTranslation">
            <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" color="error">Remove translation</v-btn></template>
          </confirm-dialog>
        </div>
        <p v-if="!current.is_main" class="ax-meta mb-3">Fields left empty fall back to the main translation.</p>
        <dynamic-field v-for="f in shownFields" :key="f.id" :spec="f" :model-value="current.data[f.id]" :readonly="!canEdit" :upload-url="uploadUrl" :image-base="imageBase" @update:model-value="current!.data[f.id] = $event" />
        <p v-if="hiddenWithContent.length" class="ax-meta">
          Hidden fields with content: {{ hiddenWithContent.map((f) => f.label || f.id).join(', ') }}.
        </p>
      </div>
    </div>
  </div>
  <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { cloneDeep } from 'lodash-es';
import { api, apiAll, apiBlob, download } from '@/api/client';
import type { Design, DesignShort, FieldSpec, Template, Translation } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useAutoSave } from '@/composables/autosave';
import { useEditLock } from '@/composables/editLock';
import { exportFilename } from '@/util/format';
import SaveState from '@/components/SaveState.vue';
import StatusSelect from '@/components/StatusSelect.vue';
import DynamicField from '@/components/DynamicField.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import ReadOnlyBar from '@/components/ReadOnlyBar.vue';
import { uiSettings } from '@/stores/settings';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const toast = useToastStore();
const form = ref<Template | null>(null);
const fields = ref<FieldSpec[] | null>(null);
const lang = ref('');
/** The address has another one as soon as somebody leaves, and the last change is saved after that. */
const id = String(route.params.templateId);
const url = (id: string) => `/api/v1/findingtemplates/${id}`;
/** The template as the server has it. */
const stored = shallowRef<Template | null>(null);
const mayEdit = computed(() => auth.can.templateEditor || auth.can.admin);
const lock = useEditLock(stored, url, show);
const canEdit = computed(() => mayEdit.value && !lock.readonly.value);
const current = computed(() => form.value?.translations.find((t) => t.language === lang.value));
const missingLanguages = computed(() => (auth.settings?.languages || []).filter((l) => l.enabled && !form.value?.translations.some((t) => t.language === l.code)));
const uploadUrl = `${url(id)}/images/`;
const imageBase = url(id);

// ---- which fields to show: one design's finding fields, or all designs' ----
const designs = ref<DesignShort[]>([]);
const designFields = ref<FieldSpec[] | null>(null);
const designLoading = ref(false);
const designItems = computed(() => [{ id: 'all', name: 'All designs' }, ...designs.value.map((d) => ({ id: d.id, name: d.name }))]);
void apiAll<DesignShort>('/api/v1/projecttypes/?scope=global').then((d) => (designs.value = d)).catch(() => undefined);
watch(
  () => uiSettings.templateFieldsDesign,
  async (id) => {
    designFields.value = null;
    if (!id || id === 'all') return;
    designLoading.value = true;
    try {
      designFields.value = (await api<Design>('GET', `/api/v1/projecttypes/${id}/`)).finding_fields;
    } catch {
      uiSettings.templateFieldsDesign = 'all'; // design gone or not visible
    } finally {
      designLoading.value = false;
    }
  },
  { immediate: true },
);
const availableFields = computed<FieldSpec[]>(() => designFields.value ?? fields.value ?? []);
const isAlwaysShown = (f: FieldSpec) => f.origin === 'core' || f.id === 'title';
const isHidden = (f: FieldSpec) => !isAlwaysShown(f) && uiSettings.hiddenTemplateFields.includes(f.id);
function toggleField(f: FieldSpec) {
  if (isAlwaysShown(f)) return;
  const list = uiSettings.hiddenTemplateFields;
  const i = list.indexOf(f.id);
  if (i >= 0) list.splice(i, 1);
  else list.push(f.id);
}
const shownFields = computed(() => availableFields.value.filter((f) => !isHidden(f)));
const hiddenWithContent = computed(() => {
  const data = current.value?.data ?? {};
  const shown = new Set(shownFields.value.map((f) => f.id));
  return (fields.value ?? []).filter((f) => !shown.has(f.id) && data[f.id] !== undefined && data[f.id] !== null && data[f.id] !== '' && !(Array.isArray(data[f.id]) && !(data[f.id] as unknown[]).length));
});

const save = useAutoSave(form, async (t) => {
  if (!(await lock.ensure())) throw new Error('Somebody else had this template meanwhile. Here is what is stored now.');
  const res = await api<Template>('PATCH', `${url(id)}/`, {
    tags: t.tags,
    translations: t.translations.map((x) => ({ id: x.id, language: x.language, status: x.status, is_main: x.is_main, data: x.data })),
  });
  stored.value = res;
  return res;
}, { readonly: computed(() => !canEdit.value) });

function show(now: Template) {
  stored.value = now;
  form.value = cloneDeep(now);
  if (!current.value) lang.value = (now.translations.find((t) => t.is_main) || now.translations[0]).language;
  save.markClean();
}
onMounted(async () => {
  try {
    const [now, definition] = await Promise.all([api<Template>('GET', `${url(id)}/`), api<FieldSpec[]>('GET', '/api/v1/findingtemplates/fielddefinition/')]);
    if (gone) return;
    fields.value = definition;
    show(now);
    if (mayEdit.value) await lock.start(id);
  } catch (e) {
    if (gone) return;
    toast.error(e);
    await router.replace({ name: 'templates' });
  }
});
let gone = false;
onBeforeUnmount(async () => {
  gone = true;
  await save.flush();
  await lock.stop();
});
watch(() => form.value?.translations.length, () => {
  if (form.value && !form.value.translations.some((t) => t.language === lang.value)) lang.value = form.value.translations[0]?.language || '';
});

function addTranslation(code: string) {
  form.value!.translations.push({ id: '', created: '', updated: '', language: code, status: 'in-progress', is_main: false, risk_score: null, risk_level: null, data: { title: current.value?.data.title } } as Translation);
  lang.value = code;
}
function removeTranslation() {
  form.value!.translations = form.value!.translations.filter((t) => t.language !== lang.value);
}
function makeMain() {
  for (const t of form.value!.translations) t.is_main = t.language === lang.value;
}
async function exportTemplate() {
  try {
    const { blob } = await apiBlob('POST', `${url(id)}/export/`, {});
    download(blob, exportFilename('template', String(current.value?.data.title || id)));
  } catch (e) {
    toast.error(e);
  }
}
async function remove() {
  try {
    await api('DELETE', `${url(id)}/`);
    form.value = null;
    await router.push({ name: 'templates' });
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.tpl-page { display: flex; min-height: calc(100vh - var(--ax-topbar)); }
.tpl-fields { width: 280px; flex-shrink: 0; border-right: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); position: sticky; top: var(--ax-topbar); height: calc(100vh - var(--ax-topbar)); display: flex; flex-direction: column; }
.tpl-field-list { flex: 1; overflow-y: auto; }
.tpl-field--hidden { opacity: 0.5; }
.tpl-main { flex: 1; min-width: 0; padding: 24px 32px 96px; max-width: 1600px; }
@media (max-width: 900px) {
  .tpl-page { flex-direction: column; }
  .tpl-fields { position: static; width: auto; height: auto; max-height: 40vh; border-right: 0; border-bottom: 1px solid var(--ax-line); }
  .tpl-main { padding: 16px; }
}
</style>
