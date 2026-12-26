<template>
  <div v-if="sections" class="page">
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">Report fields</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
      <v-btn size="small" variant="outlined" prepend-icon="mdi-plus" class="ml-3" @click="addSection">Section</v-btn>
    </div>
    <v-card v-for="(s, i) in sections" :key="i" class="pa-4 mb-4">
      <div class="d-flex align-center mb-3" style="gap: 8px">
        <v-text-field v-model="s.id" label="Section ID" density="compact" style="max-width: 200px" />
        <v-text-field v-model="s.label" label="Label" density="compact" />
        <v-btn icon="mdi-chevron-up" size="small" variant="text" :disabled="i === 0" @click="moveSection(i, -1)" />
        <v-btn icon="mdi-chevron-down" size="small" variant="text" :disabled="i === sections.length - 1" @click="moveSection(i, 1)" />
        <v-btn icon="mdi-delete" size="small" variant="text" @click="sections.splice(i, 1)" />
      </div>
      <field-list-editor v-model="s.fields" />
    </v-card>
  </div>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue';
import { cloneDeep } from 'lodash-es';
import type { SectionDefinition } from '@/api/types';
import { useDesignStore } from '@/stores/design';
import { useAutoSave } from '@/composables/autosave';
import SaveState from '@/components/SaveState.vue';
import FieldListEditor from '@/components/FieldListEditor.vue';

const store = useDesignStore();
const sections = ref<SectionDefinition[] | null>(null);
watch(() => store.design?.id, () => { if (store.design) sections.value = cloneDeep(store.design.report_sections); }, { immediate: true });
const save = useAutoSave(sections as import('vue').Ref<SectionDefinition[] | null>, async (s) => {
  const d = await store.save({ report_sections: s });
  return cloneDeep(d.report_sections);
}, { delay: 1500 });

function addSection() {
  let n = sections.value!.length + 1;
  while (sections.value!.some((s) => s.id === `section${n}`)) n++;
  sections.value!.push({ id: `section${n}`, label: `Section ${n}`, fields: [] });
}
function moveSection(i: number, dir: number) {
  const [x] = sections.value!.splice(i, 1);
  sections.value!.splice(i + dir, 0, x);
}
</script>
