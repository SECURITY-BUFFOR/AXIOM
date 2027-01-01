<template>
  <list-page title="Users" url="/api/v1/pentestusers/">
    <template #actions>
      <v-btn v-if="auth.can.userManager || auth.can.admin" color="primary" prepend-icon="mdi-plus" :to="{ name: 'user-new' }">New user</v-btn>
    </template>
    <template #default="{ items }">
      <v-table class="ax-table">
        <thead><tr><th>Username</th><th>Name</th><th class="d-none d-sm-table-cell">Email</th><th>Roles</th><th>Active</th></tr></thead>
        <tbody>
          <tr v-for="u in items as User[]" :key="u.id" class="list-row" @click="router.push(pageOf(u))">
            <td><router-link :to="pageOf(u)" class="row-link" @click.stop>{{ u.username }}</router-link></td>
            <td>{{ u.name }}</td>
            <td class="muted d-none d-sm-table-cell">{{ u.email }}</td>
            <td><v-chip v-for="s in roles(u)" :key="s" size="x-small" class="mr-1">{{ s }}</v-chip></td>
            <td><v-icon :icon="u.is_active ? 'mdi-check' : 'mdi-close'" size="16" /></td>
          </tr>
        </tbody>
      </v-table>
    </template>
  </list-page>
</template>

<script setup lang="ts">
import { useRouter } from 'vue-router';
import ListPage from '@/components/ListPage.vue';
import type { User } from '@/api/types';
import { useAuthStore } from '@/stores/auth';

const router = useRouter();
const auth = useAuthStore();
// Roles from the account flags (`scope` describes the current session and is empty for others).
const ROLE_FLAGS: [keyof User, string][] = [
  ['is_superuser', 'superuser'],
  ['is_project_admin', 'project admin'],
  ['is_user_manager', 'user manager'],
  ['is_designer', 'designer'],
  ['is_template_editor', 'template editor'],
  ['is_global_archiver', 'global archiver'],
  ['is_guest', 'guest'],
  ['is_system_user', 'system user'],
];
const roles = (u: User) => ROLE_FLAGS.filter(([flag]) => u[flag] === true).map(([, label]) => label);
const pageOf = (u: User) => (u.id === auth.user?.id ? { name: 'self' } : { name: 'user', params: { userId: u.id } });
</script>
