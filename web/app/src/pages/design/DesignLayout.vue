<template>
  <div v-if="store.design" class="design-shell">
    <header class="design-header">
      <div class="design-title">
        <h1 class="ax-h2 text-truncate" :title="store.design.name">{{ store.design.name }}</h1>
        <v-chip size="x-small" variant="tonal" :prepend-icon="SCOPES[store.design.scope]?.icon">{{ SCOPES[store.design.scope]?.label ?? store.design.scope }}</v-chip>
      </div>
      <nav class="design-tabs" aria-label="Design">
        <router-link v-for="t in tabs" :key="t.name" :to="{ name: t.name, params: { designId } }" class="design-tab" :class="{ 'design-tab--active': route.name === t.name }">{{ t.title }}</router-link>
      </nav>
      <v-spacer />
      <span v-if="store.design.usage_count" class="ax-meta d-none d-md-inline">Used by {{ store.design.usage_count }} {{ store.design.usage_count === 1 ? 'project' : 'projects' }}</span>
    </header>
    <v-alert v-if="lockedByOther" type="warning" density="compact" variant="tonal" class="ma-2" icon="mdi-lock-outline">
      {{ store.design.lock_info?.user.username }} is editing this design. It is read-only for you until they leave.
    </v-alert>
    <div class="design-body">
      <router-view />
    </div>
  </div>
  <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { useDesignStore } from '@/stores/design';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useBreadcrumbs } from '@/stores/appbar';

const route = useRoute();
const router = useRouter();
const store = useDesignStore();
const auth = useAuthStore();
const toast = useToastStore();
const designId = computed(() => String(route.params.designId));
const tabs = [
  { name: 'design', title: 'General' },
  { name: 'design-reportfields', title: 'Report fields' },
  { name: 'design-findingfields', title: 'Finding fields' },
  { name: 'design-pdfdesigner', title: 'PDF designer' },
];
const SCOPES: Record<string, { label: string; icon: string }> = {
  global: { label: 'Global', icon: 'mdi-earth' },
  private: { label: 'Private', icon: 'mdi-account-lock-outline' },
  project: { label: 'Project', icon: 'mdi-file-document-outline' },
};
useBreadcrumbs(() => [
  { title: 'Designs', to: { name: 'designs' } },
  ...(store.design ? [{ title: store.design.name, to: { name: 'design', params: { designId: designId.value } } }, { title: tabs.find((t) => t.name === route.name)?.title ?? '' }] : []),
]);
const lockedByOther = computed(() => !!store.design?.lock_info && store.design.lock_info.user.id !== auth.user?.id);

watch(
  designId,
  async (id) => {
    try {
      await store.load(id);
      await store.lock();
    } catch (e) {
      toast.error(e);
      await router.replace({ name: 'designs' });
    }
  },
  { immediate: true },
);
onBeforeUnmount(async () => {
  await store.unlock();
  store.clear();
});
</script>

<style scoped>
.design-shell { display: flex; flex-direction: column; height: calc(100vh - var(--ax-topbar)); }
.design-header { display: flex; align-items: center; gap: 20px; padding: 0 16px 0 20px; height: 48px; flex-shrink: 0; border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); }
.design-title { display: flex; align-items: center; gap: 8px; min-width: 0; max-width: 34%; }
.design-tabs { display: flex; align-items: stretch; height: 100%; gap: 4px; overflow-x: auto; scrollbar-width: none; }
.design-tab { display: flex; align-items: center; padding: 0 10px; font-size: 14px; font-weight: 500; white-space: nowrap; color: rgba(var(--v-theme-on-surface), 0.64); text-decoration: none; border-bottom: 2px solid transparent; margin-bottom: -1px; }
.design-tab:hover { color: rgb(var(--v-theme-on-surface)); }
.design-tab--active { color: rgb(var(--v-theme-on-surface)); border-bottom-color: rgb(var(--v-theme-primary)); }
.design-body { flex: 1; min-height: 0; overflow-y: auto; }
@media (max-width: 760px) { .design-title { display: none; } }
</style>
