<template>
  <notes-workspace
    :session="projectNotesCollab"
    :api-base="`/api/v1/pentestprojects/${projectId}/notes`"
    :ws-base="`/api/ws/pentestprojects/${projectId}/notes`"
    :upload-url="`/api/v1/pentestprojects/${projectId}/upload/`"
    :image-base="`/api/v1/pentestprojects/${projectId}`"
    :members="store.project?.members ?? []"
    :can-share="sharing"
    can-export
    :selected-id="noteId"
    :route-to="(id) => ({ name: 'project-notes', params: { projectId, noteId: id ?? '' } })"
  />
</template>

<script setup lang="ts">
import { computed, onUnmounted, watch } from 'vue';
import { useRoute } from 'vue-router';
import { useAuthStore } from '@/stores/auth';
import { useProjectStore } from '@/stores/project';
import { projectNotesCollab } from '@/collab/session';
import { useSessionGuard } from '@/composables/unsaved';
import NotesWorkspace from '@/components/notes/NotesWorkspace.vue';

const route = useRoute();
const auth = useAuthStore();
const store = useProjectStore();
const projectId = computed(() => String(route.params.projectId));
const noteId = computed(() => (route.params.noteId ? String(route.params.noteId) : null));
const sharing = computed(() => auth.settings?.features?.sharing !== false);
watch(
  projectId,
  (id) => projectNotesCollab.connect(id, { base: `/api/ws/pentestprojects/${id}/notes`, websockets: auth.settings?.features?.websockets ?? true }),
  { immediate: true },
);
useSessionGuard(projectNotesCollab, 'projectId');
onUnmounted(() => projectNotesCollab.disconnect());
</script>
