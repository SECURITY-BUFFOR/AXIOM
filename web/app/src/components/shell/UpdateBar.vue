<template>
  <v-app-bar v-if="update" :height="height" tag="section" aria-label="New version" color="primary" flat class="update">
    <v-icon v-if="!mobile" icon="mdi-update" size="20" class="ml-3" />
    <p>
      <strong>Version {{ update.version }} is available.</strong>
      <span class="running"> This server runs {{ update.running }}.</span>
      <span class="command"> To update, run <code>{{ update.command }}</code> on the server.</span>
      <a href="https://axiom.securitybuffor.com/docs/setup/updates/" target="_blank" rel="noopener noreferrer">How to update</a>
    </p>
    <v-btn icon="mdi-close" variant="text" size="small" class="mr-1" aria-label="Hide until the next version" @click="uiSettings.hiddenUpdate = update.version" />
  </v-app-bar>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, watchEffect } from 'vue';
import { useDisplay } from 'vuetify';
import { useAuthStore } from '@/stores/auth';
import { uiSettings } from '@/stores/settings';

// Only superusers get `update` from the server.
const auth = useAuthStore();
const { smAndDown: mobile } = useDisplay();
const update = computed(() => (auth.settings?.update?.version === uiSettings.hiddenUpdate ? null : auth.settings?.update));
const height = computed(() => (mobile.value ? 64 : 40));

// Pages as high as the window leave out what is above them.
const root = document.documentElement.style;
watchEffect(() => {
  if (update.value) root.setProperty('--ax-topbar', `${48 + height.value}px`);
  else root.removeProperty('--ax-topbar');
});
onBeforeUnmount(() => root.removeProperty('--ax-topbar'));
</script>

<style scoped>
p { margin: 0 8px 0 16px; flex: 1; min-width: 0; line-height: 20px; }
a { white-space: nowrap; }
@media (max-width: 960px) {
  .running { display: none; }
}
/* Too long for a phone, where nobody runs it. */
@media (max-width: 600px) {
  .command { display: none; }
}
</style>
