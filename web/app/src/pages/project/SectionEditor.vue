<template>
  <editor-frame v-if="section && fields">
    <template #title>
      <h2 class="ax-h2 text-truncate">{{ section.label }}</h2>
      <collab-avatars :clients="collab.others(prefix)" />
    </template>
    <template #meta>
      <v-autocomplete
        :model-value="section.assignee"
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
      <status-select :model-value="section.status" :readonly="readonly" @update:model-value="collab.updateKey(`${prefix}.status`, $event, { updateAwareness: true })" />
      <v-btn-group density="compact" variant="text" class="ml-1">
        <v-btn :active="panel === 'history'" icon="mdi-history" title="Version history" aria-label="Version history" @click="togglePanel('history')" />
        <v-btn :active="panel === 'comments'" title="Comments" aria-label="Comments" min-width="40" class="px-2" @click="togglePanel('comments')">
          <v-badge :content="openComments" :model-value="openComments > 0" color="warning" floating>
            <v-icon icon="mdi-comment-text-multiple-outline" />
          </v-badge>
        </v-btn>
      </v-btn-group>
    </template>

    <!-- New fields for each section: an editor that stays could undo what was typed in the one before. -->
    <dynamic-field
      v-for="f in fields"
      :key="`${sectionId}-${f.id}`"
      :spec="f"
      :model-value="section.data[f.id]"
      :readonly="readonly"
      :users="members"
      :upload-url="uploadUrl"
      :image-base="imageBase"
      :collab-path="`${prefix}.data.${f.id}`"
    />

    <template v-if="panel" #panel>
      <history-panel
        v-if="panel === 'history'"
        :timeline-url="`/api/v1/pentestprojects/${projectId}/sections/${sectionId}/history-timeline/`"
        :as-of-url="(d) => `/api/v1/pentestprojects/${projectId}/history/${d}/sections/${sectionId}/`"
        :fields="fields"
        :current="section.data"
        :restore="readonly ? undefined : restoreVersion"
        @close="panel = null"
      />
      <comments-panel v-else :project-id="projectId" :comments="comments" :fields="fields" :readonly="readonly" @close="panel = null" />
    </template>
  </editor-frame>
  <div v-else-if="state.data && store.design" class="pa-8 text-center muted">This section does not exist in the design.</div>
  <div v-else class="pa-8 text-center"><v-progress-circular indeterminate /></div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, provide, ref, watch } from 'vue';
import { useRoute } from 'vue-router';
import { api } from '@/api/client';
import type { Section } from '@/api/types';
import { useProjectStore } from '@/stores/project';
import { reportingCollab as collab } from '@/collab/reporting';
import { FIELD_COLLAB, reportingFieldCollab } from '@/collab/context';
import DynamicField from '@/components/DynamicField.vue';
import StatusSelect from '@/components/StatusSelect.vue';
import CollabAvatars from '@/components/CollabAvatars.vue';
import CommentsPanel from '@/components/CommentsPanel.vue';
import HistoryPanel from '@/components/HistoryPanel.vue';
import EditorFrame from '@/components/EditorFrame.vue';

provide(FIELD_COLLAB, reportingFieldCollab());
const route = useRoute();
const store = useProjectStore();
const state = collab.state;
const projectId = computed(() => String(route.params.projectId));
const sectionId = computed(() => String(route.params.sectionId));
const prefix = computed(() => `sections.${sectionId.value}`);
const section = computed<Section | undefined>(() => state.data?.sections[sectionId.value]);
const fields = computed(() => store.design?.report_sections.find((s) => s.id === sectionId.value)?.fields);
const members = computed(() => store.project?.members ?? []);
const readonly = computed(() => !collab.canWrite);
const uploadUrl = computed(() => `/api/v1/pentestprojects/${projectId.value}/upload/`);
const imageBase = computed(() => `/api/v1/pentestprojects/${projectId.value}`);
const panel = ref<'comments' | 'history' | null>(null);
const togglePanel = (p: 'comments' | 'history') => (panel.value = panel.value === p ? null : p);
async function restoreVersion(data: Record<string, unknown>) {
  await collab.settle();
  await api('PATCH', `/api/v1/pentestprojects/${projectId.value}/sections/${sectionId.value}/`, { data });
}
const comments = computed(() => collab.commentsFor(prefix.value));
const openComments = computed(() => comments.value.filter((c) => c.status === 'open').length);

watch(prefix, (p) => collab.setAwareness(p), { immediate: true });
onBeforeUnmount(() => collab.setAwareness(null));
</script>

<style scoped>
.meta-field { width: 190px; flex: 0 0 auto; }
</style>
