<template>
  <div class="d-flex flex-column" style="height: 100vh">
    <header class="shared-head">
      <axiom-mark :size="24" />
      <span class="font-weight-medium">Shared notes</span>
      <v-spacer />
      <v-chip v-if="info && !info.permissions_write" size="small" variant="tonal" prepend-icon="mdi-lock-outline">Read-only</v-chip>
    </header>
    <div v-if="error" class="pa-8 text-center muted">{{ error }}</div>
    <div v-else-if="!info" class="pa-8 text-center"><v-progress-circular indeterminate /></div>
    <div v-else-if="!info.password_verified" class="d-flex justify-center pa-8">
      <v-card max-width="380" width="100%" title="Password required">
        <v-card-text>
          <v-text-field v-model="password" type="password" label="Password" autofocus :error-messages="passwordError" @keydown.enter="submit" />
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn color="primary" :loading="busy" :disabled="!password" @click="submit">Open</v-btn>
        </v-card-actions>
      </v-card>
    </div>
    <div v-else class="flex-grow-1" style="min-height: 0">
      <notes-workspace
        :session="sharedNotesCollab"
        :api-base="`/api/public/shareinfos/${shareId}/notes`"
        :ws-base="`/api/public/ws/shareinfos/${shareId}/notes`"
        :upload-url="`/api/public/shareinfos/${shareId}/notes/upload/`"
        :image-base="`/api/public/shareinfos/${shareId}/notes`"
        :root-id="info.note_id"
        structure-locked
        :selected-id="noteId"
        :route-to="(id) => ({ name: 'shared-notes', params: { shareId, noteId: id ?? '' } })"
      />
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue';
import { useRoute } from 'vue-router';
import { api, ApiError } from '@/api/client';
import type { ShareInfoPublic } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { sharedNotesCollab } from '@/collab/session';
import { useSessionGuard } from '@/composables/unsaved';
import AxiomMark from '@/components/shell/AxiomMark.vue';
import NotesWorkspace from '@/components/notes/NotesWorkspace.vue';

const route = useRoute();
const auth = useAuthStore();
const shareId = computed(() => String(route.params.shareId));
const noteId = computed(() => (route.params.noteId ? String(route.params.noteId) : null));
const info = ref<ShareInfoPublic | null>(null);
const error = ref('');
const password = ref('');
const passwordError = ref('');
const busy = ref(false);
const GONE = 'This link is invalid, expired or was revoked.';

function open() {
  sharedNotesCollab.connect(shareId.value, {
    base: `/api/public/ws/shareinfos/${shareId.value}/notes`,
    websockets: auth.settings?.features?.websockets ?? true,
  });
}

async function load() {
  error.value = '';
  try {
    info.value = await api<ShareInfoPublic>('GET', `/api/public/shareinfos/${shareId.value}/`);
    if (info.value.password_verified) open();
  } catch (e) {
    error.value = e instanceof ApiError && e.status === 404 ? GONE : 'Could not load the shared notes.';
  }
}
async function submit() {
  // Each wrong password counts, and too many of them end the link.
  if (busy.value || !password.value) return;
  busy.value = true;
  passwordError.value = '';
  try {
    info.value = await api<ShareInfoPublic>('POST', `/api/public/shareinfos/${shareId.value}/auth/`, { password: password.value });
    open();
  } catch (e) {
    if (e instanceof ApiError && e.status === 404) return void (error.value = GONE);
    passwordError.value = e instanceof ApiError && e.status === 400 ? 'Wrong password' : 'Could not check the password';
  } finally {
    busy.value = false;
  }
}
watch(shareId, load, { immediate: true });
useSessionGuard(sharedNotesCollab, 'shareId');
onUnmounted(() => sharedNotesCollab.disconnect());
</script>

<style scoped>
.shared-head { display: flex; align-items: center; gap: 10px; height: 48px; padding: 0 16px; border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); flex-shrink: 0; }
</style>
