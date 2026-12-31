<template>
  <div class="page">
    <div class="page-header">
      <h1 class="ax-h1">Groups</h1>
      <v-spacer />
      <v-btn v-if="canManage" color="primary" prepend-icon="mdi-plus" @click="openNew">New group</v-btn>
    </div>
    <p class="ax-meta mb-4" style="max-width: 72ch">
      Add a group to a project to give all its members access. People added to or removed from a group gain or lose access to its projects right away.
    </p>
    <v-text-field v-model="search" prepend-inner-icon="mdi-magnify" placeholder="Search groups" clearable density="compact" style="max-width: 360px" class="mb-4" />
    <v-progress-linear v-if="loading" indeterminate class="mb-2" />

    <v-table v-if="visible.length" class="groups-table">
      <thead>
        <tr><th>Name</th><th>Description</th><th>Members</th></tr>
      </thead>
      <tbody>
        <tr v-for="g in visible" :key="g.id" class="list-row" tabindex="0" @click="openEdit(g)" @keydown.enter="openEdit(g)">
          <td class="font-weight-medium">{{ g.name }}</td>
          <td class="muted">{{ g.description }}</td>
          <td>
            <div class="d-flex align-center" style="gap: 6px">
              <span class="mono">{{ g.members.length }}</span>
              <span class="ax-meta text-truncate" style="max-width: 420px">{{ g.members.map((m) => m.username).join(', ') }}</span>
            </div>
          </td>
        </tr>
      </tbody>
    </v-table>
    <div v-else-if="!loading" class="empty">
      <v-icon icon="mdi-account-group-outline" size="40" class="muted mb-2" />
      <div class="mb-3">{{ search ? `No group matches “${search}”.` : 'No groups yet.' }}</div>
      <v-btn v-if="canManage && !search" color="primary" prepend-icon="mdi-plus" @click="openNew">Create the first group</v-btn>
    </div>

    <v-dialog v-model="dialog" max-width="560">
      <v-card :title="editing?.id ? 'Edit group' : 'New group'">
        <v-card-text v-if="editing">
          <v-text-field v-model="editing.name" label="Name" :readonly="!canManage" autofocus class="mb-4" :error-messages="errors.name" />
          <v-textarea v-model="editing.description" label="Description" rows="2" :readonly="!canManage" class="mb-4" />
          <v-autocomplete
            v-model="editing.members"
            :items="users"
            :item-title="(u: UserShort) => (u.name ? `${u.name} (@${u.username})` : u.username)"
            item-value="id"
            label="Members"
            multiple
            chips
            closable-chips
            :readonly="!canManage"
            :error-messages="errors.members"
          />
        </v-card-text>
        <v-card-actions>
          <confirm-dialog v-if="canManage && editing?.id" title="Delete group?" text="Its members lose the access they had only through this group." button-text="Delete" :action="remove">
            <template #activator="{ props: p }"><v-btn v-bind="p" color="error" variant="text">Delete</v-btn></template>
          </confirm-dialog>
          <v-spacer />
          <v-btn variant="text" @click="dialog = false">Cancel</v-btn>
          <v-btn v-if="canManage" color="primary" variant="flat" :loading="busy" :disabled="!editing?.name.trim()" @click="saveGroup">{{ editing?.id ? 'Save' : 'Create group' }}</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { isEqual, pickBy } from 'lodash-es';
import { api, apiAll, ApiError } from '@/api/client';
import type { UserGroup, UserShort } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import ConfirmDialog from '@/components/ConfirmDialog.vue';

const auth = useAuthStore();
const toast = useToastStore();
const canManage = computed(() => auth.can.admin || auth.can.userManager);
const groups = ref<UserGroup[]>([]);
const users = ref<UserShort[]>([]);
const loading = ref(false);
const search = ref<string | null>('');
const visible = computed(() => {
  const q = (search.value || '').trim().toLowerCase();
  return q ? groups.value.filter((g) => `${g.name} ${g.description}`.toLowerCase().includes(q)) : groups.value;
});

async function load() {
  loading.value = true;
  try {
    groups.value = await api<UserGroup[]>('GET', '/api/v1/usergroups/');
  } catch (e) {
    toast.error(e);
  } finally {
    loading.value = false;
  }
}
onMounted(async () => {
  await load();
  users.value = await apiAll<UserShort>('/api/v1/pentestusers/').catch(() => []);
});

const dialog = ref(false);
const busy = ref(false);
const editing = ref<{ id?: string; name: string; description: string; members: string[] } | null>(null);
let opened: typeof editing.value = null;
const errors = ref<Record<string, string[]>>({});
function openNew() {
  editing.value = { name: '', description: '', members: [] };
  errors.value = {};
  dialog.value = true;
}
function openEdit(g: UserGroup) {
  editing.value = { id: g.id, name: g.name, description: g.description, members: g.members.map((m) => m.id) };
  opened = { ...editing.value };
  errors.value = {};
  dialog.value = true;
}
async function saveGroup() {
  const e = editing.value;
  if (!e || busy.value) return;
  busy.value = true;
  errors.value = {};
  try {
    // Only what was changed here: others may have taken somebody out of the group meanwhile.
    if (e.id) await api('PATCH', `/api/v1/usergroups/${e.id}/`, pickBy(e, (v, k) => !isEqual(v, opened![k as keyof typeof e])));
    else await api('POST', '/api/v1/usergroups/', e);
    toast.success(e.id ? 'Group saved' : 'Group created');
    dialog.value = false;
    await load();
  } catch (err) {
    if (err instanceof ApiError && err.data && typeof err.data === 'object') errors.value = err.data as Record<string, string[]>;
    if (!errors.value.name && !errors.value.members) toast.error(err);
  } finally {
    busy.value = false;
  }
}
async function remove() {
  if (!editing.value?.id) return;
  try {
    await api('DELETE', `/api/v1/usergroups/${editing.value.id}/`);
    toast.success('Group deleted');
    dialog.value = false;
    await load();
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.groups-table { background: rgb(var(--v-theme-surface)); border: 1px solid var(--ax-line); }
.groups-table tbody tr:hover { background: var(--ax-hover); }
.empty { display: flex; flex-direction: column; align-items: center; padding: 48px 16px; color: rgba(var(--v-theme-on-surface), 0.75); }
</style>
