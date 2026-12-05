<template>
  <div v-if="store.project" class="project-shell">
    <header class="project-header">
      <div class="project-title">
        <h1 class="ax-h2 text-truncate" :title="store.project.name">{{ store.project.name }}</h1>
        <v-tooltip v-if="store.readonly" text="Finished: read-only">
          <template #activator="{ props: p }"><v-icon v-bind="p" icon="mdi-lock-outline" size="16" class="muted" /></template>
        </v-tooltip>
      </div>

      <nav class="project-tabs" aria-label="Project">
        <router-link v-for="t in tabs" :key="t.title" :to="t.to" class="project-tab" :class="{ 'project-tab--active': t.active }">{{ t.title }}</router-link>
      </nav>

      <v-spacer />

      <severity-strip v-if="riskCounts.total" :counts="riskCounts" class="mr-3 d-none d-md-flex" />
      <v-btn
        v-if="aiEnabled"
        :variant="chatOpen ? 'tonal' : 'text'"
        :color="chatOpen ? 'primary' : undefined"
        prepend-icon="mdi-creation-outline"
        size="small"
        @click="toggleChat"
      >
        Assistant
      </v-btn>
    </header>

    <div class="project-body">
      <div class="project-content">
        <router-view />
      </div>
      <template v-if="chatOpen">
        <div class="ax-resizer" :class="{ 'ax-resizer--active': resizing }" role="separator" aria-orientation="vertical" aria-label="Resize assistant panel" @pointerdown="startResize" />
        <aside class="chat-column" :style="{ width: `${uiSettings.sidePanelWidth}px` }">
          <ChatPanel :project-id="projectId" :readonly="store.readonly" @close="toggleChat" />
        </aside>
      </template>
    </div>
  </div>
  <div v-else class="pa-8 text-center">
    <v-progress-circular indeterminate />
  </div>
</template>

<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { useProjectStore } from '@/stores/project';
import { useToastStore } from '@/stores/toast';
import { pluginMenu } from '@/plugins/loader';
import { useAuthStore } from '@/stores/auth';
import { useBreadcrumbs } from '@/stores/appbar';
import { uiSettings } from '@/stores/settings';
import { reportingCollab } from '@/collab/reporting';
import { findingRisk, LEVELS, type Level } from '@/util/cvss';
import { usePanelResize } from '@/composables/resize';
import SeverityStrip from '@/components/SeverityStrip.vue';

const ChatPanel = defineAsyncComponent(() => import('@/components/chat/ChatPanel.vue'));

const route = useRoute();
const router = useRouter();
const store = useProjectStore();
const toast = useToastStore();
const projectId = computed(() => String(route.params.projectId));
const auth = useAuthStore();
const aiEnabled = computed(() => !!auth.settings?.features?.ai_agent && (auth.settings?.ai_agent_models?.length ?? 0) > 0);

const chatOpen = ref(readChatOpen());
function readChatOpen(): boolean {
  try {
    return localStorage.getItem('axiom.chat.open') === '1';
  } catch {
    return false;
  }
}
function toggleChat() {
  chatOpen.value = !chatOpen.value;
  try {
    localStorage.setItem('axiom.chat.open', chatOpen.value ? '1' : '0');
  } catch {
    /* storage unavailable */
  }
}
const { resizing, startResize } = usePanelResize(
  () => uiSettings.sidePanelWidth,
  (w) => (uiSettings.sidePanelWidth = w),
  { min: 300, max: 720, invert: true },
);

const name = computed(() => String(route.name));
const tabs = computed(() => {
  const p = { projectId: projectId.value };
  return [
    { title: 'Overview', to: { name: 'project', params: p }, active: name.value === 'project' },
    { title: 'Reporting', to: { name: 'reporting', params: p }, active: ['reporting', 'section', 'finding'].includes(name.value) },
    { title: 'Notes', to: { name: 'project-notes', params: p }, active: name.value === 'project-notes' },
    { title: 'Fieldwork', to: { name: 'project-fieldwork', params: p }, active: name.value === 'project-fieldwork' },
    { title: 'Publish', to: { name: 'publish', params: p }, active: name.value === 'publish' },
    ...pluginMenu.project.map((m) => ({ title: m.title, to: `/projects/${projectId.value}/${m.path}`, active: route.path.startsWith(`/projects/${projectId.value}/${m.path}`) })),
  ];
});
useBreadcrumbs(() =>
  store.project
    ? [
        { title: 'Projects', to: { name: 'projects' } },
        { title: store.project.name, to: { name: 'project', params: { projectId: projectId.value } } },
        { title: tabs.value.find((t) => t.active)?.title ?? '' },
      ]
    : [{ title: 'Projects', to: { name: 'projects' } }],
);

// Live findings while the reporting session is connected, else the loaded project.
const riskCounts = computed(() => {
  const live = reportingCollab.state.data?.findings;
  const findings = live ? Object.values(live) : (store.project?.findings ?? []);
  const counts = Object.fromEntries(LEVELS.map((l) => [l, 0])) as Record<Level, number> & { total: number };
  for (const f of findings) counts[findingRisk((f as { data: Record<string, unknown> }).data).level] += 1;
  counts.total = findings.length;
  return counts;
});

watch(
  projectId,
  async (id) => {
    try {
      await store.load(id);
    } catch (e) {
      toast.error(e);
      await router.replace({ name: 'projects' });
    }
  },
  { immediate: true },
);

// The report session stays connected on every page of the project, so the header and the
// reporting pages follow findings created or changed elsewhere (assistant, scan import,
// other users) without reloading.
watch(
  projectId,
  (id) => reportingCollab.connect(id, { base: `/api/ws/pentestprojects/${id}/reporting`, websockets: auth.settings?.features?.websockets ?? true }),
  { immediate: true },
);
const offReload = reportingCollab.onReload(async (reason) => {
  if (reason === 'permissions') toast.push('Your access to this project changed; editing is disabled.', 'warning');
  try {
    await store.load(projectId.value, true);
  } catch (e) {
    toast.error(e);
  }
});
onBeforeUnmount(() => {
  offReload();
  reportingCollab.disconnect();
  store.clear();
});
</script>

<style scoped>
.project-shell { display: flex; flex-direction: column; height: calc(100vh - var(--ax-topbar)); }
.project-header {
  display: flex; align-items: center; gap: 20px; padding: 0 16px 0 20px; height: 48px; flex-shrink: 0;
  border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface));
}
.project-title { display: flex; align-items: center; gap: 6px; min-width: 0; max-width: 32%; }
.project-tabs { display: flex; align-items: stretch; height: 100%; gap: 4px; overflow-x: auto; scrollbar-width: none; }
.project-tab {
  display: flex; align-items: center; padding: 0 10px; font-size: 14px; font-weight: 500; white-space: nowrap;
  color: rgba(var(--v-theme-on-surface), 0.64); text-decoration: none; border-bottom: 2px solid transparent; margin-bottom: -1px;
}
.project-tab:hover { color: rgb(var(--v-theme-on-surface)); }
.project-tab--active { color: rgb(var(--v-theme-on-surface)); border-bottom-color: rgb(var(--v-theme-primary)); }
.project-body { flex: 1; display: flex; min-height: 0; }
.project-content { flex: 1; min-width: 0; min-height: 0; overflow: auto; }
.chat-column { flex-shrink: 0; max-width: 60vw; border-left: 1px solid var(--ax-line); min-height: 0; background: rgb(var(--v-theme-surface)); }
@media (max-width: 760px) {
  .project-header { gap: 8px; padding: 0 8px; }
  .project-title { display: none; }
  .chat-column { position: fixed; inset: var(--ax-topbar) 0 0 0; width: auto !important; max-width: none; z-index: 5; }
}
</style>
