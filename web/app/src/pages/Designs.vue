<template>
  <list-page ref="list" title="Designs" url="/api/v1/projecttypes/" :params="{ scope: scopes }">
    <template #actions>
      <import-button v-if="auth.can.designer || auth.can.admin || auth.can.privateDesigns" url="/api/v1/projecttypes/import/" :extra="{ scope: importScope }" @imported="list?.reload()" />
      <v-btn v-if="auth.can.designer || auth.can.admin || auth.can.privateDesigns" color="primary" prepend-icon="mdi-plus" @click="dialog = true">New design</v-btn>
    </template>
    <template #filters>
      <v-select v-model="scopes" :items="[{ title: 'Global', value: 'global' }, { title: 'Private', value: 'private' }]" multiple density="compact" label="Scope" style="max-width: 220px" />
    </template>
    <template #default="{ items }">
      <v-table class="ax-table">
        <thead><tr><th>Name</th><th class="d-none d-sm-table-cell">Language</th><th class="d-none d-sm-table-cell">Status</th><th>Scope</th><th class="d-none d-sm-table-cell">Tags</th><th class="d-none d-sm-table-cell">Used by</th><th class="d-none d-sm-table-cell">Updated</th></tr></thead>
        <tbody>
          <tr v-for="d in items as DesignShort[]" :key="d.id" class="list-row" @click="router.push({ name: 'design', params: { designId: d.id } })">
            <td><router-link :to="{ name: 'design', params: { designId: d.id } }" class="row-link" @click.stop>{{ d.name }}</router-link></td>
            <td class="d-none d-sm-table-cell">{{ d.language }}</td>
            <td class="d-none d-sm-table-cell">{{ d.status }}</td>
            <td>{{ d.scope }}</td>
            <td class="d-none d-sm-table-cell"><v-chip v-for="t in d.tags" :key="t" size="x-small" class="mr-1">{{ t }}</v-chip></td>
            <td class="d-none d-sm-table-cell">{{ d.usage_count }}</td>
            <td class="muted d-none d-sm-table-cell">{{ relative(d.updated) }}</td>
          </tr>
        </tbody>
      </v-table>
    </template>
  </list-page>
  <v-dialog v-model="dialog" max-width="440">
    <v-card>
      <v-card-title>New design</v-card-title>
      <v-card-text>
        <v-text-field v-model="name" label="Name" autofocus class="mb-3" />
        <v-select v-model="scope" :items="scopeChoices" label="Scope" />
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="dialog = false">Cancel</v-btn>
        <v-btn color="primary" :disabled="!name" :loading="busy" @click="create">Create</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRouter } from 'vue-router';
import ListPage from '@/components/ListPage.vue';
import ImportButton from '@/components/ImportButton.vue';
import { api } from '@/api/client';
import type { Design, DesignShort } from '@/api/types';
import { relative } from '@/util/format';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';

const router = useRouter();
const auth = useAuthStore();
const toast = useToastStore();
const list = ref<{ reload: () => Promise<void> } | null>(null);
const scopes = ref(['global', 'private']);
const dialog = ref(false);
const name = ref('');
const busy = ref(false);
const scopeChoices = computed(() => {
  const out: string[] = [];
  if (auth.can.designer || auth.can.admin) out.push('global');
  if (auth.can.privateDesigns) out.push('private');
  return out;
});
const scope = ref(scopeChoices.value[0] || 'global');
/** What is imported is for everybody only when the list shows nothing else, or there is no other choice. */
const importScope = computed(() => scopeChoices.value.find((s) => s === 'private' && scopes.value.includes(s)) ?? scopeChoices.value[0]);

async function create() {
  if (busy.value) return;
  busy.value = true;
  try {
    const d = await api<Design>('POST', '/api/v1/projecttypes/', { name: name.value, scope: scope.value });
    await router.push({ name: 'design', params: { designId: d.id } });
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
</script>
