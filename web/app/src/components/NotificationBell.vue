<template>
  <v-menu v-model="open" location="bottom end" :close-on-content-click="false" max-width="380">
    <template #activator="{ props: p }">
      <v-btn v-bind="p" icon variant="text" size="small" :aria-label="unread ? `Notifications, ${unread} unread` : 'Notifications'">
        <v-badge :content="unread" :model-value="unread > 0" color="error" floating>
          <v-icon icon="mdi-bell-outline" />
        </v-badge>
      </v-btn>
    </template>
    <v-card min-width="340">
      <div class="d-flex align-center px-4 pt-3 pb-1">
        <span class="text-subtitle-2">Notifications</span>
        <v-spacer />
        <v-btn v-if="unread" size="small" variant="text" @click="readAll">Mark all read</v-btn>
      </div>
      <v-list density="compact" max-height="420" class="overflow-y-auto">
        <v-list-item v-for="n in items" :key="n.id" :class="{ 'notification-unread': !n.read }" lines="three" @click="openItem(n)">
          <template #prepend>
            <v-icon :icon="ICONS[n.type] || 'mdi-information-outline'" size="20" class="mr-2" />
          </template>
          <v-list-item-title class="text-body-2 font-weight-medium">{{ n.content.title }}</v-list-item-title>
          <v-list-item-subtitle>{{ n.content.text }}</v-list-item-subtitle>
          <div class="text-caption muted">{{ new Date(n.created).toLocaleString() }}</div>
        </v-list-item>
        <div v-if="!items.length" class="text-caption muted pa-4">Nothing new.</div>
      </v-list>
    </v-card>
  </v-menu>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { useRouter } from 'vue-router';
import { api } from '@/api/client';

type Notification = { id: string; created: string; type: string; read: boolean; content: { title: string; text: string; link_url: string | null } };

const router = useRouter();
const open = ref(false);
const items = ref<Notification[]>([]);
const unread = computed(() => items.value.filter((n) => !n.read).length);
const ICONS: Record<string, string> = {
  assigned: 'mdi-account-arrow-left-outline',
  member: 'mdi-account-plus-outline',
  commented: 'mdi-comment-outline',
  mentioned: 'mdi-at',
  finished: 'mdi-check-all',
  deleted: 'mdi-delete-outline',
  custom: 'mdi-bullhorn-outline',
};

async function load() {
  try {
    items.value = await api<Notification[]>('GET', '/api/v1/pentestusers/self/notifications/');
  } catch {
    // Logged out or offline: keep what we have.
  }
}
async function openItem(n: Notification) {
  if (!n.read) {
    n.read = true;
    void api('PATCH', `/api/v1/pentestusers/self/notifications/${n.id}/`, { read: true }).catch(() => undefined);
  }
  const link = n.content.link_url;
  if (link) {
    open.value = false;
    if (/^https?:\/\//.test(link)) window.open(link, '_blank', 'noopener');
    else await router.push(link);
  }
}
async function readAll() {
  items.value.forEach((n) => (n.read = true));
  await api('POST', '/api/v1/pentestusers/self/notifications/readall/', {}).catch(() => undefined);
}

let timer: number | undefined;
onMounted(() => {
  void load();
  timer = window.setInterval(load, 60_000);
});
onBeforeUnmount(() => window.clearInterval(timer));
</script>

<style scoped>
.notification-unread { background: rgba(var(--v-theme-primary), 0.08); }
</style>
