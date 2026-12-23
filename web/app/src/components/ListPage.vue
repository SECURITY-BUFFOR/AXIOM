<template>
  <div class="page">
    <div class="d-flex align-center mb-4 flex-wrap" style="gap: 12px">
      <h1 class="ax-h1">{{ title }}</h1>
      <v-spacer />
      <slot name="actions" />
    </div>
    <div class="d-flex align-center mb-3 flex-wrap" style="gap: 12px">
      <v-text-field v-model="search" prepend-inner-icon="mdi-magnify" placeholder="Search" clearable density="compact" style="max-width: 360px" @update:model-value="debouncedReload" />
      <slot name="filters" />
    </div>
    <v-progress-linear v-if="loading" indeterminate class="mb-2" />
    <slot :items="items" :reload="reload" />
    <div v-if="!loading && !items.length" class="muted text-center py-8">Nothing here yet.</div>
    <div v-if="next" class="text-center mt-4">
      <v-btn variant="outlined" :loading="loadingMore" @click="loadMore">Load more</v-btn>
    </div>
  </div>
</template>

<script setup lang="ts" generic="T">
import { onMounted, ref, watch } from 'vue';
import { debounce } from 'lodash-es';
import { api, qs, type Page } from '@/api/client';
import { useToastStore } from '@/stores/toast';

const props = defineProps<{ title: string; url: string; params?: Record<string, string | string[] | boolean | undefined> }>();
const toast = useToastStore();
const items = ref<T[]>([]) as import('vue').Ref<T[]>;
const search = ref('');
const next = ref<string | null>(null);
const loading = ref(false);
const loadingMore = ref(false);

async function reload() {
  loading.value = true;
  try {
    const page = await api<Page<T>>('GET', props.url + qs({ ...(props.params || {}), search: search.value || undefined }));
    items.value = page.results;
    next.value = page.next;
  } catch (e) {
    toast.error(e);
  } finally {
    loading.value = false;
  }
}
async function loadMore() {
  if (!next.value) return;
  loadingMore.value = true;
  try {
    const page = await api<Page<T>>('GET', next.value.replace(/^https?:\/\/[^/]+/, ''));
    items.value.push(...page.results);
    next.value = page.next;
  } catch (e) {
    toast.error(e);
  } finally {
    loadingMore.value = false;
  }
}
const debouncedReload = debounce(reload, 300);
watch(() => props.params, reload, { deep: true });
onMounted(reload);
defineExpose({ reload });
</script>
