<template>
  <notes-workspace
    class="personal-notes"
    :session="userNotesCollab"
    api-base="/api/v1/pentestusers/self/notes"
    ws-base="/api/ws/pentestusers/self/notes"
    upload-url="/api/v1/pentestusers/self/notes/upload/"
    image-base="/api/v1/pentestusers/self/notes"
    :can-share="sharing"
    can-export
    :selected-id="noteId"
    :route-to="(id) => ({ name: 'personal-notes', params: { noteId: id ?? '' } })"
  />
</template>

<script setup lang="ts">
import { computed, onUnmounted } from 'vue';
import { useRoute } from 'vue-router';
import { useAuthStore } from '@/stores/auth';
import { userNotesCollab } from '@/collab/session';
import { useSessionGuard } from '@/composables/unsaved';
import NotesWorkspace from '@/components/notes/NotesWorkspace.vue';

const route = useRoute();
const auth = useAuthStore();
const noteId = computed(() => (route.params.noteId ? String(route.params.noteId) : null));
const sharing = computed(() => auth.settings?.features?.sharing !== false);
userNotesCollab.connect('self', { base: '/api/ws/pentestusers/self/notes', websockets: auth.settings?.features?.websockets ?? true });
useSessionGuard(userNotesCollab);
onUnmounted(() => userNotesCollab.disconnect());
</script>

<style scoped>
.personal-notes { height: calc(100vh - var(--ax-topbar)) !important; }
</style>
