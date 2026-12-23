<template>
  <div v-if="form" class="page">
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">Finding fields</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
    </div>
    <v-card class="pa-4 mb-4">
      <div class="ax-h3 mb-4">Ordering</div>
      <div v-for="(o, i) in form.finding_ordering" :key="i" class="d-flex align-center mb-3" style="gap: 8px">
        <v-select v-model="o.field" :items="fieldIds" label="Field" density="compact" />
        <v-select v-model="o.order" :items="['asc', 'desc']" label="Order" density="compact" style="max-width: 140px" />
        <v-btn icon="mdi-delete" size="small" variant="text" @click="form.finding_ordering.splice(i, 1)" />
      </div>
      <v-btn size="small" variant="outlined" prepend-icon="mdi-plus" @click="form.finding_ordering.push({ field: fieldIds[0], order: 'asc' })">Sort key</v-btn>
      <v-select :model-value="form.finding_grouping?.[0]?.field ?? null" :items="fieldIds" label="Group findings by" density="compact" clearable class="mt-4" style="max-width: 320px" @update:model-value="form.finding_grouping = $event ? [{ field: $event, order: 'asc' }] : null" />
    </v-card>
    <field-list-editor v-model="form.finding_fields" />
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { cloneDeep } from 'lodash-es';
import type { Design } from '@/api/types';
import { useDesignStore } from '@/stores/design';
import { useAutoSave } from '@/composables/autosave';
import SaveState from '@/components/SaveState.vue';
import FieldListEditor from '@/components/FieldListEditor.vue';

type Form = Pick<Design, 'finding_fields' | 'finding_ordering' | 'finding_grouping'>;
const store = useDesignStore();
const form = ref<Form | null>(null);
const pick = (d: Design): Form => cloneDeep({ finding_fields: d.finding_fields, finding_ordering: d.finding_ordering, finding_grouping: d.finding_grouping });
watch(() => store.design?.id, () => { if (store.design) form.value = pick(store.design); }, { immediate: true });
const fieldIds = computed(() => (form.value?.finding_fields || []).map((f) => f.id));
const save = useAutoSave(form, async (f) => pick(await store.save(f)), { delay: 1500 });
</script>
