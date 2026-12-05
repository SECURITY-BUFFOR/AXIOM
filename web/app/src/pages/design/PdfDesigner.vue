<template>
  <div v-if="form && store.design" class="designer">
    <section class="designer-edit" :style="{ width: `${editWidth}%` }">
      <div class="designer-bar">
        <div class="designer-tabs" role="tablist" aria-label="Design part">
          <button v-for="t in TABS" :key="t.id" type="button" role="tab" :aria-selected="tab === t.id" class="designer-tab" :class="{ 'designer-tab--on': tab === t.id }" @click="tab = t.id">
            <v-icon :icon="t.icon" size="16" class="mr-1" />{{ t.label }}
            <span v-if="t.id === 'assets'" class="designer-count">{{ assets.length }}</span>
          </button>
        </div>
        <v-spacer />
        <save-state :state="save.state.value" />
      </div>
      <div class="designer-pane">
        <!-- v-show keeps each editor's undo history and scroll position across tabs -->
        <code-editor v-show="tab === 'html'" v-model="form.report_template" language="html" :readonly="readonly" :lint="lintHtml" />
        <code-editor v-show="tab === 'css'" v-model="form.report_styles" language="css" :readonly="readonly" :lint="lintStyles" />
        <preview-data-editor v-if="tab === 'preview'" v-model="form.report_preview_data" :design="store.design" :readonly="readonly" />
        <div v-else-if="tab === 'assets'" class="designer-assets">
          <div class="d-flex align-center flex-wrap mb-4" style="gap: 8px">
            <p class="ax-meta mb-0" style="flex: 1; min-width: 240px">Images and fonts for the template. Reference them as <code>/assets/name/&lt;file&gt;</code> in HTML and CSS.</p>
            <v-btn v-if="!readonly" color="primary" variant="tonal" prepend-icon="mdi-upload" @click="assetInput?.click()">Upload</v-btn>
            <input ref="assetInput" type="file" multiple hidden @change="uploadAssets" />
          </div>
          <div v-if="assets.length" class="asset-grid">
            <div v-for="a in assets" :key="a.id" class="asset">
              <div class="asset-thumb">
                <img v-if="isImage(a.name)" :src="`/api/v1/projecttypes/${store.design.id}/assets/name/${encodeURIComponent(a.name)}`" :alt="a.name" loading="lazy" />
                <v-icon v-else :icon="a.name.match(/\.(woff2?|ttf|otf)$/i) ? 'mdi-format-font' : 'mdi-file-outline'" size="32" class="muted" />
              </div>
              <div class="asset-name" :title="a.name">{{ a.name }}</div>
              <div class="asset-actions">
                <v-btn size="x-small" variant="text" prepend-icon="mdi-content-copy" @click="copyRef(a)">Copy reference</v-btn>
                <v-btn v-if="!readonly" icon="mdi-delete-outline" size="x-small" variant="text" :aria-label="`Delete ${a.name}`" @click="assetToDelete = a" />
              </div>
            </div>
          </div>
          <div v-else class="ax-empty">
            <v-icon icon="mdi-image-multiple-outline" size="36" />
            <div>No assets yet.</div>
          </div>
        </div>
      </div>
    </section>
    <div
      class="ax-resizer"
      :class="{ 'ax-resizer--active': resizing }"
      role="separator"
      tabindex="0"
      aria-orientation="vertical"
      aria-label="Resize editor and preview"
      @pointerdown="startResize"
      @keydown.left.prevent="editWidth = Math.max(30, editWidth - 2)"
      @keydown.right.prevent="editWidth = Math.min(75, editWidth + 2)"
    />
    <section class="designer-preview">
      <pdf-preview :pdf="preview.pdf.value" :messages="preview.messages.value" :loading="preview.loading.value" :timings="preview.timings.value" v-model:auto="autoRefresh" auto-toggle @refresh="refresh" />
    </section>

    <v-dialog :model-value="!!assetToDelete" max-width="420" @update:model-value="!$event && (assetToDelete = null)">
      <v-card title="Delete asset?">
        <v-card-text>“{{ assetToDelete?.name }}” is removed from the design. Templates that reference it show it as missing.</v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="assetToDelete = null">Cancel</v-btn>
          <v-btn color="error" variant="flat" @click="deleteAsset">Delete</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { cloneDeep, debounce } from 'lodash-es';
import type { EditorView } from '@codemirror/view';
import { api, apiAll } from '@/api/client';
import type { Design, UploadedFile } from '@/api/types';
import { useDesignStore } from '@/stores/design';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useAutoSave } from '@/composables/autosave';
import { usePdfPreview } from '@/composables/render';
import { lintCss, lintTemplate } from '@/util/designLint';
import SaveState from '@/components/SaveState.vue';
import PdfPreview from '@/components/PdfPreview.vue';
import CodeEditor from '@/components/CodeEditor.vue';
import PreviewDataEditor from '@/components/PreviewDataEditor.vue';

type Form = Pick<Design, 'report_template' | 'report_styles' | 'report_preview_data'>;
const TABS = [
  { id: 'html', label: 'HTML', icon: 'mdi-language-html5' },
  { id: 'css', label: 'CSS', icon: 'mdi-language-css3' },
  { id: 'preview', label: 'Preview data', icon: 'mdi-database-edit-outline' },
  { id: 'assets', label: 'Assets', icon: 'mdi-image-multiple-outline' },
] as const;

const store = useDesignStore();
const auth = useAuthStore();
const toast = useToastStore();
const form = ref<Form | null>(null);
const tab = ref<(typeof TABS)[number]['id']>('html');
const assets = ref<UploadedFile[]>([]);
const assetInput = ref<HTMLInputElement>();
const assetToDelete = ref<UploadedFile | null>(null);
const readonly = computed(() => !!store.design?.lock_info && store.design.lock_info.user.id !== auth.user?.id);

const pick = (d: Design): Form => cloneDeep({ report_template: d.report_template, report_styles: d.report_styles, report_preview_data: d.report_preview_data });
watch(() => store.design?.id, () => {
  if (store.design) form.value = pick(store.design);
}, { immediate: true });
const save = useAutoSave(form, async (f) => pick(await store.save(f)), { delay: 1500, readonly });

// ---- lint ----
const assetNames = computed(() => assets.value.map((a) => a.name));
const lintHtml = (v: EditorView) => lintTemplate(v.state.doc.toString(), assetsLoaded.value ? assetNames.value : null);
const lintStyles = (v: EditorView) => lintCss(v, assetsLoaded.value ? assetNames.value : null);

// ---- preview: re-rendered shortly after changes (or on demand) ----
const preview = usePdfPreview();
const autoRefresh = ref(true);
function refresh() {
  if (!form.value || !store.design) return;
  void preview.run(`/api/v1/projecttypes/${store.design.id}/preview/`, { report_template: form.value.report_template, report_styles: form.value.report_styles, report_preview_data: form.value.report_preview_data });
}
const debouncedRefresh = debounce(refresh, 1500);
watch(() => [form.value?.report_template, form.value?.report_styles, form.value?.report_preview_data], () => autoRefresh.value && debouncedRefresh(), { deep: true });

// ---- split ----
const editWidth = ref(52);
const resizing = ref(false);
function startResize(e: PointerEvent) {
  const container = (e.currentTarget as HTMLElement).parentElement!;
  const rect = container.getBoundingClientRect();
  resizing.value = true;
  document.body.style.userSelect = 'none';
  const move = (ev: PointerEvent) => (editWidth.value = Math.min(75, Math.max(30, ((ev.clientX - rect.left) / rect.width) * 100)));
  const up = () => {
    resizing.value = false;
    document.body.style.userSelect = '';
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
}

// ---- assets ----
const assetsLoaded = ref(false);
const isImage = (n: string) => /\.(png|jpe?g|gif|webp|svg)$/i.test(n);
async function loadAssets() {
  try {
    assets.value = await apiAll<UploadedFile>(`/api/v1/projecttypes/${store.design!.id}/assets/`);
    assetsLoaded.value = true;
  } catch (e) {
    toast.error(e);
  }
}
async function uploadAssets(e: Event) {
  const files = (e.target as HTMLInputElement).files;
  if (!files) return;
  for (const f of Array.from(files)) {
    const fd = new FormData();
    fd.append('file', f, f.name);
    fd.append('name', f.name);
    try {
      await api('POST', `/api/v1/projecttypes/${store.design!.id}/assets/`, fd);
    } catch (err) {
      toast.error(err, `Upload of ${f.name} failed`);
    }
  }
  (e.target as HTMLInputElement).value = '';
  await loadAssets();
}
async function deleteAsset() {
  const a = assetToDelete.value;
  assetToDelete.value = null;
  if (!a) return;
  try {
    await api('DELETE', `/api/v1/projecttypes/${store.design!.id}/assets/${a.id}/`);
    await loadAssets();
  } catch (e) {
    toast.error(e);
  }
}
async function copyRef(a: UploadedFile) {
  try {
    await navigator.clipboard.writeText(a.resource);
    toast.success(`Copied ${a.resource}`);
  } catch {
    toast.push(a.resource, 'info');
  }
}
onMounted(() => {
  void loadAssets();
  refresh();
});
</script>

<style scoped>
.designer { display: flex; height: 100%; min-height: 0; }
.designer-edit { display: flex; flex-direction: column; min-width: 0; min-height: 0; border-right: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); }
.designer-bar { display: flex; align-items: center; gap: 8px; padding: 0 12px 0 4px; border-bottom: 1px solid var(--ax-line); flex-shrink: 0; min-height: 44px; }
.designer-tabs { display: flex; gap: 2px; overflow-x: auto; }
.designer-tab { display: inline-flex; align-items: center; border: 0; background: none; font: 500 13px var(--ax-font); color: rgba(var(--v-theme-on-surface), 0.64); padding: 12px 10px; border-bottom: 2px solid transparent; cursor: pointer; white-space: nowrap; }
.designer-tab:hover { color: rgb(var(--v-theme-on-surface)); }
.designer-tab--on { color: rgb(var(--v-theme-on-surface)); border-bottom-color: rgb(var(--v-theme-primary)); }
.designer-count { margin-left: 6px; font-family: var(--ax-mono); font-size: 12px; opacity: 0.7; }
.designer-pane { flex: 1; min-height: 0; overflow: hidden; display: flex; flex-direction: column; }
.designer-pane > * { flex: 1; min-height: 0; }
.designer-preview { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; background: rgb(var(--v-theme-background)); }
.designer-assets { overflow-y: auto; padding: 16px 20px; }
.asset-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); gap: 12px; }
.asset { border: 1px solid var(--ax-line); border-radius: var(--ax-radius); overflow: hidden; background: rgb(var(--v-theme-surface)); }
.asset-thumb { height: 110px; display: flex; align-items: center; justify-content: center; padding: 10px;
  background-image: linear-gradient(45deg, rgba(var(--v-theme-on-surface), 0.05) 25%, transparent 25%, transparent 75%, rgba(var(--v-theme-on-surface), 0.05) 75%),
    linear-gradient(45deg, rgba(var(--v-theme-on-surface), 0.05) 25%, transparent 25%, transparent 75%, rgba(var(--v-theme-on-surface), 0.05) 75%);
  background-size: 16px 16px; background-position: 0 0, 8px 8px; }
.asset-thumb img { max-width: 100%; max-height: 100%; object-fit: contain; }
.asset-name { font-size: 13px; padding: 8px 10px 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.asset-actions { display: flex; align-items: center; justify-content: space-between; padding: 2px 4px 4px 4px; }
@media (max-width: 960px) {
  .designer { flex-direction: column; }
  .designer-edit { width: auto !important; height: 55%; border-right: 0; border-bottom: 1px solid var(--ax-line); }
  .ax-resizer { display: none; }
}
</style>
