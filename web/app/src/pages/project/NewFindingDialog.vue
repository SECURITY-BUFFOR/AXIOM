<template>
  <v-dialog :model-value="modelValue" max-width="640" @update:model-value="emit('update:modelValue', $event)">
    <v-card>
      <v-card-title>New finding</v-card-title>
      <v-card-text>
        <v-text-field v-model="search" label="Search templates" prepend-inner-icon="mdi-magnify" clearable autofocus class="mb-3" @update:model-value="debouncedReload" />
        <v-list density="compact" max-height="320" class="overflow-y-auto">
          <v-list-item v-for="t in templates" :key="t.id" :title="mainTranslation(t)?.data.title as string" :subtitle="t.tags.join(', ')" :disabled="busy" @click="fromTemplate(t)">
            <template #prepend>
              <span class="sev-dot mr-3" :class="`sev-bg-${mainTranslation(t)?.risk_level || 'info'}`" />
            </template>
          </v-list-item>
          <v-list-item v-if="!loading && !templates.length" class="muted" :title="failed ? 'The templates could not be loaded.' : search ? `No template matches “${search}”.` : 'No templates yet.'" />
          <v-list-item v-if="next" title="More templates" prepend-icon="mdi-chevron-down" :disabled="loadingMore" @click="loadMore" />
        </v-list>
        <v-divider class="my-3" />
        <v-text-field v-model="title" label="Title (blank finding)" />
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="emit('update:modelValue', false)">Cancel</v-btn>
        <v-btn color="primary" :loading="busy" :disabled="!title" @click="createBlank">Create</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue';
import { debounce } from 'lodash-es';
import { useRouter } from 'vue-router';
import { api } from '@/api/client';
import type { Finding, Template, Translation } from '@/api/types';
import { useProjectStore } from '@/stores/project';
import { useToastStore } from '@/stores/toast';
import { usePages } from '@/composables/pages';

const props = defineProps<{ modelValue: boolean }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: boolean): void }>();
const router = useRouter();
const store = useProjectStore();
const toast = useToastStore();
const search = ref<string | null>('');
const title = ref('');
const busy = ref(false);

const mainTranslation = (t: Template): Translation | undefined => t.translations.find((x) => x.language === store.project?.language) || t.translations.find((x) => x.is_main) || t.translations[0];

const { items: templates, next, loading, loadingMore, failed, reload, loadMore } = usePages<Template>(() => '/api/v1/findingtemplates/', () => ({ search: search.value || undefined, ordering: '-usage' }));
const debouncedReload = debounce(reload, 300);
watch(() => props.modelValue, (v) => v && reload());

async function done(f: Finding) {
  store.applyFinding(f);
  emit('update:modelValue', false);
  title.value = '';
  await router.push({ name: 'finding', params: { projectId: store.project!.id, findingId: f.id } });
}
async function create(path: string, body: unknown) {
  if (busy.value) return;
  busy.value = true;
  try {
    await done(await api<Finding>('POST', `/api/v1/pentestprojects/${store.project!.id}/findings/${path}`, body));
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
const createBlank = () => create('', { data: { title: title.value } });
const fromTemplate = (t: Template) => create('fromtemplate/', { template: t.id, template_language: mainTranslation(t)?.language });
</script>
