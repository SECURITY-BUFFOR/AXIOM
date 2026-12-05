<template>
  <div class="toast-stack">
    <v-snackbar
      v-for="t in toast.queue"
      :key="t.id"
      :model-value="true"
      :color="t.color"
      :timeout="t.timeout"
      location="bottom right"
      @update:model-value="(v: boolean) => !v && toast.dismiss(t.id)"
    >
      <span style="white-space: pre-line">{{ t.text }}</span>
      <template #actions>
        <v-btn variant="text" icon="mdi-close" @click="toast.dismiss(t.id)" />
      </template>
    </v-snackbar>
  </div>
</template>

<script setup lang="ts">
import { useToastStore } from '@/stores/toast';
const toast = useToastStore();
</script>
