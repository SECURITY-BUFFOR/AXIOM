<template>
  <v-chip size="small" variant="text" :color="info.color" :prepend-icon="info.icon" :title="info.title">{{ info.text }}</v-chip>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { reportingCollab, type CollabSession } from '@/collab/session';

const props = defineProps<{ session?: CollabSession<object> }>();
const state = (props.session ?? (reportingCollab as unknown as CollabSession<object>)).state;
const info = computed(() => {
  switch (state.connection) {
    case 'connecting':
      return { text: 'Connecting…', icon: 'mdi-cloud-sync-outline', color: undefined, title: 'Connecting to the server' };
    case 'offline':
      return { text: 'Offline', icon: 'mdi-cloud-off-outline', color: 'warning', title: 'Connection lost, retrying. Changes are kept and sent when back online.' };
    case 'denied':
      return { text: 'Read-only', icon: 'mdi-lock-outline', color: 'error', title: 'You can no longer edit this project' };
    case 'disconnected':
      return { text: '', icon: 'mdi-cloud-outline', color: undefined, title: '' };
  }
  if (!state.permissions.write) return { text: 'Read-only', icon: 'mdi-lock-outline', color: undefined, title: 'This project is read-only for you' };
  if (state.pending > 0) return { text: 'Saving…', icon: 'mdi-cloud-upload-outline', color: undefined, title: 'Sending changes' };
  const via = state.connection === 'fallback' ? ' (polling)' : '';
  return { text: 'Saved', icon: 'mdi-cloud-check-outline', color: 'success', title: `All changes saved, live updates on${via}` };
});
</script>
