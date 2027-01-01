<template>
  <v-form v-if="form" class="page" :readonly="store.readonly" @submit.prevent>
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">Finding fields</h1>
      <v-spacer />
      <save-state :state="save.state.value" />
    </div>
    <v-card class="pa-4 mb-4">
      <div class="ax-h3 mb-4">Ordering</div>
      <div v-for="(o, i) in form.finding_ordering" :key="i" class="d-flex align-center mb-3" style="gap: 8px">
        <v-select v-model="o.field" :items="fieldIds" label="Field" density="compact" />
        <v-select v-model="o.order" :items="ORDERS" label="Order" density="compact" style="max-width: 140px" />
        <v-btn v-if="!store.readonly" icon="mdi-delete" size="small" variant="text" aria-label="Remove sort key" @click="form.finding_ordering.splice(i, 1)" />
      </div>
      <v-btn v-if="!store.readonly" size="small" variant="outlined" prepend-icon="mdi-plus" @click="form.finding_ordering.push({ field: fieldIds[0], order: 'asc' })">Sort key</v-btn>
      <div class="d-flex mt-4" style="gap: 8px; max-width: 480px">
        <v-select :model-value="form.finding_grouping?.[0]?.field ?? null" :items="fieldIds" label="Group findings by" density="compact" :clearable="!store.readonly" @update:model-value="groupBy" />
        <v-select v-if="form.finding_grouping?.[0]" v-model="form.finding_grouping[0].order" :items="ORDERS" label="Order of the groups" density="compact" style="max-width: 180px" />
      </div>
    </v-card>
    <field-list-editor v-model="form.finding_fields" :readonly="store.readonly" />
  </v-form>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useDesignStore } from '@/stores/design';
import { useDesignForm } from '@/composables/designForm';
import SaveState from '@/components/SaveState.vue';
import FieldListEditor from '@/components/FieldListEditor.vue';

const ORDERS = ['asc', 'desc'];
const store = useDesignStore();
const { form, save } = useDesignForm(['finding_fields', 'finding_ordering', 'finding_grouping'], 1500);
const fieldIds = computed(() => (form.value?.finding_fields || []).map((f) => f.id));
/** The most severe findings come first unless somebody wants it the other way round. */
function groupBy(field: string | null) {
  const severity = form.value!.finding_fields.some((f) => f.id === field && f.type === 'cvss');
  form.value!.finding_grouping = field ? [{ field, order: severity ? 'desc' : 'asc' }] : null;
}
</script>
