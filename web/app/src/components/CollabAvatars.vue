<template>
  <div class="collab-avatars d-inline-flex align-center">
    <v-tooltip v-for="c in shown" :key="c.client_id" :text="name(c)" location="bottom">
      <template #activator="{ props: p }">
        <v-avatar v-bind="p" :size="size" :style="{ background: c.client_color, color: textOn(c.client_color) }" class="collab-avatar">
          <span :style="{ fontSize: `${Math.round(size * 0.45)}px` }">{{ initials(c) }}</span>
        </v-avatar>
      </template>
    </v-tooltip>
    <span v-if="extra > 0" class="text-caption muted ml-1">+{{ extra }}</span>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import type { CollabClientInfo } from '@/api/types';
import { textOn } from '@/plugins/vuetify';

const props = withDefaults(defineProps<{ clients: CollabClientInfo[]; size?: number; max?: number }>(), { size: 24, max: 5 });

// One avatar per user even with several tabs open.
const unique = computed(() => {
  const seen = new Set<string>();
  return props.clients.filter((c) => {
    const key = c.user?.id ?? c.client_id;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
});
const shown = computed(() => unique.value.slice(0, props.max));
const extra = computed(() => unique.value.length - shown.value.length);
const name = (c: CollabClientInfo) => c.user?.name || c.user?.username || 'Anonymous';
function initials(c: CollabClientInfo) {
  const n = name(c).trim();
  const parts = n.split(/\s+/);
  return ((parts[0]?.[0] ?? '') + (parts.length > 1 ? parts[parts.length - 1][0] : (parts[0]?.[1] ?? ''))).toUpperCase();
}
</script>

<style scoped>
.collab-avatar { margin-left: -4px; border: 2px solid rgb(var(--v-theme-surface)); }
.collab-avatars > :first-child { margin-left: 0; }
</style>
