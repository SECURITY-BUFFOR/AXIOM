<template>
  <v-btn variant="outlined" prepend-icon="mdi-upload" :loading="busy" @click="input?.click()">
    Import
    <input ref="input" type="file" accept=".tar.gz,.tgz,application/gzip" hidden @change="onChange" />
  </v-btn>
</template>

<script setup lang="ts">
import { ref } from 'vue';
import { api } from '@/api/client';
import { useToastStore } from '@/stores/toast';

const props = defineProps<{ url: string; extra?: Record<string, string> }>();
const emit = defineEmits<{ (e: 'imported', items: unknown[]): void }>();
const toast = useToastStore();
const input = ref<HTMLInputElement>();
const busy = ref(false);

async function onChange(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0];
  (e.target as HTMLInputElement).value = '';
  if (!file) return;
  const fd = new FormData();
  fd.append('file', file, file.name);
  for (const [k, v] of Object.entries(props.extra || {})) fd.append(k, v);
  busy.value = true;
  try {
    const res = await api<unknown[]>('POST', props.url, fd);
    toast.success(`Imported ${res.length} item(s)`);
    emit('imported', res);
  } catch (err) {
    toast.error(err, 'Import failed');
  } finally {
    busy.value = false;
  }
}
</script>
