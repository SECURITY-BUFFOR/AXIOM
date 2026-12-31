<template>
  <div class="page page-narrow">
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">{{ isNew ? 'New user' : form.username }}</h1>
      <v-spacer />
      <save-state v-if="!isNew" :state="save.state.value" />
    </div>
    <sign-in-details v-if="isOwn && formRef" @saved="(u) => (form.username = u.username)" />
    <user-form :form="form" :can-edit="canManage" :can-edit-roles="canManage" show-roles :hide-sign-in="isOwn" />
    <v-card v-if="isNew" class="pa-4 mb-4">
      <v-text-field v-model="password" label="Initial password" type="password" autocomplete="new-password" hint="Leave empty to require SSO login" persistent-hint />
    </v-card>
    <user-credentials v-if="!isNew && canManage && formRef" ref="credentials" :user-id="userId" :is-superuser="!!form.is_superuser" />
    <v-card v-if="!isNew && canManage" class="pa-4">
      <div class="text-subtitle-1 mb-2">Actions</div>
      <div class="d-flex flex-wrap" style="gap: 8px">
        <v-dialog v-model="pwDialog" max-width="400">
          <template #activator="{ props: p }"><v-btn v-bind="p" variant="outlined" prepend-icon="mdi-key">Reset password</v-btn></template>
          <v-card>
            <v-card-title>Reset password</v-card-title>
            <v-card-text><v-text-field v-model="password" label="New password" type="password" autofocus /></v-card-text>
            <v-card-actions><v-spacer /><v-btn variant="text" @click="pwDialog = false">Cancel</v-btn><v-btn color="primary" :disabled="!password" @click="resetPassword">Set</v-btn></v-card-actions>
          </v-card>
        </v-dialog>
        <confirm-dialog title="Reset MFA?" text="All second factors of this user are removed." button-text="Reset" :action="resetMfa">
          <template #activator="{ props: p }"><v-btn v-bind="p" variant="outlined" prepend-icon="mdi-two-factor-authentication">Reset MFA</v-btn></template>
        </confirm-dialog>
        <confirm-dialog title="Delete user?" :text="`${form.username} is removed from all projects.`" button-text="Delete" :action="remove">
          <template #activator="{ props: p }"><v-btn v-bind="p" variant="outlined" color="error" prepend-icon="mdi-delete">Delete</v-btn></template>
        </confirm-dialog>
      </div>
    </v-card>
    <div v-if="isNew" class="d-flex mt-4">
      <v-spacer />
      <v-btn variant="text" :to="{ name: 'users' }">Cancel</v-btn>
      <v-btn color="primary" class="ml-2" :loading="busy" :disabled="!form.username" @click="create">Create</v-btn>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { omit } from 'lodash-es';
import { api } from '@/api/client';
import type { User } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useAutoSave } from '@/composables/autosave';
import { useReauth } from '@/composables/reauth';
import SaveState from '@/components/SaveState.vue';
import SignInDetails from '@/components/SignInDetails.vue';
import UserForm from '@/components/UserForm.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import UserCredentials from '@/components/UserCredentials.vue';

type Form = Partial<User> & Record<string, unknown>;
const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const toast = useToastStore();
const guarded = useReauth();
const isNew = computed(() => route.name === 'user-new');
const userId = computed(() => String(route.params.userId || ''));
const isOwn = computed(() => !isNew.value && userId.value === auth.user?.id);
const canManage = computed(() => auth.can.userManager || auth.can.admin);
const fresh = (): Form => ({ username: '', email: '', is_active: true, is_superuser: false, is_project_admin: false, is_designer: false, is_template_editor: false, is_user_manager: false, is_guest: false, is_system_user: false, is_global_archiver: false });
const form = ref(fresh());
const formRef = ref<Form | null>(null);
const password = ref('');
const pwDialog = ref(false);
watch(pwDialog, () => (password.value = ''));
const busy = ref(false);

const EDITABLE: (keyof User)[] = ['username', 'email', 'phone', 'mobile', 'title_before', 'first_name', 'middle_name', 'last_name', 'title_after', 'is_active', 'is_superuser', 'is_project_admin', 'is_designer', 'is_template_editor', 'is_user_manager', 'is_guest', 'is_system_user', 'is_global_archiver'];
const pickEditable = (u: User): Form => Object.fromEntries(EDITABLE.map((k) => [k, u[k]])) as Form;

/** Whose data the form has. While somebody leaves, the address is another one already. */
let shown = '';
const save = useAutoSave(formRef, async (_, changed) => {
  // The own username and email are changed in `SignInDetails`.
  const data = shown === auth.user?.id ? omit(changed, ['username', 'email']) : changed;
  return pickEditable(await api<User>('PATCH', `/api/v1/pentestusers/${shown}/`, data));
}, { readonly: computed(() => !canManage.value) });

/** Also after creating a user: the address changes then, but the page stays. */
async function load(id: string) {
  await save.flush();
  if (id !== userId.value) return;
  shown = id;
  formRef.value = null;
  password.value = '';
  if (!id) return void (form.value = fresh());
  try {
    const user = await api<User>('GET', `/api/v1/pentestusers/${id}/`);
    if (id !== userId.value) return;
    form.value = pickEditable(user);
    formRef.value = form.value;
    save.markClean();
  } catch (e) {
    toast.error(e);
    await router.replace({ name: 'users' });
  }
}
watch(userId, load, { immediate: true });

async function create() {
  if (busy.value) return;
  busy.value = true;
  try {
    const u = await api<User>('POST', '/api/v1/pentestusers/', { ...form.value, password: password.value || null });
    await router.push({ name: 'user', params: { userId: u.id } });
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
async function resetPassword() {
  const done = await guarded(() => api('POST', `/api/v1/pentestusers/${userId.value}/reset-password/`, { password: password.value }));
  if (done === undefined) return;
  toast.success('Password set');
  pwDialog.value = false;
}
const credentials = ref<{ load: () => Promise<void> } | null>(null);
async function resetMfa() {
  const done = await guarded(async () => {
    const methods = await api<{ id: string }[]>('GET', `/api/v1/pentestusers/${userId.value}/mfa/`);
    for (const m of methods) await api('DELETE', `/api/v1/pentestusers/${userId.value}/mfa/${m.id}/`);
    return true;
  });
  if (!done) return;
  await credentials.value?.load();
  toast.success('MFA reset');
}
async function remove() {
  try {
    await api('DELETE', `/api/v1/pentestusers/${userId.value}/`);
    await router.push({ name: 'users' });
  } catch (e) {
    toast.error(e);
  }
}
</script>
