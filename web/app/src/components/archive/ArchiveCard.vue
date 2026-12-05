<template>
  <v-card class="pa-4 mt-4">
    <div class="text-subtitle-1 mb-1">Archive</div>
    <p class="text-body-2 muted mb-3">
      Archiving encrypts the project and removes it. Restoring needs {{ check?.threshold ?? 2 }} of the users below, each
      releasing their key share with their own OpenPGP key.
    </p>
    <div v-if="check">
      <v-chip v-for="u in check.users" :key="u.id" size="small" class="mr-1 mb-1" :color="u.can_restore ? 'success' : undefined" variant="tonal" :prepend-icon="u.can_restore ? 'mdi-key' : 'mdi-key-remove'">
        {{ u.username }}
      </v-chip>
      <v-alert v-if="!check.reasons.enough_key_holders" type="warning" density="compact" variant="tonal" class="mt-2">
        Not enough users with archiving keys (need {{ check.threshold }}). Users add keys under Profile → Archiving keys.
      </v-alert>
      <v-alert v-else-if="!check.reasons.permission" type="info" density="compact" variant="tonal" class="mt-2">You are not allowed to archive this project.</v-alert>
    </div>
    <div class="d-flex mt-3">
      <v-spacer />
      <confirm-dialog title="Archive project?" text="The project is encrypted, removed from this instance and can only be restored by the listed key holders together." button-text="Archive" :confirm-input="projectName" :action="archive">
        <template #activator="{ props: p }">
          <v-btn v-bind="p" color="primary" variant="tonal" prepend-icon="mdi-archive-lock" :disabled="!check?.can_archive">Archive</v-btn>
        </template>
      </confirm-dialog>
    </div>
  </v-card>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue';
import { useRouter } from 'vue-router';
import { api } from '@/api/client';
import { useToastStore } from '@/stores/toast';
import ConfirmDialog from '@/components/ConfirmDialog.vue';

type Check = { threshold: number; can_archive: boolean; users: { id: string; username: string; can_restore: boolean }[]; reasons: Record<string, boolean> };
const props = defineProps<{ projectId: string; projectName: string }>();
const router = useRouter();
const toast = useToastStore();
const check = ref<Check | null>(null);

watch(() => props.projectId, async (id) => (check.value = await api<Check>('GET', `/api/v1/pentestprojects/${id}/archive-check/`).catch(() => null)), { immediate: true });

async function archive() {
  try {
    await api('POST', `/api/v1/pentestprojects/${props.projectId}/archive/`, {});
    toast.success('Project archived');
    await router.push({ name: 'projects-archived' });
  } catch (e) {
    toast.error(e);
  }
}
</script>
