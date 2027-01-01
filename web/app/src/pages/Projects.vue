<template>
  <list-page ref="list" :title="finished ? 'Finished projects' : 'Projects'" url="/api/v1/pentestprojects/" :params="{ readonly: finished ? 'true' : 'false' }">
    <template #actions>
      <v-btn-toggle :model-value="finished ? 1 : 0" density="compact" variant="outlined" mandatory>
        <v-btn size="small" :to="{ name: 'projects' }">Active</v-btn>
        <v-btn size="small" :to="{ name: 'projects-finished' }">Finished</v-btn>
        <v-btn size="small" :to="{ name: 'projects-archived' }">Archived</v-btn>
      </v-btn-toggle>
      <import-button v-if="auth.can.importProjects" url="/api/v1/pentestprojects/import/" @imported="list?.reload()" />
      <v-btn v-if="auth.can.createProjects" color="primary" prepend-icon="mdi-plus" :to="{ name: 'project-new' }">New project</v-btn>
    </template>
    <template #default="{ items }">
      <v-table class="ax-table">
        <thead>
          <tr><th>Name</th><th class="d-none d-sm-table-cell">Tags</th><th class="d-none d-sm-table-cell">Members</th><th>Updated</th></tr>
        </thead>
        <tbody>
          <tr v-for="p in items as ProjectShort[]" :key="p.id" class="list-row" @click="router.push({ name: 'reporting', params: { projectId: p.id } })">
            <td>
              <v-icon v-if="p.readonly" icon="mdi-lock" size="16" class="mr-1 muted" /><router-link :to="{ name: 'reporting', params: { projectId: p.id } }" class="row-link" @click.stop>{{ p.name }}</router-link>
            </td>
            <td class="d-none d-sm-table-cell"><v-chip v-for="t in p.tags" :key="t" size="x-small" class="mr-1">{{ t }}</v-chip></td>
            <td class="muted d-none d-sm-table-cell">{{ p.members.map((m) => m.username).join(', ') }}</td>
            <td class="muted">{{ relative(p.updated) }}</td>
          </tr>
        </tbody>
      </v-table>
    </template>
  </list-page>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import ListPage from '@/components/ListPage.vue';
import ImportButton from '@/components/ImportButton.vue';
import type { ProjectShort } from '@/api/types';
import { relative } from '@/util/format';
import { useAuthStore } from '@/stores/auth';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const list = ref<{ reload: () => Promise<void> } | null>(null);
const finished = computed(() => route.meta.finished === true);
</script>
