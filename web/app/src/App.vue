<template>
  <v-app>
    <template v-if="showShell">
      <v-app-bar :height="48" theme="dark" flat border="b" color="surface" class="topbar">
        <v-btn
          icon
          variant="text"
          size="small"
          class="ml-1"
          :aria-label="navOpen ? 'Collapse navigation' : 'Expand navigation'"
          @click="toggleNav"
        >
          <img v-if="branding.logo" :src="branding.logo" alt="" class="brand-logo" />
          <axiom-mark v-else :size="26" />
        </v-btn>
        <router-link :to="{ name: 'projects' }" class="wordmark">{{ branding.appName }}</router-link>

        <nav aria-label="Breadcrumb" class="crumbs">
          <template v-for="(c, i) in crumbs" :key="i">
            <span class="crumb-sep" :class="{ 'crumb--far': i < crumbs.length - 1 }" aria-hidden="true">/</span>
            <router-link v-if="c.to && i < crumbs.length - 1" :to="c.to" class="crumb" :class="{ 'crumb--far': i < crumbs.length - 2 }">{{ c.title }}</router-link>
            <span v-else class="crumb crumb--current" :aria-current="i === crumbs.length - 1 ? 'page' : undefined">{{ c.title }}</span>
          </template>
        </nav>

        <v-spacer />
        <v-chip v-if="auth.can.admin" size="small" color="warning" variant="tonal" prepend-icon="mdi-shield-account" class="superuser mr-2" title="Superuser mode is on"><span>Superuser</span></v-chip>
        <v-tooltip text="Personal notes">
          <template #activator="{ props: p }">
            <v-btn v-bind="p" icon="mdi-notebook-outline" variant="text" size="small" :to="{ name: 'personal-notes' }" aria-label="Personal notes" />
          </template>
        </v-tooltip>
        <notification-bell />
        <user-menu class="mr-2" />
      </v-app-bar>
      <update-bar />
      <signed-out />

      <v-navigation-drawer
        v-model="drawer"
        :rail="!mobile && !uiSettings.navExpanded"
        :permanent="!mobile"
        :temporary="mobile"
        :mobile="mobile"
        :width="232"
        :rail-width="56"
        theme="dark"
        color="surface"
        border="e"
        class="nav"
      >
        <v-list nav class="pt-2">
          <nav-item v-for="item in mainItems" :key="item.title" v-bind="item" />
        </v-list>
        <template v-if="userPluginItems.length">
          <div class="nav-group">{{ railMode ? '' : 'Plugins' }}</div>
          <v-list nav class="py-0">
            <nav-item v-for="m in userPluginItems" :key="m.path" :to="m.path" :icon="m.icon || 'mdi-puzzle-outline'" :title="m.title" />
          </v-list>
        </template>
        <template v-if="adminItems.length">
          <div class="nav-group">{{ railMode ? '' : 'Administration' }}</div>
          <v-list nav class="py-0">
            <nav-item v-for="item in adminItems" :key="item.title" v-bind="item" />
          </v-list>
        </template>
        <template #append>
          <v-list nav>
            <nav-item title="About" icon="mdi-information-outline" :to="{ name: 'about' }" match="/about" />
          </v-list>
        </template>
      </v-navigation-drawer>

      <v-main class="main">
        <router-view />
      </v-main>
    </template>
    <v-main v-else>
      <auth-frame v-if="auth.unreachable" title="The server does not answer" :on="false">
        <p class="mb-6">Nothing is lost. Try again in a moment.</p>
        <v-btn color="primary" @click="reload">Try again</v-btn>
      </auth-frame>
      <router-view v-else />
    </v-main>
    <toast-queue />
  </v-app>
</template>

<script setup lang="ts">
import { computed, defineComponent, h, onBeforeUnmount, ref, watch } from 'vue';
import { VListItem, VTooltip } from 'vuetify/components';
import { useRoute, type RouteLocationRaw } from 'vue-router';
import { useDisplay, useTheme } from 'vuetify';
import { useAuthStore } from '@/stores/auth';
import { appBar, type Crumb } from '@/stores/appbar';
import { initialTheme, uiSettings } from '@/stores/settings';
import ToastQueue from '@/components/ToastQueue.vue';
import NotificationBell from '@/components/NotificationBell.vue';
import SignedOut from '@/components/shell/SignedOut.vue';
import UpdateBar from '@/components/shell/UpdateBar.vue';
import UserMenu from '@/components/shell/UserMenu.vue';
import AuthFrame from '@/components/shell/AuthFrame.vue';
import AxiomMark from '@/components/shell/AxiomMark.vue';
import { pluginMenu } from '@/plugins/loader';
import { branding, loadBranding } from '@/stores/branding';

const auth = useAuthStore();
const route = useRoute();
const theme = useTheme();
const { smAndDown: mobile } = useDisplay();

/** Only with a page: before there is one, nobody knows where to come back to. */
const showShell = computed(() => auth.loggedIn && route.matched.length > 0 && !route.meta.public && !route.meta.bare);
const drawer = ref(!mobile.value);
const railMode = computed(() => !mobile.value && !uiSettings.navExpanded);
const navOpen = computed(() => (mobile.value ? drawer.value : uiSettings.navExpanded));
watch(mobile, (m) => (drawer.value = !m));
watch(() => route.fullPath, () => {
  if (mobile.value) drawer.value = false;
});
function toggleNav() {
  if (mobile.value) drawer.value = !drawer.value;
  else uiSettings.navExpanded = !uiSettings.navExpanded;
}

// Branding (name, logo, colours) from a theme plugin, before and after login.
watch(() => auth.settings?.plugins, (plugins) => void loadBranding(plugins as { frontend_settings?: Record<string, unknown> }[] | undefined), { immediate: true });

// Theme follows the stored preference, and the OS setting while on "system".
const media = window.matchMedia?.('(prefers-color-scheme: dark)');
const applyTheme = () => (theme.global.name.value = initialTheme(branding.defaultTheme));
watch(() => uiSettings.theme, applyTheme);
media?.addEventListener?.('change', applyTheme);
onBeforeUnmount(() => media?.removeEventListener?.('change', applyTheme));

const reload = () => window.location.reload();

type Item = { title: string; icon: string; to: RouteLocationRaw; match?: string };
const userPluginItems = computed(() => pluginMenu.main.filter((m) => !m.adminOnly));
const mainItems = computed<Item[]>(() => [
  { title: 'Projects', icon: 'mdi-file-document-multiple-outline', to: { name: 'projects' }, match: '/projects' },
  { title: 'Templates', icon: 'mdi-text-box-multiple-outline', to: { name: 'templates' }, match: '/templates' },
  { title: 'Designs', icon: 'mdi-palette-outline', to: { name: 'designs' }, match: '/designs' },
  { title: 'Notes', icon: 'mdi-notebook-outline', to: { name: 'personal-notes' }, match: '/notes' },
]);
const adminItems = computed<Item[]>(() => {
  const items: Item[] = [];
  if (auth.can.admin || auth.can.userManager) {
    items.push({ title: 'Users', icon: 'mdi-account-outline', to: { name: 'users' }, match: '/users' });
    items.push({ title: 'Groups', icon: 'mdi-account-group-outline', to: { name: 'groups' }, match: '/groups' });
  }
  if (auth.can.admin) {
    items.push(
      { title: 'Settings', icon: 'mdi-cog-outline', to: { name: 'settings' } },
      { title: 'Audit log', icon: 'mdi-clipboard-text-clock-outline', to: { name: 'auditlog' } },
      { title: 'Notices', icon: 'mdi-bullhorn-outline', to: { name: 'notices' } },
      { title: 'Tasks', icon: 'mdi-timer-cog-outline', to: { name: 'tasks' } },
      { title: 'Backup', icon: 'mdi-database-export-outline', to: { name: 'backup' } },
      ...pluginMenu.main.filter((m) => m.adminOnly).map((m) => ({ title: m.title, icon: m.icon || 'mdi-puzzle-outline', to: m.path, match: m.path })),
    );
  }
  return items;
});

/** Nav entry: tooltip in rail mode, active for the whole section (e.g. a project page under Projects). */
const NavItem = defineComponent({
  props: { title: { type: String, required: true }, icon: { type: String, required: true }, to: { type: [String, Object], required: true }, match: { type: String, default: '' } },
  setup(props) {
    const active = computed(() => (props.match ? route.path.startsWith(props.match) && !(props.match === '/users' && route.path.startsWith('/users/self')) : undefined));
    return () =>
      h(VTooltip, { text: props.title, location: 'end', disabled: !railMode.value }, {
        activator: ({ props: p }: { props: Record<string, unknown> }) =>
          h(VListItem, { ...p, to: props.to, prependIcon: props.icon, title: props.title, active: active.value, class: 'nav-item' }),
      });
  },
});

const ROUTE_TITLES: Record<string, Crumb[]> = {
  projects: [{ title: 'Projects' }],
  'projects-finished': [{ title: 'Projects', to: { name: 'projects' } }, { title: 'Finished' }],
  'projects-archived': [{ title: 'Projects', to: { name: 'projects' } }, { title: 'Archived' }],
  'project-new': [{ title: 'Projects', to: { name: 'projects' } }, { title: 'New project' }],
  'personal-notes': [{ title: 'Personal notes' }],
  designs: [{ title: 'Designs' }],
  templates: [{ title: 'Templates' }],
  users: [{ title: 'Users' }],
  groups: [{ title: 'Groups' }],
  template: [{ title: 'Templates', to: { name: 'templates' } }, { title: 'Template' }],
  'user-new': [{ title: 'Users', to: { name: 'users' } }, { title: 'New user' }],
  user: [{ title: 'Users', to: { name: 'users' } }, { title: 'User' }],
  self: [{ title: 'Profile' }],
  security: [{ title: 'Profile', to: { name: 'self' } }, { title: 'Security and sign-in' }],
  publickeys: [{ title: 'Profile', to: { name: 'self' } }, { title: 'Archiving keys' }],
  settings: [{ title: 'Settings' }],
  auditlog: [{ title: 'Audit log' }],
  notices: [{ title: 'Notices' }],
  tasks: [{ title: 'Tasks' }],
  backup: [{ title: 'Backup' }],
  about: [{ title: 'About' }],
};
const crumbs = computed<Crumb[]>(() => appBar.crumbs ?? ROUTE_TITLES[String(route.name)] ?? []);
</script>

<style scoped>
.topbar :deep(.v-toolbar__content) { padding: 0 4px; }
.brand-logo { width: 26px; height: 26px; object-fit: contain; }
.wordmark, .crumbs { font: 16px/24px var(--ax-machine); }
.wordmark { color: rgb(var(--v-theme-on-surface)); text-decoration: none; margin: 0 8px 0 4px; white-space: nowrap; flex-shrink: 0; }
.crumbs { margin-right: 12px; display: flex; align-items: center; gap: 8px; min-width: 0; overflow: hidden; white-space: nowrap; color: #c0c0c0; }
.crumb { text-decoration: none; overflow: hidden; text-overflow: ellipsis; }
a.crumb:hover { color: rgb(var(--v-theme-on-surface)); text-decoration: underline; text-underline-offset: 4px; }
.crumb--current { color: rgb(var(--v-theme-on-surface)); flex-shrink: 0; }
.crumb-sep { color: #808080; flex-shrink: 0; }
.nav-group { font: 16px/24px var(--ax-machine); color: #c0c0c0; padding: 16px 20px 4px; min-height: 44px; white-space: nowrap; }
.nav :deep(.nav-item) { min-height: 40px; margin-bottom: 2px; }
.nav :deep(.nav-item .v-list-item-title) { font: 16px/24px var(--ax-machine); }
.main { min-height: 100vh; }
@media (max-width: 600px) {
  .wordmark, .crumb--far, .crumb-sep:first-child, .superuser span { display: none; }
  .superuser { flex-shrink: 0; padding: 0 6px; }
  .superuser :deep(.v-chip__prepend) { margin: 0; }
}
</style>
