<template>
  <v-form v-if="sections" class="page" :readonly="store.readonly" @submit.prevent>
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">Report fields</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
      <v-btn v-if="!store.readonly" size="small" variant="outlined" prepend-icon="mdi-plus" class="ml-3" @click="addSection">Section</v-btn>
    </div>
    <v-card v-for="(s, i) in sections" :key="i" class="pa-4 mb-4">
      <div class="d-flex align-center mb-3" style="gap: 8px">
        <v-text-field v-model="s.id" label="Section ID" density="compact" style="max-width: 200px" />
        <v-text-field v-model="s.label" label="Label" density="compact" />
        <template v-if="!store.readonly">
          <v-btn icon="mdi-chevron-up" size="small" variant="text" aria-label="Move up" :disabled="i === 0" @click="moveSection(i, -1)" />
          <v-btn icon="mdi-chevron-down" size="small" variant="text" aria-label="Move down" :disabled="i === sections.length - 1" @click="moveSection(i, 1)" />
          <confirm-dialog title="Delete section?" :text="`“${s.label || s.id}” and its ${s.fields.length} fields are removed from the design.`" button-text="Delete" :action="() => void sections!.splice(i, 1)">
            <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-delete" size="small" variant="text" aria-label="Delete section" /></template>
          </confirm-dialog>
        </template>
      </div>
      <field-list-editor v-model="s.fields" :readonly="store.readonly" />
    </v-card>
  </v-form>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useDesignStore } from '@/stores/design';
import { useDesignForm } from '@/composables/designForm';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import SaveState from '@/components/SaveState.vue';
import FieldListEditor from '@/components/FieldListEditor.vue';

const store = useDesignStore();
const { form, save } = useDesignForm(['report_sections'], 1500);
const sections = computed(() => form.value?.report_sections);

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
