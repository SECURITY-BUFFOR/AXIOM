<template>
  <div class="page page-narrow">
    <h1 class="ax-h1 mb-4">New project</h1>
    <v-card class="pa-4">
      <v-form @submit.prevent="create">
        <v-text-field v-model="name" label="Name" autofocus class="mb-3" />
        <v-autocomplete v-model="design" :items="designs" item-title="name" item-value="id" label="Design" class="mb-3" :loading="loadingDesigns">
          <template #item="{ props: p, item }">
            <v-list-item v-bind="p" :subtitle="`${item.raw.language} · ${item.raw.scope} · ${item.raw.status}`" />
          </template>
        </v-autocomplete>
        <v-combobox v-model="tags" label="Tags" multiple chips closable-chips class="mb-3" />
        <v-autocomplete v-model="members" :items="users" item-title="username" item-value="id" label="Members" multiple chips closable-chips class="mb-4" />
        <div class="d-flex">
          <v-spacer />
          <v-btn variant="text" :to="{ name: 'projects' }">Cancel</v-btn>
          <v-btn type="submit" color="primary" class="ml-2" :loading="busy" :disabled="!name || !design">Create</v-btn>
        </div>
      </v-form>
    </v-card>
  </div>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { useRouter } from 'vue-router';
import { api, apiAll } from '@/api/client';
import type { DesignShort, Project, UserShort } from '@/api/types';
import { useToastStore } from '@/stores/toast';
import { useAuthStore } from '@/stores/auth';

const router = useRouter();
const toast = useToastStore();
const auth = useAuthStore();
const name = ref('');
const design = ref<string | null>(null);
const tags = ref<string[]>([]);
const members = ref<string[]>(auth.user ? [auth.user.id] : []);
const designs = ref<DesignShort[]>([]);
const users = ref<UserShort[]>([]);
const loadingDesigns = ref(true);
const busy = ref(false);

onMounted(async () => {
  try {
    [designs.value, users.value] = await Promise.all([apiAll<DesignShort>('/api/v1/projecttypes/?scope=global&scope=private'), apiAll<UserShort>('/api/v1/pentestusers/')]);
    designs.value = designs.value.filter((d) => d.status !== 'deprecated');
  } catch (e) {
    toast.error(e);
  } finally {
    loadingDesigns.value = false;
  }
});

async function create() {
  if (busy.value) return;
  busy.value = true;
  try {
    const roles = (auth.settings?.project_member_roles || []).filter((r) => r.default).map((r) => r.role);
    const p = await api<Project>('POST', '/api/v1/pentestprojects/', {
      name: name.value,
      project_type: design.value,
      tags: tags.value,
      members: members.value.map((id) => ({ id, roles: roles.length ? roles : ['lead', 'pentester'] })),
    });
    await router.push({ name: 'reporting', params: { projectId: p.id } });
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
</script>
