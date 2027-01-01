<template>
  <v-dialog :model-value="auth.ended" max-width="460" persistent aria-labelledby="signed-out">
    <v-card>
      <v-card-title id="signed-out">You are signed out</v-card-title>
      <v-card-text>
        <p class="mb-0">Your session has ended. To keep what you typed here and did not save, sign in in a new tab and come back to this one.</p>
      </v-card-text>
      <v-card-actions class="flex-wrap">
        <v-spacer />
        <v-btn variant="text" :href="`/login${qs({ redirect: route.fullPath })}`">Sign in here</v-btn>
        <v-btn variant="flat" color="primary" href="/login" target="_blank">Sign in in a new tab</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
// Shown over the page where somebody was when their session ended.
import { onBeforeUnmount } from 'vue';
import { useRoute } from 'vue-router';
import { qs, whenSignedOut } from '@/api/client';
import { useAuthStore } from '@/stores/auth';

const auth = useAuthStore();
const route = useRoute();
whenSignedOut(() => (auth.ended = auth.loggedIn));
/** Somebody comes back to this tab, perhaps signed in again. */
async function look() {
  if (!auth.ended || document.visibilityState !== 'visible') return;
  try {
    await auth.refresh();
  } catch {
    return;
  }
  auth.ended = false;
  // What is open for live editing goes on, with what was typed meanwhile.
  (await import('@/collab/engine')).signedInAgain();
}
document.addEventListener('visibilitychange', look);
onBeforeUnmount(() => document.removeEventListener('visibilitychange', look));
</script>
