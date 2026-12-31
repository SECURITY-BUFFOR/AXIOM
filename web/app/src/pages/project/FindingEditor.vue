<template>
  <editor-frame v-if="finding && store.design">
    <template #title>
      <span v-if="risk.score !== null" class="sev-badge" :class="`sev-bg-${risk.level}`" :title="`CVSS ${risk.score.toFixed(1)}`">{{ risk.score.toFixed(1) }}</span>
      <span v-else class="sev-badge" :class="`sev-bg-${risk.level}`" title="No score yet">-</span>
      <h2 class="ax-h2 text-truncate">{{ (finding.data.title as string) || 'Untitled finding' }}</h2>
      <collab-avatars :clients="collab.others(prefix)" />
    </template>
    <template #meta>
      <v-autocomplete
        :model-value="finding.assignee"
        :items="members"
        item-title="username"
        item-value="id"
        placeholder="Unassigned"
        prepend-inner-icon="mdi-account-outline"
        density="compact"
        hide-details
        :clearable="!readonly"
        return-object
        :readonly="readonly"
        class="meta-field"
        aria-label="Assignee"
        @update:model-value="collab.updateKey(`${prefix}.assignee`, $event ?? null, { updateAwareness: true })"
      />
      <status-select :model-value="finding.status" :readonly="readonly" @update:model-value="collab.updateKey(`${prefix}.status`, $event, { updateAwareness: true })" />
      <v-btn-group density="compact" variant="text" class="ml-1">
        <v-btn :active="panel === 'history'" icon="mdi-history" title="Version history" aria-label="Version history" @click="togglePanel('history')" />
        <v-btn :active="panel === 'comments'" title="Comments" aria-label="Comments" min-width="40" class="px-2" @click="togglePanel('comments')">
          <v-badge :content="openComments" :model-value="openComments > 0" color="warning" floating>
            <v-icon icon="mdi-comment-text-multiple-outline" />
          </v-badge>
        </v-btn>
      </v-btn-group>
      <v-menu v-if="!readonly">
        <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-dots-vertical" variant="text" density="comfortable" aria-label="More actions" /></template>
        <v-list>
          <v-list-item prepend-icon="mdi-content-save-plus-outline" title="Save as template" @click="toTemplate" />
          <confirm-dialog title="Delete finding?" :text="`“${finding.data.title}” will be removed from the report.`" button-text="Delete" :action="remove">
            <template #activator="{ props: p }"><v-list-item v-bind="p" prepend-icon="mdi-delete-outline" title="Delete finding" base-color="error" /></template>
          </confirm-dialog>
        </v-list>
      </v-menu>
    </template>

    <!-- New fields for each finding: an editor that stays could undo what was typed in the one before. -->
    <dynamic-field
      v-for="f in store.design.finding_fields"
      :key="`${findingId}-${f.id}`"
      :spec="f"
      :model-value="finding.data[f.id]"
      :readonly="readonly"
      :users="members"
      :upload-url="uploadUrl"
      :image-base="imageBase"
      :collab-path="`${prefix}.data.${f.id}`"
    />

    <template v-if="panel" #panel>
      <history-panel
        v-if="panel === 'history'"
        :timeline-url="`/api/v1/pentestprojects/${projectId}/findings/${findingId}/history-timeline/`"
        :as-of-url="(d) => `/api/v1/pentestprojects/${projectId}/history/${d}/findings/${findingId}/`"
        :fields="store.design.finding_fields"
        :current="finding.data"
        :restore="readonly ? undefined : restoreVersion"
        @close="panel = null"
      />
      <comments-panel v-else :project-id="projectId" :comments="comments" :fields="store.design.finding_fields" :readonly="readonly" @close="panel = null" />
    </template>
  </editor-frame>
  <div v-else-if="state.data" class="pa-8 text-center muted">This finding no longer exists.</div>
  <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, provide, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api } from '@/api/client';
import type { Finding, Template } from '@/api/types';
import { useProjectStore } from '@/stores/project';
import { useToastStore } from '@/stores/toast';
import { reportingCollab as collab } from '@/collab/reporting';
import { FIELD_COLLAB, reportingFieldCollab } from '@/collab/context';
import DynamicField from '@/components/DynamicField.vue';
import StatusSelect from '@/components/StatusSelect.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import CollabAvatars from '@/components/CollabAvatars.vue';
import CommentsPanel from '@/components/CommentsPanel.vue';
import HistoryPanel from '@/components/HistoryPanel.vue';
import EditorFrame from '@/components/EditorFrame.vue';
import { findingRisk } from '@/util/cvss';

provide(FIELD_COLLAB, reportingFieldCollab());
const route = useRoute();
const router = useRouter();
const store = useProjectStore();
const toast = useToastStore();
const state = collab.state;
const projectId = computed(() => String(route.params.projectId));
const findingId = computed(() => String(route.params.findingId));
const prefix = computed(() => `findings.${findingId.value}`);
const finding = computed<Finding | undefined>(() => state.data?.findings[findingId.value]);
const members = computed(() => store.project?.members ?? []);
const readonly = computed(() => !collab.canWrite);
const uploadUrl = computed(() => `/api/v1/pentestprojects/${projectId.value}/upload/`);
const imageBase = computed(() => `/api/v1/pentestprojects/${projectId.value}`);
const panel = ref<'comments' | 'history' | null>(null);
const togglePanel = (p: 'comments' | 'history') => (panel.value = panel.value === p ? null : p);
const risk = computed(() => findingRisk(finding.value?.data ?? {}));
async function restoreVersion(data: Record<string, unknown>) {
  await collab.settle();
  await api('PATCH', `/api/v1/pentestprojects/${projectId.value}/findings/${findingId.value}/`, { data });
}
const comments = computed(() => collab.commentsFor(prefix.value));
const openComments = computed(() => comments.value.filter((c) => c.status === 'open').length);

// Tell others which finding we are looking at.
watch(prefix, (p) => collab.setAwareness(p), { immediate: true });
onBeforeUnmount(() => collab.setAwareness(null));

async function remove() {
  try {
    await api('DELETE', `/api/v1/pentestprojects/${projectId.value}/findings/${findingId.value}/`);
    store.removeFinding(findingId.value);
    await router.push({ name: 'reporting', params: { projectId: projectId.value } });
  } catch (e) {
    toast.error(e);
  }
}
async function toTemplate() {
  try {
    await collab.settle();
    const t = await api<Template>('POST', '/api/v1/findingtemplates/fromfinding/', { project: projectId.value, finding: findingId.value });
    toast.success('Template created');
    await router.push({ name: 'template', params: { templateId: t.id } });
  } catch (e) {
    toast.error(e);
  }
}
</script>

<style scoped>
.meta-field { width: 230px; flex: 0 0 auto; }
</style>
