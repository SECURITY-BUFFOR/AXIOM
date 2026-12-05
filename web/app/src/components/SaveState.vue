<template>
  <span class="saving-indicator muted d-inline-flex align-center">
    <v-icon v-if="state === 'saving'" icon="mdi-sync" size="16" class="mr-1 spin" />
    <v-icon v-else-if="state === 'saved'" icon="mdi-check" size="16" class="mr-1" />
    <v-icon v-else-if="state === 'error'" icon="mdi-alert" size="16" class="mr-1" color="error" />
    <v-icon v-else-if="state === 'dirty'" icon="mdi-pencil" size="16" class="mr-1" />
    {{ label }}
  </span>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import type { SaveState } from '@/composables/autosave';
const props = defineProps<{ state: SaveState }>();
const label = computed(() => ({ idle: '', dirty: 'Unsaved changes', saving: 'Saving…', saved: 'Saved', error: 'Save failed' })[props.state]);
</script>

<style scoped>
.spin { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
</style>
