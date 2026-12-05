<template>
  <v-select :model-value="modelValue" :items="items" item-title="label" item-value="id" aria-label="Status" density="compact" hide-details :readonly="readonly" style="width: 200px; flex: 0 0 auto" @update:model-value="emit('update:modelValue', $event)">
    <template #prepend-inner>
      <v-icon :icon="current?.icon || 'mdi-circle-outline'" size="18" />
    </template>
    <template #item="{ props: p, item }">
      <v-list-item v-bind="p" :prepend-icon="item.raw.icon || 'mdi-circle-outline'" />
    </template>
  </v-select>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useAuthStore } from '@/stores/auth';

const props = defineProps<{ modelValue: string; readonly?: boolean }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: string): void }>();
const auth = useAuthStore();
const DEFAULTS = [
  { id: 'in-progress', label: 'In progress', icon: 'mdi-pencil' },
  { id: 'ready-for-review', label: 'Ready for review', icon: 'mdi-check' },
  { id: 'needs-improvement', label: 'Needs improvement', icon: 'mdi-exclamation-thick' },
  { id: 'finished', label: 'Finished', icon: 'mdi-check-all' },
  { id: 'deprecated', label: 'Deprecated', icon: 'mdi-close-octagon-outline' },
];
const items = computed(() => {
  const defs = auth.settings?.statuses?.length ? auth.settings.statuses : DEFAULTS;
  const list = defs.map((s) => ({ id: s.id, label: s.label, icon: s.icon }));
  if (!list.some((s) => s.id === props.modelValue)) list.push({ id: props.modelValue, label: props.modelValue, icon: undefined });
  return list;
});
const current = computed(() => items.value.find((s) => s.id === props.modelValue));
</script>
