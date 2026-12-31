<template>
  <div class="page">
    <div class="d-flex align-center mb-4" style="gap: 12px">
      <h1 class="ax-h1">Archived projects</h1>
      <v-btn-toggle :model-value="2" density="compact" variant="outlined" mandatory>
        <v-btn size="small" :to="{ name: 'projects' }">Active</v-btn>
        <v-btn size="small" :to="{ name: 'projects-finished' }">Finished</v-btn>
        <v-btn size="small" :to="{ name: 'projects-archived' }">Archived</v-btn>
      </v-btn-toggle>
      <v-spacer />
      <v-text-field v-model="search" density="compact" hide-details placeholder="Search" prepend-inner-icon="mdi-magnify" style="max-width: 260px" @update:model-value="debouncedReload" />
    </div>
    <v-card v-for="a in archives" :key="a.id" variant="outlined" class="mb-3">
      <v-card-text>
        <div class="d-flex align-center" style="gap: 8px">
          <v-icon icon="mdi-archive-lock" />
          <span class="font-weight-medium">{{ a.name }}</span>
          <v-chip v-for="t in a.tags" :key="t" size="x-small">{{ t }}</v-chip>
          <v-spacer />
          <span class="text-caption muted">archived {{ new Date(a.created).toLocaleDateString() }}<template v-if="a.delete_date"> · deleted on {{ a.delete_date }}</template></span>
        </div>
        <div class="mt-2 text-body-2">
          {{ released(a) }} of {{ a.threshold }} required key shares released:
          <v-chip v-for="k in a.key_parts" :key="k.id" size="small" class="ml-1" variant="tonal" :color="k.is_decrypted ? 'success' : undefined" :prepend-icon="k.is_decrypted ? 'mdi-lock-open-variant' : 'mdi-lock'">
            {{ k.user?.username ?? 'deleted user' }}
          </v-chip>
        </div>
        <div v-if="a.reencrypt_key_parts_after_inactivity_date" class="text-caption muted mt-1">
          Released shares are forgotten if the restore is not completed by {{ new Date(a.reencrypt_key_parts_after_inactivity_date).toLocaleString() }}.
        </div>
        <div v-if="ownPart(a) && !ownPart(a)!.is_decrypted" class="mt-3">
          <v-btn size="small" color="primary" prepend-icon="mdi-key" @click="startRelease(a)">Release my key share</v-btn>
        </div>
      </v-card-text>
    </v-card>
    <div v-if="!loading && !archives.length" class="text-caption muted">
      <template v-if="failed">The archived projects could not be loaded. <v-btn variant="text" size="small" @click="reload">Try again</v-btn></template>
      <template v-else>{{ search ? `Nothing matches “${search}”.` : 'No archived projects you hold a key share for.' }}</template>
    </div>
    <div v-if="next" class="text-center mt-4">
      <v-btn variant="outlined" :loading="loadingMore" @click="loadMore">Load more</v-btn>
    </div>

    <v-dialog v-model="dialog" max-width="720" scrollable>
      <v-card title="Release your key share">
        <v-card-text>
          <p class="text-body-2 mb-2">Decrypt this message with your private key (<code>gpg --decrypt</code>) and paste the result:</p>
          <div v-for="m in messages" :key="m.id" class="mb-3">
            <div class="text-caption mb-1">For key “{{ m.public_key.name }}”</div>
            <pre class="pgp-block">{{ m.encrypted_data }}</pre>
            <v-btn size="x-small" variant="outlined" class="mt-1" prepend-icon="mdi-content-copy" @click="copy(m.encrypted_data)">Copy</v-btn>
          </div>
          <v-textarea v-model="decrypted" label="Decrypted text" rows="3" class="mono" />
        </v-card-text>
        <v-card-actions>
          <v-spacer />
          <v-btn variant="text" @click="dialog = false">Cancel</v-btn>
          <v-btn color="primary" :loading="busy" :disabled="!decrypted.trim()" @click="submit">Release</v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<script setup lang="ts">
import { ref } from 'vue';
import { useRouter } from 'vue-router';
import { debounce } from 'lodash-es';
import { api } from '@/api/client';
import type { UserShort } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useCopy } from '@/composables/copy';
import { usePages } from '@/composables/pages';

type Part = { id: string; user: UserShort | null; is_decrypted: boolean };
type Archive = { id: string; created: string; name: string; tags: string[]; threshold: number; delete_date: string | null; key_parts: Part[]; reencrypt_key_parts_after_inactivity_date: string | null };
type Encrypted = { id: string; public_key: { name: string }; encrypted_data: string };
const auth = useAuthStore();
const router = useRouter();
const toast = useToastStore();
const search = ref<string | null>('');
const { items: archives, next, loading, loadingMore, failed, reload, loadMore } = usePages<Archive>(() => '/api/v1/archivedprojects/', () => ({ search: search.value || undefined }));
const debouncedReload = debounce(reload, 300);
const dialog = ref(false);
const messages = ref<Encrypted[]>([]);
const decrypted = ref('');
const busy = ref(false);
const copy = useCopy('message');
const current = ref<{ archive: string; part: string } | null>(null);

const released = (a: Archive) => a.key_parts.filter((k) => k.is_decrypted).length;
const ownPart = (a: Archive) => a.key_parts.find((k) => k.user?.id === auth.user?.id);

async function startRelease(a: Archive) {
  const part = ownPart(a)!;
  try {
    messages.value = await api<Encrypted[]>('GET', `/api/v1/archivedprojects/${a.id}/keyparts/${part.id}/public-key-encrypted-data/`);
    current.value = { archive: a.id, part: part.id };
    decrypted.value = '';
    dialog.value = true;
  } catch (e) {
    toast.error(e);
  }
}
async function submit() {
  if (!current.value || busy.value) return;
  busy.value = true;
  try {
    const res = await api<{ status: string; project_id: string | null }>('POST', `/api/v1/archivedprojects/${current.value.archive}/keyparts/${current.value.part}/decrypt/`, { data: decrypted.value });
    dialog.value = false;
    if (res.status === 'project-restored' && res.project_id) {
      toast.success('Project restored');
      await router.push({ name: 'project', params: { projectId: res.project_id } });
    } else {
      toast.success('Key share released; waiting for the other key holders');
      await reload();
    }
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
void reload();
</script>

<style scoped>
.pgp-block { font-family: ui-monospace, monospace; font-size: 11px; background: rgba(var(--v-theme-on-surface), 0.06); padding: 8px; max-height: 180px; overflow: auto; white-space: pre; }
</style>
