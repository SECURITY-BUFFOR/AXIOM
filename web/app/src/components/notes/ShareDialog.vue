<template>
  <v-dialog :model-value="modelValue" max-width="640" scrollable @update:model-value="emit('update:modelValue', $event)">
    <v-card :title="`Share “${title || 'Untitled'}”`">
      <v-card-text>
        <p class="text-body-2 muted mb-3">
          Anyone with the link can read this note and its sub-notes. Files referenced later are only served after you approve them.
        </p>
        <div v-if="loading" class="text-center pa-4"><v-progress-circular indeterminate /></div>
        <v-card v-for="s in shares" :key="s.id" variant="outlined" class="mb-3" :class="{ 'share-inactive': !s.is_active }">
          <v-card-text class="pb-2">
            <div class="d-flex align-center mb-2" style="gap: 8px">
              <v-chip size="small" :color="s.is_active ? 'success' : undefined" variant="tonal">
                {{ s.is_revoked ? 'Revoked' : s.is_active ? 'Active' : 'Expired' }}
              </v-chip>
              <v-chip size="small" variant="tonal">{{ s.permissions_write ? 'Can edit' : 'Read-only' }}</v-chip>
              <v-chip v-if="s.password" size="small" variant="tonal" prepend-icon="mdi-lock">Password</v-chip>
              <v-spacer />
              <span class="text-caption muted">until {{ s.expire_date }}</span>
            </div>
            <v-text-field :model-value="linkFor(s)" readonly density="compact" hide-details variant="outlined" class="mb-2">
              <template #append-inner>
                <v-btn icon="mdi-content-copy" size="small" variant="text" title="Copy link" aria-label="Copy link" @click="copy(linkFor(s))" />
              </template>
            </v-text-field>
            <div v-if="s.password" class="text-caption mb-1">Password: <code>{{ s.password }}</code></div>
            <div v-if="s.comment" class="text-caption muted mb-1">{{ s.comment }}</div>
            <v-alert v-if="s.pending_files.length" type="warning" density="compact" variant="tonal" class="mt-2">
              <div class="mb-1">These files were referenced after sharing and are not visible through the link yet:</div>
              <div v-for="f in s.pending_files" :key="f.id" class="text-caption">• {{ f.name }}</div>
              <v-btn size="small" class="mt-2" color="warning" variant="flat" :disabled="readonly" @click="approve(s)">Approve files</v-btn>
            </v-alert>
          </v-card-text>
          <!-- A link of a finished project can still be closed. -->
          <v-card-actions v-if="!readonly || !s.is_revoked">
            <v-btn size="small" variant="text" @click="update(s, { is_revoked: !s.is_revoked })">{{ s.is_revoked ? 'Reactivate' : 'Revoke' }}</v-btn>
            <v-btn v-if="!readonly && !s.is_revoked" size="small" variant="text" @click="update(s, { expire_date: addDays(14, s.expire_date) })">Extend 14 days</v-btn>
          </v-card-actions>
        </v-card>

        <template v-if="!readonly">
          <div class="ax-h3 mt-2 mb-2">New link</div>
          <div class="d-flex flex-wrap" style="gap: 12px">
            <v-text-field v-model="form.expire_date" type="date" label="Expires" density="compact" style="max-width: 180px" />
            <v-text-field v-model="form.password" label="Password" density="compact" :hint="passwordRequired ? 'Required by the configuration' : 'Optional'" persistent-hint style="max-width: 220px" />
            <v-switch v-model="form.permissions_write" label="Allow editing" density="compact" color="primary" :disabled="readonlyRequired" hide-details />
          </div>
          <v-text-field v-model="form.comment" label="Comment (only visible to you)" density="compact" class="mt-2" />
        </template>
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="emit('update:modelValue', false)">Close</v-btn>
        <v-btn v-if="!readonly" color="primary" :loading="busy" :disabled="passwordRequired && !form.password" @click="create">Create link</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue';
import { api } from '@/api/client';
import type { ShareInfo } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { useCopy } from '@/composables/copy';

const props = defineProps<{ modelValue: boolean; noteApi: string; title?: string; readonly?: boolean }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: boolean): void }>();
const toast = useToastStore();
const auth = useAuthStore();
const copy = useCopy('link');
const shares = ref<ShareInfo[]>([]);
const loading = ref(false);
const busy = ref(false);
const isoDate = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
/** `n` days after today, or after `from` when that is later. */
function addDays(n: number, from?: string) {
  const today = isoDate(new Date());
  const [y, m, d] = (from && from > today ? from : today).split('-').map(Number);
  return isoDate(new Date(y, m - 1, d + n));
}
const form = reactive({ expire_date: addDays(14), password: '', permissions_write: false, comment: '' });
const passwordRequired = computed(() => !!auth.settings?.permissions?.sharing_password_required);
const readonlyRequired = computed(() => !!auth.settings?.permissions?.sharing_readonly_required);
const linkFor = (s: ShareInfo) => `${location.origin}/shared/${s.id}`;

async function load() {
  loading.value = true;
  try {
    shares.value = await api<ShareInfo[]>('GET', `${props.noteApi}/shareinfos/`);
  } catch (e) {
    toast.error(e);
  } finally {
    loading.value = false;
  }
}
watch(() => [props.modelValue, props.noteApi], () => props.modelValue && void load(), { immediate: true });

async function create() {
  if (busy.value) return;
  busy.value = true;
  try {
    const s = await api<ShareInfo>('POST', `${props.noteApi}/shareinfos/`, {
      expire_date: form.expire_date,
      password: form.password || null,
      permissions_write: form.permissions_write,
      comment: form.comment || null,
    });
    shares.value.push(s);
    form.password = '';
    form.comment = '';
    await copy(linkFor(s));
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
async function update(s: ShareInfo, patch: Partial<ShareInfo>) {
  try {
    const res = await api<ShareInfo>('PATCH', `${props.noteApi}/shareinfos/${s.id}/`, patch);
    shares.value = shares.value.map((x) => (x.id === s.id ? res : x));
  } catch (e) {
    toast.error(e);
  }
}
async function approve(s: ShareInfo) {
  try {
    const res = await api<ShareInfo>('POST', `${props.noteApi}/shareinfos/${s.id}/approve-pending-files/`, { file_ids: s.pending_file_ids });
    shares.value = shares.value.map((x) => (x.id === s.id ? res : x));
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.share-inactive { opacity: 0.6; }
</style>
