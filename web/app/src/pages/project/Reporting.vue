<template>
  <div class="workspace" :class="{ 'workspace--open': route.name !== 'reporting' }">
    <aside class="ws-sidebar" :style="{ width: `${uiSettings.reportingSidebarWidth}px` }" aria-label="Report structure">
      <div class="ws-sidebar-head">
        <collab-state />
        <v-spacer />
        <collab-avatars :clients="collab.others()" :size="22" />
      </div>
      <div class="px-3 pb-2">
        <v-text-field
          v-model="search"
          placeholder="Filter sections and findings"
          prepend-inner-icon="mdi-magnify"
          density="compact"
          variant="outlined"
          clearable
          hide-details
          class="ws-search"
        />
      </div>

      <div class="ws-scroll">
        <div class="ws-group-title">Sections</div>
        <router-link
          v-for="s in visibleSections"
          :key="s.id"
          :to="{ name: 'section', params: { projectId, sectionId: s.id } }"
          class="ws-row"
          active-class="ws-row--active"
        >
          <span class="ws-row-title">{{ s.label }}</span>
          <collab-avatars :clients="collab.others(`sections.${s.id}`)" :size="18" :max="2" />
          <v-icon :icon="statusIcon(s.status)" size="16" class="ws-status" :title="statusLabel(s.status)" />
        </router-link>

        <div class="ws-group-title d-flex align-center">
          <span>Findings</span>
          <span class="ws-count">{{ findings.length }}</span>
          <v-spacer />
          <v-menu v-if="collab.canWrite && design?.finding_ordering?.length">
            <template #activator="{ props: p }">
              <v-btn v-bind="p" size="x-small" variant="text" :icon="manual ? 'mdi-drag-vertical' : 'mdi-sort'" :title="manual ? 'Manual order' : 'Ordered by the design'" />
            </template>
            <v-list>
              <v-list-subheader>Finding order</v-list-subheader>
              <v-list-item :active="!manual" prepend-icon="mdi-sort" title="As the design orders them" subtitle="By severity and the design's rules" @click="setManual(false)" />
              <v-list-item :active="manual" prepend-icon="mdi-drag-vertical" title="Manual" subtitle="Drag findings into place" @click="setManual(true)" />
            </v-list>
          </v-menu>
        </div>

        <template v-for="g in visibleGroups" :key="g.label">
          <div v-if="g.label" class="ws-subgroup">{{ g.label }}</div>
          <div
            v-for="f in g.findings"
            :key="f.id"
            class="ws-drop"
            :class="{ 'ws-drop--before': dropTarget?.id === f.id && dropTarget.before, 'ws-drop--after': dropTarget?.id === f.id && !dropTarget.before }"
            @dragover="onDragOver($event, f.id)"
            @drop="onDrop"
          >
            <router-link
              :to="{ name: 'finding', params: { projectId, findingId: f.id } }"
              class="ws-row ws-finding"
              :class="{ 'ws-row--dragging': dragId === f.id }"
              active-class="ws-row--active"
              :draggable="canDrag"
              @dragstart="onDragStart($event, f.id)"
              @dragend="onDragEnd"
            >
              <span class="sev-badge" :class="`sev-bg-${risk(f).level}`" :title="LEVEL_LABELS[risk(f).level]">{{ risk(f).score?.toFixed(1) ?? '-' }}</span>
              <span class="ws-row-title">{{ (f.data.title as string) || 'Untitled finding' }}</span>
              <collab-avatars :clients="collab.others(`findings.${f.id}`)" :size="18" :max="2" />
              <v-icon :icon="statusIcon(f.status)" size="16" class="ws-status" :title="statusLabel(f.status)" />
            </router-link>
          </div>
        </template>
        <div v-if="state.data && !findings.length" class="ws-empty">No findings yet. Add one from a template or start blank.</div>
        <div v-else-if="search && !visibleSections.length && !visibleGroups.length" class="ws-empty">Nothing matches “{{ search }}”.</div>
      </div>

      <div v-if="collab.canWrite" class="ws-sidebar-foot">
        <v-btn block color="primary" prepend-icon="mdi-plus" @click="dialog = true">Add finding</v-btn>
      </div>
    </aside>
    <div
      class="ax-resizer"
      :class="{ 'ax-resizer--active': resizing }"
      role="separator"
      tabindex="0"
      aria-orientation="vertical"
      aria-label="Resize sidebar"
      @pointerdown="startResize"
      @keydown="onKey"
    />

    <div class="ws-main">
      <router-link :to="{ name: 'reporting', params: { projectId } }" class="phone-back"><v-icon icon="mdi-arrow-left" size="18" />All sections and findings</router-link>
      <router-view v-if="state.data" />
      <div v-else-if="state.connection === 'denied'" class="pa-8 text-center muted">You do not have access to this project.</div>
      <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
    </div>
    <new-finding-dialog v-model="dialog" />
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import { useRoute } from 'vue-router';
import { api } from '@/api/client';
import { useProjectStore } from '@/stores/project';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { uiSettings } from '@/stores/settings';
import type { Finding, Section } from '@/api/types';
import { findingRisk, LEVEL_LABELS } from '@/util/cvss';
import { groupFindings, isManualOrder } from '@/util/findingOrder';
import { reportingCollab as collab } from '@/collab/reporting';
import { usePanelResize } from '@/composables/resize';
import CollabAvatars from '@/components/CollabAvatars.vue';
import CollabState from '@/components/CollabState.vue';
import NewFindingDialog from './NewFindingDialog.vue';

const route = useRoute();
const store = useProjectStore();
const auth = useAuthStore();
const toast = useToastStore();
const state = collab.state;
const projectId = computed(() => String(route.params.projectId));
const design = computed(() => store.design);
const dialog = ref(false);
const search = ref('');

const { resizing, startResize, onKey } = usePanelResize(
  () => uiSettings.reportingSidebarWidth,
  (w) => (uiSettings.reportingSidebarWidth = w),
  { min: 220, max: 520 },
);

// The project layout keeps the report session connected (see ProjectLayout.vue).

const sections = computed<Section[]>(() => {
  const all = Object.values(state.data?.sections ?? {}) as Section[];
  const order = design.value?.report_sections.map((s) => s.id) ?? [];
  const pos = (id: string) => (order.includes(id) ? order.indexOf(id) : 1000);
  return all.sort((a, b) => pos(a.id) - pos(b.id));
});
const findings = computed<Finding[]>(() => Object.values(state.data?.findings ?? {}) as Finding[]);
// The session has what somebody else switched meanwhile.
const overrideOrder = computed(() => state.data?.project?.override_finding_order ?? !!store.project?.override_finding_order);
const manual = computed(() => isManualOrder(design.value, overrideOrder.value));
const memberName = (id: string) => store.project?.members.find((m) => m.id === id)?.name;
const groups = computed(() => groupFindings(findings.value, design.value, overrideOrder.value, memberName));

const needle = computed(() => (search.value || '').trim().toLowerCase());
const matches = (text: unknown) => !needle.value || String(text ?? '').toLowerCase().includes(needle.value);
const visibleSections = computed(() => sections.value.filter((s) => matches(s.label)));
const visibleGroups = computed(() =>
  groups.value.map((g) => ({ ...g, findings: g.findings.filter((f) => matches(f.data.title)) })).filter((g) => g.findings.length),
);

// Not cached per object: finding data is edited in place, so the score must follow it.
const risk = (f: Finding) => findingRisk(f.data);

const STATUS: Record<string, { icon: string; label: string }> = {
  'in-progress': { icon: 'mdi-pencil-outline', label: 'In progress' },
  'ready-for-review': { icon: 'mdi-check', label: 'Ready for review' },
  'needs-improvement': { icon: 'mdi-alert-circle-outline', label: 'Needs improvement' },
  finished: { icon: 'mdi-check-all', label: 'Finished' },
  deprecated: { icon: 'mdi-close-octagon-outline', label: 'Deprecated' },
};
const configured = (s: string) => auth.settings?.statuses?.find((x) => x.id === s);
const statusIcon = (s: string) => configured(s)?.icon || STATUS[s]?.icon || 'mdi-circle-outline';
const statusLabel = (s: string) => configured(s)?.label || STATUS[s]?.label || s;

async function setManual(on: boolean) {
  if (on === overrideOrder.value) return;
  try {
    if (on) {
      // Start the manual order from what the user sees now.
      const ordered = groups.value.flatMap((g) => g.findings);
      await api('POST', `/api/v1/pentestprojects/${projectId.value}/findings/sort/`, ordered.map((f, i) => ({ id: f.id, order: i + 1 })));
    }
    await store.updateProject(projectId.value, { override_finding_order: on });
  } catch (e) {
    toast.error(e);
  }
}

// ---- drag to reorder (manual order, no filter) ----
const canDrag = computed(() => collab.canWrite && manual.value && !needle.value && groups.value.length === 1);
const dragId = ref<string | null>(null);
const dropTarget = ref<{ id: string; before: boolean } | null>(null);

function onDragStart(e: DragEvent, id: string) {
  if (!canDrag.value) return;
  dragId.value = id;
  e.dataTransfer?.setData('text/x-axiom-finding', id);
  if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
}
function onDragOver(e: DragEvent, id: string) {
  if (!dragId.value || id === dragId.value) return;
  e.preventDefault();
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
  dropTarget.value = { id, before: e.clientY < rect.top + rect.height / 2 };
}
function onDragEnd() {
  dragId.value = null;
  dropTarget.value = null;
}
async function onDrop(e: DragEvent) {
  e.preventDefault();
  const moving = dragId.value;
  const target = dropTarget.value;
  onDragEnd();
  if (!moving || !target) return;
  const list = groups.value[0].findings.filter((f) => f.id !== moving);
  const idx = list.findIndex((f) => f.id === target.id) + (target.before ? 0 : 1);
  list.splice(idx, 0, findings.value.find((f) => f.id === moving)!);
  try {
    await api('POST', `/api/v1/pentestprojects/${projectId.value}/findings/sort/`, list.map((f, i) => ({ id: f.id, order: i + 1 })));
  } catch (err) {
    toast.error(err);
  }
}
</script>

<style scoped>
.workspace { display: flex; height: 100%; min-height: 0; }
.ws-sidebar { display: flex; flex-direction: column; flex-shrink: 0; min-height: 0; background: rgb(var(--v-theme-surface)); border-right: 1px solid var(--ax-line); }
.ws-sidebar-head { display: flex; align-items: center; gap: 6px; padding: 8px 10px 6px 8px; min-height: 44px; }
.ws-search :deep(.v-field) { font-size: 13px; --v-input-control-height: 34px; }
.ws-scroll { flex: 1; overflow-y: auto; padding: 0 8px 12px; }
.ws-group-title { font: 16px/24px var(--ax-machine); color: rgba(var(--v-theme-on-surface), 0.7); padding: 14px 8px 6px; min-height: 40px; }
.ws-count { margin-left: 9px; }
.ws-subgroup { font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.62); padding: 10px 10px 4px; }
.ws-row {
  display: flex; align-items: center; gap: 10px; min-height: 34px; padding: 5px 8px;
  color: rgba(var(--v-theme-on-surface), 0.88); text-decoration: none; font-size: 14px; outline-offset: -2px;
}
.ws-row:hover { background: var(--ax-hover); }
.ws-row--active { background: rgb(var(--v-theme-primary)); --v-theme-on-surface: var(--v-theme-on-primary); color: rgb(var(--v-theme-on-surface)); }
/* Titles wrap to a second line before they are cut */
.ws-row-title { flex: 1; min-width: 0; overflow: hidden; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow-wrap: anywhere; line-height: 1.35; }
.ws-status { opacity: 0.7; flex-shrink: 0; }
.ws-finding[draggable='true'] { cursor: grab; }
.ws-row--dragging { opacity: 0.4; }
.ws-drop { position: relative; }
.ws-drop--before::before, .ws-drop--after::after {
  content: ''; position: absolute; left: 4px; right: 4px; height: 2px; background: rgb(var(--v-theme-primary)); z-index: 1;
}
.ws-drop--before::before { top: -1px; }
.ws-drop--after::after { bottom: -1px; }
.ws-empty { font-size: 13px; color: rgba(var(--v-theme-on-surface), 0.6); padding: 8px 10px; }
.ws-sidebar-foot { padding: 10px 12px 12px; border-top: 1px solid var(--ax-line); }
.ws-main { flex: 1; min-width: 0; overflow-y: auto; background: rgb(var(--v-theme-background)); }
@media (max-width: 760px) {
  .workspace { flex-direction: column; }
  .ws-sidebar { width: auto !important; flex: 1; border-right: 0; }
  .ws-row { min-height: 44px; }
  .workspace--open .ws-sidebar, .workspace:not(.workspace--open) .ws-main { display: none; }
  .ax-resizer { display: none; }
}
</style>
