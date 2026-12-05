<template>
  <div class="page">
    <div class="page-header">
      <h1 class="ax-h1">Notices</h1>
    </div>
    <p class="ax-meta mb-6" style="max-width: 72ch">Send a message to everyone's notifications, for example planned maintenance or a new process. It shows for the days you set.</p>
    <div class="ax-two-col">
      <v-card class="pa-5">
        <h2 class="ax-section-title mb-4">New notice</h2>
        <v-text-field v-model="draft.title" label="Title" class="mb-4" counter="255" maxlength="255" />
        <v-textarea v-model="draft.text" label="Message" rows="3" auto-grow class="mb-4" />
        <v-text-field v-model="draft.link_url" label="Link (optional)" placeholder="https://… or /projects" prepend-inner-icon="mdi-link-variant" class="mb-4" />
        <div class="d-flex flex-wrap mb-4" style="gap: 16px">
          <v-select v-model="audience" :items="AUDIENCES" item-title="label" item-value="value" label="Recipients" style="flex: 2 1 220px" />
          <v-text-field v-model.number="draft.visible_for_days" type="number" min="1" label="Show for" suffix="days" style="flex: 1 1 120px" />
        </div>
        <div class="ax-label mb-2">Preview</div>
        <div class="notice-preview">
          <v-icon icon="mdi-bullhorn-outline" size="20" class="mr-3 mt-1" />
          <div style="min-width: 0">
            <div class="font-weight-medium">{{ draft.title || 'Title' }}</div>
            <div class="ax-meta notice-text">{{ draft.text || 'Message' }}</div>
          </div>
        </div>
        <div class="d-flex mt-5">
          <v-spacer />
          <v-btn color="primary" prepend-icon="mdi-send-outline" :disabled="!draft.title.trim()" :loading="busy" @click="send">Send to {{ audienceLabelFor(audience).toLowerCase() }}</v-btn>
        </div>
      </v-card>

      <section>
        <h2 class="ax-section-title mb-3">Sent</h2>
        <div v-if="!specs.length" class="ax-empty">
          <v-icon icon="mdi-bullhorn-outline" size="36" />
          <div>No notices sent yet.</div>
        </div>
        <div v-else class="notice-list">
          <div v-for="s in specs" :key="s.id" class="notice-item">
            <div style="min-width: 0; flex: 1">
              <div class="font-weight-medium">{{ s.title }}</div>
              <div v-if="s.text" class="ax-meta notice-text">{{ s.text }}</div>
              <div class="d-flex flex-wrap align-center mt-2" style="gap: 8px">
                <v-chip size="small" variant="tonal" prepend-icon="mdi-account-multiple-outline">{{ audienceLabel(s.user_conditions) }}</v-chip>
                <span class="ax-meta" :title="dateTime(s.created)">Sent {{ relative(s.created) }}</span>
              </div>
            </div>
            <confirm-dialog title="Delete notice?" text="It disappears from everyone's notifications." button-text="Delete" :action="() => remove(s.id)">
              <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-delete-outline" size="small" variant="text" :aria-label="`Delete ${s.title}`" /></template>
            </confirm-dialog>
          </div>
        </div>
      </section>
    </div>
  </div>
</template>

<script setup lang="ts">
import { reactive, ref } from 'vue';
import { api } from '@/api/client';
import { useToastStore } from '@/stores/toast';
import { dateTime, relative } from '@/util/format';
import ConfirmDialog from '@/components/ConfirmDialog.vue';

type Spec = { id: string; created: string; title: string; text: string; user_conditions: Record<string, boolean> };
const AUDIENCES = [
  { value: 'all', label: 'Everyone', conditions: {} },
  { value: 'superusers', label: 'Superusers', conditions: { is_superuser: true } },
  { value: 'non-guests', label: 'Everyone except guests', conditions: { is_guest: false } },
  { value: 'designers', label: 'Designers', conditions: { is_designer: true } },
];
const toast = useToastStore();
const specs = ref<Spec[]>([]);
const busy = ref(false);
const audience = ref('all');
const draft = reactive({ title: '', text: '', link_url: '', visible_for_days: 14 as number | null });
const audienceLabelFor = (v: string) => AUDIENCES.find((a) => a.value === v)?.label ?? 'Everyone';
const audienceLabel = (c: Record<string, boolean>) => AUDIENCES.find((a) => JSON.stringify(a.conditions) === JSON.stringify(c))?.label ?? JSON.stringify(c);

async function load() {
  specs.value = await api<Spec[]>('GET', '/api/v1/utils/notifications/custom/').catch(() => []);
}
async function send() {
  busy.value = true;
  try {
    await api('POST', '/api/v1/utils/notifications/custom/', {
      ...draft,
      link_url: draft.link_url || null,
      user_conditions: AUDIENCES.find((a) => a.value === audience.value)?.conditions ?? {},
    });
    toast.success('Notice sent');
    Object.assign(draft, { title: '', text: '', link_url: '' });
    await load();
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
async function remove(id: string) {
  await api('DELETE', `/api/v1/utils/notifications/custom/${id}/`).catch((e) => toast.error(e));
  await load();
}
void load();
</script>

<style scoped>
.notice-preview { display: flex; align-items: flex-start; padding: 12px 14px; border-radius: var(--ax-radius); background: rgba(var(--v-theme-primary), 0.06); border: 1px solid rgba(var(--v-theme-primary), 0.2); }
.notice-text { white-space: pre-wrap; overflow-wrap: anywhere; }
.notice-list { display: flex; flex-direction: column; border: 1px solid var(--ax-line); border-radius: var(--ax-radius); background: rgb(var(--v-theme-surface)); }
.notice-item { display: flex; align-items: flex-start; gap: 12px; padding: 14px 12px 14px 16px; border-bottom: 1px solid var(--ax-line); }
.notice-item:last-child { border-bottom: 0; }
</style>
