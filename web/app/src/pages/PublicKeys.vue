<template>
  <div class="page page-narrow">
    <div class="d-flex align-center mb-2">
      <h1 class="ax-h1">Archiving keys</h1>
      <v-spacer />
      <v-btn color="primary" prepend-icon="mdi-key-plus" @click="openRegister">Add key</v-btn>
    </div>
    <p class="text-body-2 muted mb-4">
      Archived projects are encrypted so that several people must work together to restore them. Your share of an archive
      key is encrypted to your OpenPGP public keys; to restore you decrypt it offline with your private key. The server never
      sees private keys.
    </p>
    <v-card v-for="k in keys" :key="k.id" variant="outlined" class="mb-2">
      <v-card-text class="d-flex align-center" style="gap: 12px">
        <v-icon icon="mdi-key-variant" />
        <div class="flex-grow-1">
          <div class="font-weight-medium">{{ k.name }}</div>
          <div class="text-caption mono">{{ k.public_key_info.fingerprint }}</div>
          <div class="text-caption muted">{{ (k.public_key_info.uids || []).join(', ') }} · {{ k.public_key_info.algorithm }}</div>
        </div>
        <v-switch :model-value="k.enabled" label="Enabled" hide-details density="compact" color="primary" @update:model-value="toggle(k, !!$event)" />
        <confirm-dialog title="Delete key?" :text="`Projects that are archived from now on are no longer encrypted for “${k.name}”.`" button-text="Delete" :action="() => remove(k)">
          <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-delete" variant="text" size="small" title="Delete" aria-label="Delete" /></template>
        </confirm-dialog>
      </v-card-text>
    </v-card>
    <div v-if="failed" class="text-error text-body-2" role="alert">Your keys could not be loaded. Load the page again.</div>
    <div v-else-if="!keys.length" class="text-caption muted">No keys yet. Without a key you cannot hold a share of archived projects.</div>

    <v-dialog v-model="dialog" max-width="680" scrollable>
      <v-card :title="step === 1 ? 'Add OpenPGP public key' : 'Prove you hold the private key'">
        <v-card-text>
          <template v-if="step === 1">
            <v-text-field v-model="name" label="Name" placeholder="Laptop key" />
            <v-textarea v-model="publicKey" label="Public key (ASCII armored)" rows="8" class="mono" placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----" />
            <div class="text-caption muted">Export it with <code>gpg --armor --export you@example.com</code>.</div>
          </template>
          <template v-else>
            <p class="text-body-2 mb-2">Decrypt this message with your private key and paste the result below:</p>
            <pre class="pgp-block mb-1">{{ challenge }}</pre>
            <div class="text-caption muted mb-3">e.g. save it as <code>challenge.asc</code> and run <code>gpg --decrypt challenge.asc</code></div>
            <v-btn size="small" variant="outlined" prepend-icon="mdi-content-copy" class="mb-3" @click="copy(challenge)">Copy message</v-btn>
            <v-text-field v-model="verification" label="Decrypted text" class="mono" />
          </template>
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="dialog = false">Cancel</v-btn>
          <v-btn v-if="step === 1" color="primary" :loading="busy" :disabled="!name || !publicKey" @click="begin">Continue</v-btn>
          <v-btn v-else color="primary" :loading="busy" :disabled="!verification" @click="complete">Add key</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { ref } from 'vue';
import { api } from '@/api/client';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { useCopy } from '@/composables/copy';
import { useReauth } from '@/composables/reauth';
import { useToastStore } from '@/stores/toast';

type Key = { id: string; name: string; enabled: boolean; public_key_info: { fingerprint?: string; uids?: string[]; algorithm?: string } };
const toast = useToastStore();
const guarded = useReauth();
const copy = useCopy('message');
const failed = ref(false);
const keys = ref<Key[]>([]);
const dialog = ref(false);
const step = ref(1);
const name = ref('');
const publicKey = ref('');
const challenge = ref('');
const verification = ref('');
const busy = ref(false);
const base = '/api/v1/pentestusers/self/publickeys';

async function load() {
  try {
    keys.value = await api<Key[]>('GET', `${base}/`);
    failed.value = false;
  } catch {
    failed.value = true;
  }
}
function openRegister() {
  step.value = 1;
  name.value = '';
  publicKey.value = '';
  verification.value = '';
  dialog.value = true;
}
async function begin() {
  busy.value = true;
  const res = await guarded(() => api<{ verification: string }>('POST', `${base}/register/begin/`, { name: name.value, public_key: publicKey.value }));
  busy.value = false;
  if (!res) return;
  challenge.value = res.verification;
  step.value = 2;
}
async function complete() {
  busy.value = true;
  const res = await guarded(() => api('POST', `${base}/register/complete/`, { verification: verification.value }));
  busy.value = false;
  if (res === undefined) return;
  dialog.value = false;
  toast.success('Key added');
  await load();
}
async function toggle(k: Key, enabled: boolean) {
  if ((await guarded(() => api('PATCH', `${base}/${k.id}/`, { enabled }))) !== undefined) k.enabled = enabled;
}
async function remove(k: Key) {
  if ((await guarded(() => api('DELETE', `${base}/${k.id}/`))) !== undefined) await load();
}
void load();
</script>

<style scoped>
.pgp-block { font-family: ui-monospace, monospace; font-size: 11px; background: rgba(var(--v-theme-on-surface), 0.06); padding: 8px; max-height: 220px; overflow: auto; white-space: pre; }
</style>
