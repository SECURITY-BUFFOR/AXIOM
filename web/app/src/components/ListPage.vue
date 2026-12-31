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
    <div v-if="!loading && !items.length" class="muted text-center py-8">
      <template v-if="failed">This list could not be loaded. <v-btn variant="text" size="small" @click="reload">Try again</v-btn></template>
      <template v-else>{{ search ? `Nothing matches “${search}”.` : 'Nothing here yet.' }}</template>
    </div>
    <div v-if="next" class="text-center mt-4">
      <v-btn variant="outlined" :loading="loadingMore" @click="loadMore">Load more</v-btn>
    </div>
  </div>
</template>

<script setup lang="ts" generic="T">
import { onMounted, ref, watch } from 'vue';
import { debounce } from 'lodash-es';
import { usePages } from '@/composables/pages';

const props = defineProps<{ title: string; url: string; params?: Record<string, string | string[] | boolean | undefined> }>();
const search = ref<string | null>('');
const { items, next, loading, loadingMore, failed, reload, loadMore } = usePages<T>(() => props.url, () => ({ ...props.params, search: search.value || undefined }));
const debouncedReload = debounce(reload, 300);
watch(() => props.params, reload, { deep: true });
onMounted(reload);
defineExpose({ reload });
</script>
