<template>
  <v-card class="pa-4 mb-4">
    <div class="text-subtitle-1 mb-2">Sign-in methods</div>

    <div class="text-body-2 font-weight-medium mt-2">Second factors</div>
    <v-table v-if="mfa?.length" density="compact">
      <tbody>
        <tr v-for="m in mfa" :key="m.id">
          <td>{{ m.name }}</td>
          <td class="muted">{{ m.method_type }}<v-chip v-if="m.is_primary" size="x-small" class="ml-2">primary</v-chip></td>
          <td class="text-right">
            <confirm-dialog v-if="canChange" title="Remove second factor?" :text="`“${m.name}” is removed. Without another second factor the password is enough to sign in.`" button-text="Remove" :action="() => del(`mfa/${m.id}`)">
              <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" icon="mdi-delete" title="Remove" aria-label="Remove" /></template>
            </confirm-dialog>
          </td>
        </tr>
      </tbody>
    </v-table>
    <p v-else-if="mfa === null" class="text-error text-body-2" role="alert">{{ UNREAD }}</p>
    <div v-else-if="mfa" class="muted text-body-2">None</div>

    <div class="text-body-2 font-weight-medium mt-4">API tokens</div>
    <v-table v-if="tokens?.length" density="compact">
      <tbody>
        <tr v-for="t in tokens" :key="t.id">
          <td>{{ t.name }}</td>
          <td class="muted">{{ t.expire_date ? `expires ${t.expire_date}` : 'no expiry' }}<span v-if="t.last_used"> · last used {{ new Date(t.last_used).toLocaleDateString() }}</span></td>
          <td class="text-right">
            <confirm-dialog v-if="canChange" title="Revoke token?" :text="`Programs that use “${t.name}” can no longer sign in.`" button-text="Revoke" :action="() => del(`apitokens/${t.id}`)">
              <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" icon="mdi-delete" title="Revoke" aria-label="Revoke" /></template>
            </confirm-dialog>
          </td>
        </tr>
      </tbody>
    </v-table>
    <p v-else-if="tokens === null" class="text-error text-body-2" role="alert">{{ UNREAD }}</p>
    <div v-else-if="tokens" class="muted text-body-2">None</div>

    <div class="text-body-2 font-weight-medium mt-4">Single sign-on identities</div>
    <v-table v-if="identities?.length" density="compact">
      <tbody>
        <tr v-for="i in identities" :key="i.id">
          <td>{{ i.provider }}</td>
          <td class="muted">{{ i.identifier }}</td>
          <td class="text-right">
            <confirm-dialog v-if="canChange" title="Unlink identity?" :text="`“${i.identifier}” can no longer be used to sign in.`" button-text="Unlink" :action="() => del(`identities/${i.id}`)">
              <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" icon="mdi-delete" title="Unlink" aria-label="Unlink" /></template>
            </confirm-dialog>
          </td>
        </tr>
      </tbody>
    </v-table>
    <p v-else-if="identities === null" class="text-error text-body-2" role="alert">{{ UNREAD }}</p>
    <div v-else-if="identities" class="muted text-body-2">None</div>
    <v-form v-if="canChange" class="d-flex ga-2 mt-2" @submit.prevent="addIdentity">
      <v-combobox v-model="provider" :items="providerIds" label="Provider" density="compact" hide-details style="max-width: 200px" />
      <v-text-field v-model="identifier" label="Identifier (e.g. email)" density="compact" hide-details />
      <v-btn type="submit" variant="outlined" :loading="busy" :disabled="!provider || !identifier">Link</v-btn>
    </v-form>
  </v-card>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { api } from '@/api/client';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { useReauth } from '@/composables/reauth';
import { useAuthStore } from '@/stores/auth';

const props = defineProps<{ userId: string; isSuperuser: boolean }>();
const auth = useAuthStore();
const guarded = useReauth();
type Row = Record<string, any>;
/** `null` when it could not be read, and nothing until that is known. */
type Rows = Row[] | null;
const mfa = ref<Rows>();
const tokens = ref<Rows>();
const identities = ref<Rows>();
const UNREAD = 'AXIOM could not read them, so there may be some. Load the page again.';
const provider = ref('');
const identifier = ref('');
const busy = ref(false);
// User managers cannot change superusers.
const canChange = computed(() => auth.can.admin || (auth.can.userManager && !props.isSuperuser));
const providerIds = computed(() => (auth.settings?.auth_providers ?? []).map((p: { id: string }) => p.id).filter((id: string) => id !== 'local'));
const base = computed(() => `/api/v1/pentestusers/${props.userId}`);

async function load() {
  const get = (p: string) => api<Row[] | { results: Row[] }>('GET', `${base.value}/${p}/`).then((r) => (Array.isArray(r) ? r : r.results)).catch(() => null);
  [mfa.value, tokens.value, identities.value] = await Promise.all([get('mfa'), get('apitokens'), get('identities')]);
}
async function del(path: string) {
  if ((await guarded(() => api('DELETE', `${base.value}/${path}/`))) !== undefined) await load();
}
async function addIdentity() {
  if (busy.value) return;
  busy.value = true;
  const done = await guarded(() => api('POST', `${base.value}/identities/`, { provider: provider.value, identifier: identifier.value }));
  busy.value = false;
  if (done === undefined) return;
  identifier.value = '';
  await load();
}
onMounted(load);
defineExpose({ load });
</script>
