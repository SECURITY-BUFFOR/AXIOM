<template>
  <v-card class="pa-4 mb-4">
    <div class="text-subtitle-1 mb-2">Sign-in methods</div>

    <div class="text-body-2 font-weight-medium mt-2">Second factors</div>
    <v-table v-if="mfa.length" density="compact">
      <tbody>
        <tr v-for="m in mfa" :key="m.id">
          <td>{{ m.name }}</td>
          <td class="muted">{{ m.method_type }}<v-chip v-if="m.is_primary" size="x-small" class="ml-2">primary</v-chip></td>
          <td class="text-right"><v-btn v-if="canChange" size="small" variant="text" icon="mdi-delete" title="Remove" @click="del(`mfa/${m.id}`)" /></td>
        </tr>
      </tbody>
    </v-table>
    <div v-else class="muted text-body-2">None</div>

    <div class="text-body-2 font-weight-medium mt-4">API tokens</div>
    <v-table v-if="tokens.length" density="compact">
      <tbody>
        <tr v-for="t in tokens" :key="t.id">
          <td>{{ t.name }}</td>
          <td class="muted">{{ t.expire_date ? `expires ${t.expire_date}` : 'no expiry' }}<span v-if="t.last_used"> · last used {{ new Date(t.last_used).toLocaleDateString() }}</span></td>
          <td class="text-right"><v-btn v-if="canChange" size="small" variant="text" icon="mdi-delete" title="Revoke" @click="del(`apitokens/${t.id}`)" /></td>
        </tr>
      </tbody>
    </v-table>
    <div v-else class="muted text-body-2">None</div>

    <div class="text-body-2 font-weight-medium mt-4">Single sign-on identities</div>
    <v-table v-if="identities.length" density="compact">
      <tbody>
        <tr v-for="i in identities" :key="i.id">
          <td>{{ i.provider }}</td>
          <td class="muted">{{ i.identifier }}</td>
          <td class="text-right"><v-btn v-if="canChange" size="small" variant="text" icon="mdi-delete" title="Unlink" @click="del(`identities/${i.id}`)" /></td>
        </tr>
      </tbody>
    </v-table>
    <div v-else class="muted text-body-2">None</div>
    <v-form v-if="canChange" class="d-flex ga-2 mt-2" @submit.prevent="addIdentity">
      <v-combobox v-model="provider" :items="providerIds" label="Provider" density="compact" hide-details style="max-width: 200px" />
      <v-text-field v-model="identifier" label="Identifier (e.g. email)" density="compact" hide-details />
      <v-btn type="submit" variant="outlined" :disabled="!provider || !identifier">Link</v-btn>
    </v-form>
  </v-card>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { api } from '@/api/client';
import { useReauth } from '@/composables/reauth';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';

const props = defineProps<{ userId: string; isSuperuser: boolean }>();
const auth = useAuthStore();
const toast = useToastStore();
const guarded = useReauth();
type Row = Record<string, any>;
const mfa = ref<Row[]>([]);
const tokens = ref<Row[]>([]);
const identities = ref<Row[]>([]);
const provider = ref('');
const identifier = ref('');
// User managers cannot change superusers.
const canChange = computed(() => auth.can.admin || (auth.can.userManager && !props.isSuperuser));
const providerIds = computed(() => (auth.settings?.auth_providers ?? []).map((p: { id: string }) => p.id).filter((id: string) => id !== 'local'));
const base = computed(() => `/api/v1/pentestusers/${props.userId}`);

async function load() {
  const get = (p: string) => api<Row[] | { results: Row[] }>('GET', `${base.value}/${p}/`).then((r) => (Array.isArray(r) ? r : r.results)).catch(() => []);
  [mfa.value, tokens.value, identities.value] = await Promise.all([get('mfa'), get('apitokens'), get('identities')]);
}
async function del(path: string) {
  try {
    await api('DELETE', `${base.value}/${path}/`);
    await load();
  } catch (e) {
    toast.error(e);
  }
}
async function addIdentity() {
  const done = await guarded(() => api('POST', `${base.value}/identities/`, { provider: provider.value, identifier: identifier.value }));
  if (done === undefined) return;
  identifier.value = '';
  await load();
}
onMounted(load);
defineExpose({ load });
</script>
