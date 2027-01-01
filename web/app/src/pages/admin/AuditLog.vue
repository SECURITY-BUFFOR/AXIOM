<template>
  <div class="page">
    <div class="page-header">
      <h1 class="ax-h1">Audit log</h1>
      <v-spacer />
      <v-select
        v-model="filter"
        :items="filterItems"
        label="Show"
        clearable
        density="compact"
        hide-details
        class="audit-filter"
        placeholder="All events"
        persistent-placeholder
      />
      <v-btn icon="mdi-refresh" variant="text" :loading="loading" aria-label="Refresh" @click="load(true)" />
    </div>
    <p class="ax-meta mb-6" style="max-width: 72ch">
      Security-relevant actions on this instance: sign-ins, account and permission changes, projects and their members, designs, templates, imports and exports, backups and settings.
    </p>
    <v-table class="ax-table">
      <thead>
        <tr><th>Time</th><th>Event</th><th>By</th><th>Concerning</th><th>Details</th></tr>
      </thead>
      <tbody>
        <tr v-for="e in entries" :key="e.id">
          <td class="text-no-wrap" :title="dateTime(e.created)">{{ relative(e.created) }}</td>
          <td>
            <div class="d-flex align-center" style="gap: 8px">
              <v-icon :icon="auditArea(e.type)?.icon ?? 'mdi-information-outline'" size="18" :class="`audit-tone--${auditTone(e.type)}`" />
              <div>
                <div class="font-weight-medium" :class="`audit-tone--${auditTone(e.type)}`">{{ auditLabel(e.type) }}</div>
                <div class="ax-meta mono">{{ e.type }}</div>
              </div>
            </div>
          </td>
          <td>
            <router-link v-if="e.actor" :to="{ name: 'user', params: { userId: e.actor.id } }">{{ e.actor.name || e.actor.username }}</router-link>
            <span v-else-if="e.actor_name" title="The account no longer exists">{{ e.actor_name }}</span>
            <span v-else class="ax-meta">{{ e.type.startsWith('auth.sign_in') ? 'Anonymous' : 'System' }}</span>
          </td>
          <td>
            <template v-if="e.subject">
              <router-link v-if="subjectLink(e)" :to="subjectLink(e)!">{{ e.subject.name || e.subject.id }}</router-link>
              <span v-else>{{ e.subject.name || e.subject.id }}</span>
              <div class="ax-meta">{{ SUBJECT_TYPES[e.subject.type] ?? e.subject.type }}</div>
            </template>
            <span v-else class="ax-meta">—</span>
          </td>
          <td class="audit-details">
            <div v-for="[k, v] in details(e.data)" :key="k"><span class="ax-meta">{{ k }}:</span> {{ v }}</div>
          </td>
        </tr>
      </tbody>
    </v-table>
    <div v-if="!entries.length && !loading" class="ax-empty">{{ filter ? 'No matching events.' : 'No events recorded yet.' }}</div>
    <div class="text-center pa-3">
      <v-btn v-if="next" variant="text" :loading="loading" @click="load(false)">Load more</v-btn>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router';
import { api } from '@/api/client';
import type { UserShort } from '@/api/types';
import { useToastStore } from '@/stores/toast';
import { AUDIT_AREAS, auditArea, auditLabel, auditTone } from '@/util/auditEvents';
import { dateTime, relative } from '@/util/format';

type Subject = { type: string; id: string; name: string | null };
type Entry = {
  id: string;
  created: string;
  type: string;
  actor: UserShort | null;
  actor_name: string | null;
  subject: Subject | null;
  data: Record<string, unknown> | null;
};

const SUBJECT_TYPES: Record<string, string> = { user: 'User', project: 'Project', group: 'Group', design: 'Design', template: 'Template', share: 'Share link', notice: 'Notice' };
const DETAIL_LABELS: Record<string, string> = {
  username: 'Username',
  client: 'Client',
  step: 'Step',
  method: 'Method',
  provider: 'Provider',
  settings: 'Settings',
  plugin: 'Plugin',
  ids: 'Objects',
  count: 'Count',
  export_all: 'With notes and files',
  scope: 'Scope',
  is_superuser: 'Superuser',
  is_active: 'Active',
  member: 'Member',
  members: 'Members changed',
  project: 'Project',
  design: 'Design',
  copy_of: 'Copy of',
  from_finding: 'From finding',
  archive: 'Archive',
  threshold: 'Keys needed',
  key_holders: 'Key holders',
  api_token: 'Token',
  mfa_method: 'Method',
  public_key: 'Key',
  identity: 'Identity',
  name: 'Name',
  rows: 'Rows',
  files: 'Files',
  created: 'Backup from',
  command_line: 'Command line',
  automatic: 'Automatic',
  days_after_finish: 'Days after finish',
  applies_after_restart: 'Applies after restart',
  note: 'Note',
  notebook: 'Notebook',
  personal_notes_of: 'Personal notes of',
  expire_date: 'Expires',
  password_protected: 'Password',
  writable: 'Editable',
  changed: 'Changed',
  failed_passwords: 'Wrong passwords',
  reason: 'Reason',
  email: 'Email',
  enabled: 'Enabled',
  is_primary: 'Primary',
  can_login_local: 'Sign-in with a password',
  must_change_password: 'Must change the password',
};

const route = useRoute();
const router = useRouter();
const toast = useToastStore();
const entries = ref<Entry[]>([]);
const next = ref<string | null>(null);
const loading = ref(false);
const filter = ref<string | null>(typeof route.query.type === 'string' && route.query.type ? route.query.type : null);

// Grouped by area; an area entry shows every event of that area.
const filterItems = computed(() =>
  AUDIT_AREAS.flatMap((area) => [
    { type: 'subheader', title: area.label },
    { title: `Any ${area.label.toLowerCase()} event`, value: area.id },
    ...Object.entries(area.events).map(([value, title]) => ({ title, value })),
  ]),
);

function subjectLink(e: Entry): RouteLocationRaw | null {
  const s = e.subject;
  if (!s || e.type.endsWith('.deleted')) return null;
  switch (s.type) {
    case 'user':
      return { name: 'user', params: { userId: s.id } };
    case 'project':
      return { name: 'project', params: { projectId: s.id } };
    case 'design':
      return { name: 'design', params: { designId: s.id } };
    case 'template':
      return { name: 'template', params: { templateId: s.id } };
    case 'group':
      return { name: 'groups' };
    default:
      return null;
  }
}

function plain(v: unknown): string {
  if (v === null || v === undefined || v === '') return '—';
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  if (Array.isArray(v)) return v.length > 3 ? `${v.length} items` : v.map(plain).join(', ') || '—';
  if (typeof v === 'object') {
    const o = v as Record<string, unknown>;
    const name = o.username ?? o.name ?? o.title ?? o.provider;
    if (typeof name === 'string' && name) return name;
    return Object.entries(o)
      .map(([k, x]) => `${k}: ${plain(x)}`)
      .join(', ');
  }
  return String(v);
}

function details(d: Record<string, unknown> | null): [string, string][] {
  if (!d) return [];
  const label = (k: string) => DETAIL_LABELS[k] ?? k.replace(/_/g, ' ');
  const { old, new: now, ...rest } = d as { old?: Record<string, unknown>; new?: Record<string, unknown> };
  const lines = (values: object): [string, string][] => Object.entries(values).map(([k, v]) => [label(k), plain(v)]);
  if (!old || !now) return lines(d);
  delete (rest as Record<string, unknown>).changed;
  return [...lines(rest), ...Object.keys(now).map((k): [string, string] => [label(k), `${plain(old[k])} → ${plain(now[k])}`])];
}

let asked = 0;
async function load(reset: boolean) {
  const mine = ++asked;
  loading.value = true;
  try {
    const url = reset || !next.value ? `/api/v1/utils/auditlog/${filter.value ? `?type=${encodeURIComponent(filter.value)}` : ''}` : next.value.replace(/^https?:\/\/[^/]+/, '');
    const res = await api<{ next: string | null; results: Entry[] }>('GET', url);
    // Something else was chosen meanwhile.
    if (mine !== asked) return;
    entries.value = reset ? res.results : [...entries.value, ...res.results];
    next.value = res.next;
  } catch (e) {
    if (mine === asked) toast.error(e);
  } finally {
    if (mine === asked) loading.value = false;
  }
}

watch(
  filter,
  (value) => {
    void router.replace({ query: { ...route.query, type: value || undefined } });
    void load(true);
  },
  { immediate: true },
);
</script>

<style scoped>
.audit-filter { max-width: 300px; }
.audit-details { font-size: 12px; max-width: 420px; overflow-wrap: anywhere; }
.audit-tone--error { color: rgb(var(--v-theme-error)); }
.audit-tone--warning { color: rgb(var(--v-theme-warning)); }
</style>
