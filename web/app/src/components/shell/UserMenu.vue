<template>
  <v-menu location="bottom end" :close-on-content-click="false">
    <template #activator="{ props: p }">
      <v-btn v-bind="p" variant="text" class="user-btn px-1" :aria-label="`Account menu for ${displayName}`">
        <v-avatar size="28" class="user-avatar" :class="{ 'user-avatar--admin': auth.can.admin }">{{ initials }}</v-avatar>
      </v-btn>
    </template>
    <v-card min-width="280" class="py-2">
      <div class="px-4 pt-1 pb-3 d-flex align-center" style="gap: 12px">
        <v-avatar size="36" class="user-avatar" :class="{ 'user-avatar--admin': auth.can.admin }">{{ initials }}</v-avatar>
        <div style="min-width: 0">
          <div class="font-weight-medium text-truncate">{{ displayName }}</div>
          <div class="ax-meta text-truncate">@{{ auth.user?.username }}</div>
        </div>
      </div>
      <v-divider />
      <v-list nav class="py-1">
        <v-list-item :to="{ name: 'self' }" prepend-icon="mdi-account-outline" title="Profile" />
        <v-list-item :to="{ name: 'security' }" prepend-icon="mdi-shield-lock-outline" title="Security and sign-in" />
        <v-list-item :to="{ name: 'publickeys' }" prepend-icon="mdi-key-outline" title="Archiving keys" />
        <template v-if="auth.can.superuser">
          <v-list-item v-if="!auth.can.admin" prepend-icon="mdi-shield-account-outline" title="Enable superuser mode" @click="enableAdmin" />
          <v-list-item v-else prepend-icon="mdi-shield-off-outline" title="Leave superuser mode" @click="leaveAdmin" />
        </template>
      </v-list>
      <v-divider />
      <div class="px-4 py-3">
        <div class="ax-label mb-2">Theme</div>
        <v-btn-toggle v-model="uiSettings.theme" mandatory @update:model-value="uiSettings.themeExplicit = true" density="compact" variant="outlined" divided class="w-100 theme-toggle">
          <v-btn value="system" prepend-icon="mdi-monitor" size="small">System</v-btn>
          <v-btn value="light" prepend-icon="mdi-white-balance-sunny" size="small">Light</v-btn>
          <v-btn value="dark" prepend-icon="mdi-weather-night" size="small">Dark</v-btn>
        </v-btn-toggle>
      </div>
      <v-divider />
      <v-list nav class="py-1">
        <v-list-item prepend-icon="mdi-logout" title="Log out" @click="logout" />
      </v-list>
    </v-card>
  </v-menu>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { uiSettings } from '@/stores/settings';

const auth = useAuthStore();
const toast = useToastStore();
const route = useRoute();
const router = useRouter();

const displayName = computed(() => auth.user?.name || auth.user?.username || '');
const initials = computed(() => {
  const parts = displayName.value.trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return '?';
  return (parts[0][0] + (parts.length > 1 ? parts[parts.length - 1][0] : (parts[0][1] ?? ''))).toUpperCase();
});

async function enableAdmin() {
  try {
    const ok = await auth.enableAdmin();
    if (!ok) await router.push({ name: 'reauth', query: { redirect: route.fullPath, then: 'admin' } });
    else toast.success('Superuser mode on');
  } catch (e) {
    toast.error(e);
  }
}

async function leaveAdmin() {
  try {
    await auth.disableAdmin();
  } catch (e) {
    toast.error(e);
  }
}

async function logout() {
  // The page goes first: it sends what was typed last, or asks what to do with it.
  if (await router.push({ name: 'login', query: { local: '1' } })) return;
  try {
    await auth.logout();
  } catch (e) {
    toast.error(e);
    router.back();
  }
}
</script>

<style scoped>
.user-btn { min-width: 0 !important; height: 36px !important; }
.user-avatar { background: rgba(var(--v-theme-on-surface), 0.1); color: rgb(var(--v-theme-on-surface)); font-size: 12px; font-weight: 600; }
.user-avatar--admin { background: rgb(var(--v-theme-warning)); color: rgb(var(--v-theme-on-warning)); }
.theme-toggle .v-btn { flex: 1 1 0; }
</style>
