<template>
  <div class="page page-narrow">
    <h1 class="ax-h1 mb-4">Security and sign-in</h1>

    <v-card class="pa-4 mb-4">
      <div class="text-subtitle-1 mb-2">Password</div>
      <v-form @submit.prevent="changePassword">
        <v-text-field v-model="newPassword" label="New password" type="password" autocomplete="new-password" class="mb-2" />
        <v-text-field v-model="newPassword2" label="Repeat password" type="password" autocomplete="new-password" class="mb-3" />
        <v-btn type="submit" color="primary" :disabled="!newPassword || newPassword !== newPassword2" :loading="busy">Change password</v-btn>
      </v-form>
    </v-card>

    <v-card class="pa-4 mb-4">
      <div class="d-flex align-center flex-wrap mb-2" style="row-gap: 8px">
        <div class="text-subtitle-1">Multi-factor authentication</div>
        <v-spacer />
        <v-btn v-if="fido2" size="small" variant="outlined" prepend-icon="mdi-usb-flash-drive" class="mr-2" @click="addSecurityKey">Add security key</v-btn>
        <v-btn size="small" variant="outlined" prepend-icon="mdi-cellphone-key" class="mr-2" @click="startTotp">Add authenticator app</v-btn>
        <v-btn size="small" variant="outlined" prepend-icon="mdi-shield-refresh" :disabled="mfa.some((m) => m.method_type === 'backup')" @click="startBackup">Backup codes</v-btn>
      </div>
      <v-table v-if="mfa.length" density="compact">
        <tbody>
          <tr v-for="m in mfa" :key="m.id">
            <td><v-icon :icon="m.method_type === 'totp' ? 'mdi-cellphone-key' : m.method_type === 'backup' ? 'mdi-shield-refresh' : 'mdi-usb-flash-drive'" size="18" class="mr-2" />{{ m.name }}</td>
            <td class="muted">{{ m.method_type }}<v-chip v-if="m.is_primary" size="x-small" class="ml-2">primary</v-chip></td>
            <td class="text-right">
              <v-btn v-if="!m.is_primary" size="small" variant="text" @click="setPrimary(m)">Make primary</v-btn>
              <confirm-dialog title="Remove second factor?" :text="`You can no longer sign in with “${m.name}”.`" button-text="Remove" :action="() => deleteMfa(m)">
                <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" icon="mdi-delete" title="Remove" aria-label="Remove" /></template>
              </confirm-dialog>
            </td>
          </tr>
        </tbody>
      </v-table>
      <div v-else class="muted text-body-2">No second factor configured.</div>
    </v-card>

    <v-card v-if="identities.length" class="pa-4 mb-4">
      <div class="text-subtitle-1 mb-2">Single sign-on identities</div>
      <v-table density="compact">
        <tbody>
          <tr v-for="i in identities" :key="i.id"><td>{{ i.provider }}</td><td class="muted">{{ i.identifier }}</td></tr>
        </tbody>
      </v-table>
      <div class="muted text-caption mt-2">Administrators manage these links.</div>
    </v-card>

    <v-dialog v-model="totpDialog" max-width="420">
      <v-card>
        <v-card-title>Authenticator app</v-card-title>
        <v-card-text>
          <div class="text-center mb-3"><img v-if="totp?.qrcode" :src="totp.qrcode" alt="QR code" style="max-width: 220px" /></div>
          <div class="mono text-caption text-center mb-3" style="word-break: break-all">{{ totp?.s }}</div>
          <v-text-field v-model="totpCode" label="Code from the app" inputmode="numeric" autofocus />
        </v-card-text>
        <v-card-actions><v-spacer /><v-btn variant="text" @click="totpDialog = false">Cancel</v-btn><v-btn color="primary" :loading="busy" @click="finishTotp">Activate</v-btn></v-card-actions>
      </v-card>
    </v-dialog>

    <v-dialog v-model="backupDialog" max-width="420">
      <v-card>
        <v-card-title>Backup codes</v-card-title>
        <v-card-text>
          <p class="mb-2">Store these codes safely. Each one can be used once.</p>
          <pre class="mono pa-3 rounded border">{{ backupCodes.join('\n') }}</pre>
        </v-card-text>
        <v-card-actions><v-spacer /><v-btn color="primary" :loading="busy" @click="finishBackup">Saved, activate</v-btn></v-card-actions>
      </v-card>
    </v-dialog>

    <v-card class="pa-4">
      <div class="d-flex align-center flex-wrap mb-2" style="row-gap: 8px">
        <div class="text-subtitle-1">API tokens</div>
        <v-spacer />
        <v-btn size="small" variant="outlined" prepend-icon="mdi-plus" @click="tokenDialog = true">New token</v-btn>
      </div>
      <v-table v-if="tokens.length" density="compact">
        <thead><tr><th>Name</th><th>Expires</th><th>Last used</th><th></th></tr></thead>
        <tbody>
          <tr v-for="t in tokens" :key="t.id">
            <td>{{ t.name }}</td>
            <td class="muted">{{ t.expire_date || 'never' }}</td>
            <td class="muted">{{ relative(t.last_used) || 'never' }}</td>
            <td class="text-right">
              <confirm-dialog title="Revoke token?" :text="`Programs that use “${t.name}” can no longer sign in.`" button-text="Revoke" :action="() => deleteToken(t)">
                <template #activator="{ props: p }"><v-btn v-bind="p" size="small" variant="text" icon="mdi-delete" title="Revoke" aria-label="Revoke" /></template>
              </confirm-dialog>
            </td>
          </tr>
        </tbody>
      </v-table>
      <div v-else class="muted text-body-2">No tokens.</div>
    </v-card>

    <v-dialog v-model="tokenDialog" max-width="440">
      <v-card>
        <v-card-title>New API token</v-card-title>
        <v-card-text>
          <template v-if="!createdToken">
            <v-text-field v-model="tokenName" label="Name" autofocus class="mb-2" />
            <v-text-field v-model="tokenExpire" label="Expires (optional)" type="date" />
          </template>
          <template v-else>
            <p class="mb-2">Copy the token now. It is shown only once.</p>
            <v-text-field :model-value="createdToken" readonly class="mono" append-inner-icon="mdi-content-copy" @click:append-inner="copy(createdToken)" />
          </template>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="tokenDialog = false">{{ createdToken ? 'Done' : 'Cancel' }}</v-btn>
          <v-btn v-if="!createdToken" color="primary" :disabled="!tokenName" :loading="busy" @click="createToken">Create</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { onMounted, ref, watch } from 'vue';
import { api } from '@/api/client';
import { createCredential, webauthnSupported } from '@/util/webauthn';
import type { ApiToken, MfaMethod } from '@/api/types';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { useCopy } from '@/composables/copy';
import { useReauth } from '@/composables/reauth';
import { useToastStore } from '@/stores/toast';
import { relative } from '@/util/format';

const toast = useToastStore();
const busy = ref(false);
const newPassword = ref('');
const newPassword2 = ref('');
const mfa = ref<MfaMethod[]>([]);
const tokens = ref<ApiToken[]>([]);
const totpDialog = ref(false);
const totp = ref<{ s: string; qrcode: string } | null>(null);
const totpCode = ref('');
const backupDialog = ref(false);
const backupCodes = ref<string[]>([]);
const tokenDialog = ref(false);
const tokenName = ref('');
const tokenExpire = ref('');
const createdToken = ref('');

/** Sensitive endpoints require a recent login; redirect to re-auth and come back. */
const guarded = useReauth();
const fido2 = webauthnSupported();
const identities = ref<{ id: string; provider: string; identifier: string }[]>([]);

async function addSecurityKey() {
  const options = await guarded(() => api('POST', '/api/v1/pentestusers/self/mfa/register/fido2/begin/', {}));
  if (!options) return;
  try {
    const cred = await createCredential(options);
    const name = window.prompt('Name for this security key', 'Security key') || 'Security key';
    await api('POST', '/api/v1/pentestusers/self/mfa/register/fido2/complete/', { ...cred, name });
    toast.success('Security key added');
    await load();
  } catch (e) {
    toast.error(e);
  }
}

async function load() {
  api<typeof identities.value>('GET', '/api/v1/pentestusers/self/identities/').then((r) => (identities.value = r)).catch(() => {});
  // Both lists are sensitive operations: without a recent login the server answers reauth-required.
  const res = await guarded(() => Promise.all([api<MfaMethod[]>('GET', '/api/v1/pentestusers/self/mfa/'), api<{ results: ApiToken[] } | ApiToken[]>('GET', '/api/v1/pentestusers/self/apitokens/')]));
  if (!res) return;
  mfa.value = res[0];
  tokens.value = Array.isArray(res[1]) ? res[1] : res[1].results;
}
onMounted(load);

async function changePassword() {
  if (busy.value) return;
  busy.value = true;
  const ok = await guarded(() => api('POST', '/api/v1/pentestusers/self/change-password/', { password: newPassword.value }));
  busy.value = false;
  if (ok !== undefined) {
    toast.success('Password changed');
    newPassword.value = newPassword2.value = '';
  }
}
async function startTotp() {
  const res = await guarded(() => api<{ s: string; qrcode: string }>('POST', '/api/v1/pentestusers/self/mfa/register/totp/begin/', {}));
  if (res) {
    totp.value = res;
    totpCode.value = '';
    totpDialog.value = true;
  }
}
async function finishTotp() {
  if (busy.value) return;
  busy.value = true;
  const res = await guarded(() => api('POST', '/api/v1/pentestusers/self/mfa/register/totp/complete/', { code: totpCode.value, name: 'Authenticator app' }));
  busy.value = false;
  if (res !== undefined) {
    totpDialog.value = false;
    await load();
  }
}
async function startBackup() {
  const res = await guarded(() => api<{ backup_codes: string[] }>('POST', '/api/v1/pentestusers/self/mfa/register/backup/begin/', {}));
  if (res) {
    backupCodes.value = res.backup_codes;
    backupDialog.value = true;
  }
}
async function finishBackup() {
  busy.value = true;
  const res = await guarded(() => api('POST', '/api/v1/pentestusers/self/mfa/register/backup/complete/', { name: 'Backup codes' }));
  busy.value = false;
  if (res !== undefined) {
    backupDialog.value = false;
    await load();
  }
}
async function setPrimary(m: MfaMethod) {
  if (await guarded(() => api('PATCH', `/api/v1/pentestusers/self/mfa/${m.id}/`, { is_primary: true }))) await load();
}
async function deleteMfa(m: MfaMethod) {
  const r = await guarded(() => api('DELETE', `/api/v1/pentestusers/self/mfa/${m.id}/`));
  if (r !== undefined) await load();
}
async function createToken() {
  if (busy.value) return;
  busy.value = true;
  const res = await guarded(() => api<ApiToken>('POST', '/api/v1/pentestusers/self/apitokens/', { name: tokenName.value, expire_date: tokenExpire.value || null }));
  busy.value = false;
  if (res) {
    createdToken.value = res.token || '';
    await load();
  }
}
const copy = useCopy('token');
// However it was closed: a token is shown once.
watch(tokenDialog, () => ([createdToken.value, tokenName.value, tokenExpire.value] = ['', '', '']));
async function deleteToken(t: ApiToken) {
  const r = await guarded(() => api('DELETE', `/api/v1/pentestusers/self/apitokens/${t.id}/`));
  if (r !== undefined) await load();
}
</script>
