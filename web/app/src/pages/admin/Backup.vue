<template>
  <div class="page">
    <div class="page-header">
      <h1 class="ax-h1">Backup</h1>
    </div>
    <p class="ax-meta mb-6" style="max-width: 72ch">
      A backup holds the whole database and every stored file, encrypted with the backup key. Keep it somewhere other than this server.
    </p>
    <div class="ax-two-col">
      <v-card class="pa-5">
        <h2 class="ax-section-title mb-1">Create a backup</h2>
        <div class="ax-meta mb-4">Last backup: <strong>{{ lastBackup }}</strong></div>
        <v-alert v-if="status && !status.configured" type="warning" variant="tonal" density="compact" class="mb-4">
          Backups are off: set <code>BACKUP_KEY</code> (at least 20 characters) on the server.
        </v-alert>
        <v-alert v-if="status?.missing_files" type="warning" variant="tonal" density="compact" class="mb-4">
          {{ status.missing_files === 1 ? 'One stored file was' : `${status.missing_files} stored files were` }} missing in the last backup. The server’s log names {{ status.missing_files === 1 ? 'it' : 'them' }}; an older backup may still have {{ status.missing_files === 1 ? 'it' : 'them' }}.
        </v-alert>
        <v-alert v-if="stale && status?.configured" type="info" variant="tonal" density="compact" class="mb-4">The last backup is more than a week old.</v-alert>
        <v-text-field
          v-model="key"
          :type="showKey ? 'text' : 'password'"
          label="Backup key"
          autocomplete="off"
          :disabled="!status?.configured"
          :append-inner-icon="showKey ? 'mdi-eye-off-outline' : 'mdi-eye-outline'"
          hint="The value of BACKUP_KEY; it is checked, never stored."
          persistent-hint
          @click:append-inner="showKey = !showKey"
          @keydown.enter="key && download()"
        />
        <div class="d-flex mt-5">
          <v-spacer />
          <v-btn color="primary" prepend-icon="mdi-download" :loading="busy" :disabled="!key || !status?.configured" @click="download">Create and download</v-btn>
        </div>
        <v-divider class="my-5" />
        <h2 class="ax-section-title mb-2">Restoring</h2>
        <p class="ax-meta mb-2">Restore on a server with the same or a newer AXIOM version and the same <code>ENCRYPTION_KEYS</code>, then restart AXIOM:</p>
        <pre class="restore-cmd">axiom restore --input backup.axiom-backup --yes</pre>
      </v-card>

      <section>
        <h2 class="ax-section-title mb-3">History</h2>
        <v-table v-if="logs?.length" class="ax-table">
          <thead>
            <tr><th>When</th><th>What</th><th>By</th></tr>
          </thead>
          <tbody>
            <tr v-for="l in logs" :key="l.id">
              <td class="text-no-wrap" :title="dateTime(l.created)">{{ relative(l.created) }}</td>
              <td>{{ TYPES[l.type] ?? l.type.replace(/_/g, ' ') }}</td>
              <td class="muted">{{ l.user?.username || 'Command line' }}</td>
            </tr>
          </tbody>
        </v-table>
        <div v-else-if="logs === null" class="text-error" role="alert">The history could not be read. Load the page again.</div>
        <div v-else-if="logs" class="ax-empty">
          <v-icon icon="mdi-database-off-outline" size="36" />
          <div>No backups yet.</div>
        </div>
      </section>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { api, apiBlob, download as save } from '@/api/client';
import { useToastStore } from '@/stores/toast';
import { dateTime, relative } from '@/util/format';

const toast = useToastStore();
interface Status { configured: boolean; last_backup: string | null; missing_files: number }
/** `null` when it could not be read, and nothing until that is known. */
const status = ref<Status | null>();
const key = ref('');
const showKey = ref(false);
const busy = ref(false);
const TYPES: Record<string, string> = { backup: 'Backup', backup_finished: 'Backup', backup_started: 'Backup started', restore: 'Restore', restore_finished: 'Restore', restore_started: 'Restore started', setup: 'Setup' };
const lastBackup = computed(() => {
  if (!status.value) return status.value === null ? 'could not be read' : '…';
  return status.value.last_backup ? relative(status.value.last_backup) : 'never';
});
const stale = computed(() => !!status.value?.last_backup && Date.now() - new Date(status.value.last_backup).getTime() > 7 * 86_400_000);

async function load() {
  status.value = await api<Status>('GET', '/api/v1/utils/backup/').catch(() => null);
}
async function download() {
  if (busy.value) return;
  busy.value = true;
  try {
    const { blob, filename } = await apiBlob('POST', '/api/v1/utils/backup/', { key: key.value });
    save(blob, filename || 'backup.axiom-backup');
    key.value = '';
    toast.success('Backup downloaded');
    await Promise.all([load(), loadLogs()]);
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}

type Log = { id: string; created: string; type: string; user: { username: string } | null };
const logs = ref<Log[] | null>();
async function loadLogs() {
  try {
    logs.value = (await api<{ results: Log[] }>('GET', '/api/v1/utils/backuplogs/')).results;
  } catch {
    logs.value = null;
  }
}
void load();
onMounted(loadLogs);
</script>

<style scoped>
.restore-cmd { font-family: var(--ax-mono); font-size: 13px; padding: 10px 12px; background: rgba(var(--v-theme-on-surface), 0.05); white-space: pre-wrap; margin: 0; }
</style>
