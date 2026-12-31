<template>
  <div class="page">
    <div class="page-header">
      <h1 class="ax-h1">Background tasks</h1>
      <v-spacer />
      <span class="ax-meta">Updated {{ updatedLabel }}</span>
      <v-btn icon="mdi-refresh" variant="text" :loading="loading" aria-label="Refresh" @click="load()" />
    </div>
    <p class="ax-meta mb-6" style="max-width: 72ch">
      Maintenance that runs on a schedule: expired sessions, history thinning, the search index, unreferenced files, a check for a new version and more. Run one now to apply a change immediately.
    </p>
    <v-table class="ax-table">
      <thead>
        <tr><th>Task</th><th>Runs every</th><th>Status</th><th>Last success</th><th class="text-right">Run</th></tr>
      </thead>
      <tbody>
        <tr v-for="t in tasks" :key="t.id">
          <td>
            <div class="font-weight-medium">{{ label(t.id) }}</div>
            <div class="ax-meta mono">{{ t.id }}</div>
          </td>
          <td class="text-no-wrap">{{ every(t.interval_seconds) }}</td>
          <td>
            <span class="d-inline-flex align-center" style="gap: 8px">
              <span class="status-dot" :class="`status-dot--${t.status}`" />
              {{ STATUS[t.status] ?? t.status }}
            </span>
            <div v-if="t.status === 'failed' && t.last_error" class="task-error">{{ t.last_error }}</div>
          </td>
          <td class="text-no-wrap" :title="dateTime(t.last_success)">{{ t.last_success ? relative(t.last_success) : 'Never' }}</td>
          <td class="text-right">
            <v-btn size="small" variant="outlined" prepend-icon="mdi-play" :loading="running === t.id" @click="run(t.id)">Run now</v-btn>
          </td>
        </tr>
      </tbody>
    </v-table>
    <div v-if="!loading && !tasks.length" class="ax-empty">No tasks reported. Is the worker running?</div>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue';
import { api } from '@/api/client';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { dateTime, relative } from '@/util/format';

type Task = { id: string; interval_seconds: number; status: string; last_success: string | null; last_error: string | null };
const auth = useAuthStore();
const toast = useToastStore();
const tasks = ref<Task[]>([]);
const loading = ref(false);
const running = ref<string | null>(null);
const updated = ref<Date | null>(null);
const tick = ref(0);
const updatedLabel = computed(() => (void tick.value, updated.value ? relative(updated.value.toISOString()) : 'never'));
const STATUS: Record<string, string> = { success: 'OK', failed: 'Failed', running: 'Running', pending: 'Not run yet' };
const every = (s: number) => (s >= 86_400 ? `${s / 86_400} ${s === 86_400 ? 'day' : 'days'}` : s >= 3600 ? `${s / 3600} h` : `${Math.round(s / 60)} min`);
const label = (id: string) => {
  const s = id.replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
};
const checked = () => tasks.value.find((t) => t.id === 'check_updates')?.last_success;
/** `quiet`: nobody asked for it, so an error is not shown every 15 seconds. */
async function load(quiet = false) {
  loading.value = true;
  try {
    const before = checked();
    tasks.value = await api<Task[]>('GET', '/api/v1/utils/periodictasks/');
    // The alert about a new version comes with the settings.
    if (before !== undefined && before !== checked()) void auth.fetchSettings();
    updated.value = new Date();
  } catch (e) {
    if (!quiet) toast.error(e);
  } finally {
    loading.value = false;
  }
}
async function run(id: string) {
  running.value = id;
  try {
    await api('POST', `/api/v1/utils/periodictasks/${id}/run/`, {});
    toast.success(`${label(id)} queued`);
    window.setTimeout(load, 1500);
  } catch (e) {
    toast.error(e);
  } finally {
    running.value = null;
  }
}
void load();
const timer = window.setInterval(() => {
  tick.value++;
  if (document.visibilityState === 'visible') void load(true);
}, 15_000);
onBeforeUnmount(() => window.clearInterval(timer));
</script>

<style scoped>
.status-dot { width: 8px; height: 8px; background: rgba(var(--v-theme-on-surface), 0.35); }
.status-dot--success { background: rgb(var(--v-theme-success)); }
.status-dot--failed { background: rgb(var(--v-theme-error)); }
.status-dot--running { background: rgb(var(--v-theme-info)); }
.task-error { font-size: 12px; color: rgb(var(--v-theme-error)); max-width: 48ch; overflow-wrap: anywhere; margin-top: 2px; }
</style>
