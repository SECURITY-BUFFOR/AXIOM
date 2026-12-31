<template>
  <div v-if="form" class="page">
    <div class="page-header">
      <h1 class="ax-h1">Overview</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
    </div>
    <div class="settings-grid">
      <section class="settings-col">
        <v-card class="pa-5 mb-4">
          <h2 class="ax-h3 mb-4">General</h2>
          <v-text-field v-model="form.name" label="Name" :readonly="!canEdit" class="mb-4" />
          <v-combobox v-model="form.tags" label="Tags" multiple chips closable-chips :readonly="!canEdit" class="mb-4" />
          <div class="d-flex flex-wrap align-start" style="gap: 16px">
            <v-select v-model="form.language" :items="languages" item-title="name" item-value="code" label="Language" :readonly="!canEdit" style="flex: 1 1 200px" />
            <v-autocomplete v-model="form.project_type" :items="designItems" item-title="name" item-value="id" label="Design" :readonly="!canEdit" style="flex: 2 1 280px" hint="Changing the design migrates existing data to the new field structure." persistent-hint />
          </div>
          <v-checkbox v-model="form.override_finding_order" label="Order findings manually" :readonly="!canEdit" density="compact" class="mt-2" />
        </v-card>

        <v-card class="pa-5 mb-4">
          <h2 class="ax-h3 mb-3">Actions</h2>
          <div class="d-flex flex-wrap" style="gap: 8px">
            <v-btn variant="outlined" prepend-icon="mdi-download" @click="exportProject(false)">Export</v-btn>
            <v-btn variant="outlined" prepend-icon="mdi-download-multiple" @click="exportProject(true)">Export with notes and files</v-btn>
            <v-btn variant="outlined" prepend-icon="mdi-content-copy" :loading="copying" @click="copy">Duplicate</v-btn>
            <v-btn v-if="!store.readonly" variant="outlined" prepend-icon="mdi-lock-outline" @click="setReadonly(true)">Mark finished</v-btn>
            <v-btn v-else variant="outlined" prepend-icon="mdi-lock-open-outline" @click="setReadonly(false)">Reopen</v-btn>
            <v-btn v-if="store.design" variant="outlined" prepend-icon="mdi-palette-outline" :to="{ name: 'design', params: { designId: store.design.id } }">Edit project design</v-btn>
            <confirm-dialog v-if="auth.can.deleteProjects" title="Delete project?" text="This permanently removes the project with all findings, notes and files." button-text="Delete" :confirm-input="store.project?.name" :action="remove">
              <template #activator="{ props: p }"><v-btn v-bind="p" color="error" variant="outlined" prepend-icon="mdi-delete-outline">Delete</v-btn></template>
            </confirm-dialog>
          </div>
        </v-card>
        <archive-card v-if="store.readonly && store.project" :project-id="store.project.id" :project-name="store.project.name" />
      </section>

      <section class="settings-col">
        <v-card class="pa-5 mb-4">
          <h2 class="ax-h3 mb-1">People</h2>
          <p class="ax-meta mb-4">Members can open and edit the project. Group members get access while they are in the group.</p>

          <div class="ax-label mb-2">Members</div>
          <div v-for="(m, i) in form.members" :key="m.id" class="person-row">
            <v-avatar size="28" class="person-avatar">{{ initials(m) }}</v-avatar>
            <div class="person-name">
              <div class="text-truncate">{{ m.name || m.username }}</div>
              <div class="ax-meta text-truncate">@{{ m.username }}</div>
            </div>
            <v-select v-model="m.roles" :items="roleNames" multiple chips closable-chips density="compact" placeholder="No roles" :readonly="!canEdit" hide-details class="person-roles" aria-label="Roles" />
            <v-btn v-if="canEdit" icon="mdi-close" size="small" variant="text" :aria-label="`Remove ${m.username}`" @click="form.members.splice(i, 1)" />
          </div>
          <v-autocomplete v-if="canEdit" v-model="addMember" :items="availableUsers" :item-title="(u: UserShort) => u.name ? `${u.name} (@${u.username})` : u.username" item-value="id" placeholder="Add a member" prepend-inner-icon="mdi-account-plus-outline" density="compact" class="mt-3" @update:model-value="onAddMember" />

          <div class="ax-label mt-6 mb-2">Groups</div>
          <div v-for="(g, i) in form.groups" :key="g.id" class="person-row">
            <v-avatar size="28" class="person-avatar"><v-icon icon="mdi-account-group-outline" size="16" /></v-avatar>
            <div class="person-name">
              <div class="text-truncate">{{ g.name }}</div>
              <div class="ax-meta">{{ groupSize(g.id) }}</div>
            </div>
            <v-select v-model="g.roles" :items="roleNames" multiple chips closable-chips density="compact" placeholder="No roles" :readonly="!canEdit" hide-details class="person-roles" aria-label="Roles for the group" />
            <v-btn v-if="canEdit" icon="mdi-close" size="small" variant="text" :aria-label="`Remove group ${g.name}`" @click="form.groups.splice(i, 1)" />
          </div>
          <p v-if="!form.groups.length && allGroups.length" class="ax-meta">No groups. Add one to give all its members access.</p>
          <p v-else-if="!allGroups.length" class="ax-meta">
            No groups exist yet.
            <router-link v-if="auth.can.admin || auth.can.userManager" :to="{ name: 'groups' }">Create a group</router-link>
          </p>
          <v-autocomplete v-if="canEdit && allGroups.length" v-model="addGroup" :items="availableGroups" item-title="name" item-value="id" placeholder="Add a group" prepend-inner-icon="mdi-account-multiple-plus-outline" density="compact" class="mt-3" @update:model-value="onAddGroup" />

          <template v-if="viaGroups.length">
            <div class="ax-label mt-6 mb-2">Access through groups</div>
            <div v-for="m in viaGroups" :key="m.id" class="person-row person-row--quiet">
              <v-avatar size="28" class="person-avatar">{{ initials(m) }}</v-avatar>
              <div class="person-name">
                <div class="text-truncate">{{ m.name || m.username }}</div>
                <div class="ax-meta text-truncate">via {{ groupNames(m.via_groups) }}</div>
              </div>
              <div class="d-flex flex-wrap" style="gap: 4px">
                <v-chip v-for="r in m.roles" :key="r" size="small" variant="tonal">{{ r }}</v-chip>
              </div>
            </div>
          </template>
          <div v-if="form.imported_members.length" class="ax-meta mt-4">Imported members (not users of this instance): {{ form.imported_members.map((m) => m.username || m.name).join(', ') }}</div>
        </v-card>
      </section>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { useRouter } from 'vue-router';
import { cloneDeep } from 'lodash-es';
import { api, apiAll, apiBlob, download } from '@/api/client';
import type { DesignShort, Member, Project, ProjectGroup, UserGroup, UserShort } from '@/api/types';
import { useProjectStore } from '@/stores/project';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useAutoSave } from '@/composables/autosave';
import { exportFilename } from '@/util/format';
import SaveState from '@/components/SaveState.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import ArchiveCard from '@/components/archive/ArchiveCard.vue';

type Form = Pick<Project, 'name' | 'tags' | 'language' | 'project_type' | 'override_finding_order' | 'members' | 'imported_members'> & { groups: ProjectGroup[] };

const router = useRouter();
const store = useProjectStore();
const auth = useAuthStore();
const toast = useToastStore();
const form = ref<Form | null>(null);
const designs = ref<DesignShort[]>([]);
const users = ref<UserShort[]>([]);
const addMember = ref<string | null>(null);
const canEdit = computed(() => auth.can.updateProjectSettings);
const languages = computed(() => (auth.settings?.languages || []).filter((l) => l.enabled));
const roleNames = computed(() => (auth.settings?.project_member_roles || [{ role: 'lead' }, { role: 'pentester' }, { role: 'reviewer' }]).map((r) => r.role));
const availableUsers = computed(() => users.value.filter((u) => !form.value?.members.some((m) => m.id === u.id)));

/** Whose data the form has. While somebody leaves, the address is another one already. */
let shown = '';
const save = useAutoSave(form, async (_, { members, groups, ...rest }) => {
  const people = (list: (Member | ProjectGroup)[]) => list.map(({ id, roles }) => ({ id, roles }));
  const res = await store.updateProject(shown, { ...rest, ...(members && { members: people(members) }), ...(groups && { groups: people(groups) }) } as Partial<Project> & Record<string, unknown>);
  return pick(res);
}, { readonly: computed(() => !canEdit.value) });

function pick(p: Project): Form {
  // The member list edits individual memberships only; group access is shown separately.
  const members = p.members.filter((m) => m.direct !== false).map((m) => ({ ...m, roles: m.direct_roles ?? m.roles }));
  return cloneDeep({ name: p.name, tags: p.tags, language: p.language, project_type: p.project_type, override_finding_order: p.override_finding_order, members, groups: p.groups ?? [], imported_members: p.imported_members });
}
watch(
  () => store.project,
  (project) => {
    // What others changed is taken over, unless somebody is changing something here.
    if (!project || (project.id === shown && save.isUnsaved())) return;
    shown = project.id;
    form.value = pick(project);
    save.markClean();
  },
  { immediate: true },
);

const designItems = computed(() => {
  const own = store.design;
  return own && !designs.value.some((d) => d.id === own.id) ? [...designs.value, own] : designs.value;
});
onMounted(async () => {
  try {
    // The project may have been open for hours.
    [designs.value, users.value] = await Promise.all([apiAll<DesignShort>('/api/v1/projecttypes/?scope=global&scope=private'), apiAll<UserShort>('/api/v1/pentestusers/'), store.load(shown, true)]);
  } catch (e) {
    toast.error(e);
  }
});

// ---- groups ----
const allGroups = ref<UserGroup[]>([]);
const addGroup = ref<string | null>(null);
const availableGroups = computed(() => allGroups.value.filter((g) => !form.value?.groups.some((x) => x.id === g.id)));
const viaGroups = computed(() => (store.project?.members ?? []).filter((m) => m.direct === false));
function onAddGroup(id: string | null) {
  const g = allGroups.value.find((x) => x.id === id);
  if (g && form.value) form.value.groups.push({ id: g.id, name: g.name, roles: roleNames.value.filter((r) => (auth.settings?.project_member_roles || []).find((x) => x.role === r)?.default) });
  addGroup.value = null;
}
function groupSize(id: string) {
  const n = allGroups.value.find((g) => g.id === id)?.members.length;
  return n === undefined ? '' : `${n} ${n === 1 ? 'member' : 'members'}`;
}
function groupNames(ids: string[] | undefined) {
  return (ids ?? []).map((id) => form.value?.groups.find((g) => g.id === id)?.name ?? allGroups.value.find((g) => g.id === id)?.name ?? 'a group').join(', ');
}
function initials(u: UserShort) {
  const parts = (u.name || u.username).trim().split(/\s+/);
  return ((parts[0]?.[0] ?? '') + (parts.length > 1 ? parts[parts.length - 1][0] : (parts[0]?.[1] ?? ''))).toUpperCase();
}
void api<UserGroup[]>('GET', '/api/v1/usergroups/').then((g) => (allGroups.value = g)).catch(() => undefined);

function onAddMember(id: string | null) {
  const u = users.value.find((x) => x.id === id);
  if (u && form.value) form.value.members.push({ ...u, roles: roleNames.value.filter((r) => (auth.settings?.project_member_roles || []).find((x) => x.role === r)?.default) } as Member);
  addMember.value = null;
}
async function exportProject(all: boolean) {
  try {
    const { blob } = await apiBlob('POST', `/api/v1/pentestprojects/${store.project!.id}/export/`, all ? { export_all: true } : {});
    download(blob, exportFilename('project', store.project!.name));
  } catch (e) {
    toast.error(e);
  }
}
const copying = ref(false);
async function copy() {
  if (copying.value) return;
  copying.value = true;
  try {
    await save.flush();
    const p = await api<Project>('POST', `/api/v1/pentestprojects/${store.project!.id}/copy/`, { name: `${store.project!.name} (copy)` });
    await router.push({ name: 'project', params: { projectId: p.id } });
  } catch (e) {
    toast.error(e);
  } finally {
    copying.value = false;
  }
}
async function setReadonly(readonly: boolean) {
  try {
    await api('PUT', `/api/v1/pentestprojects/${store.project!.id}/readonly/`, { readonly });
    await store.load(store.project!.id, true);
  } catch (e) {
    toast.error(e);
  }
}
async function remove() {
  try {
    await api('DELETE', `/api/v1/pentestprojects/${store.project!.id}/`);
    await router.push({ name: 'projects' });
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.settings-grid { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 24px; align-items: start; }
@media (max-width: 1100px) { .settings-grid { grid-template-columns: minmax(0, 1fr); } }
.person-row { display: flex; align-items: center; gap: 12px; padding: 6px 0; border-bottom: 1px solid var(--ax-line); }
.person-row:last-of-type { border-bottom: 0; }
.person-row--quiet { opacity: 0.85; }
.person-avatar { background: rgba(var(--v-theme-on-surface), 0.08); font-size: 11px; font-weight: 600; flex-shrink: 0; }
.person-name { flex: 1 1 140px; min-width: 0; }
.person-roles { flex: 2 1 220px; max-width: 360px; }
</style>
