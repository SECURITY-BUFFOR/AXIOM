<template>
  <v-card class="pa-3 mb-2" :class="{ 'opacity-70': spec.origin === 'core' }">
    <div class="d-flex align-center" style="gap: 8px">
      <v-icon :icon="ICONS[spec.type] || 'mdi-form-textbox'" size="18" class="muted" />
      <v-text-field :model-value="spec.id" label="ID" density="compact" :readonly="spec.origin === 'core' || spec.origin === 'predefined' || nested" :rules="[idRule]" style="max-width: 200px" @update:model-value="update('id', $event)" />
      <v-text-field :model-value="spec.label || ''" label="Label" density="compact" @update:model-value="update('label', $event)" />
      <v-select :model-value="spec.type" :items="TYPES" label="Type" density="compact" :readonly="spec.origin === 'core'" style="max-width: 160px" @update:model-value="changeType($event)" />
      <v-btn icon="mdi-chevron-down" size="small" variant="text" aria-label="Details" :aria-expanded="open" :class="{ 'rotate-180': open }" @click="open = !open" />
      <template v-if="!nested && !readonly">
        <v-btn icon="mdi-chevron-up" size="small" variant="text" aria-label="Move up" :disabled="!canUp" @click="emit('move', -1)" />
        <v-btn icon="mdi-chevron-down" size="small" variant="text" aria-label="Move down" :disabled="!canDown" @click="emit('move', 1)" />
        <confirm-dialog title="Delete field?" :text="`“${spec.label || spec.id}” is removed from the design.`" button-text="Delete" :action="() => emit('remove')">
          <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-delete" size="small" variant="text" aria-label="Delete field" :disabled="spec.origin === 'core'" /></template>
        </confirm-dialog>
      </template>
    </div>
    <div v-if="open" class="mt-3">
      <v-row dense>
        <v-col cols="12" md="6"><v-text-field :model-value="spec.help_text || ''" label="Help text" density="compact" @update:model-value="update('help_text', $event || null)" /></v-col>
        <v-col cols="6" md="3"><v-checkbox :model-value="spec.required ?? true" label="Required" density="compact" @update:model-value="update('required', $event)" /></v-col>
        <v-col v-if="['string', 'markdown'].includes(spec.type)" cols="6" md="3"><v-checkbox :model-value="spec.spellcheck ?? true" label="Spellcheck" density="compact" @update:model-value="update('spellcheck', $event)" /></v-col>
        <v-col v-if="['string', 'markdown', 'combobox', 'cwe', 'date', 'cvss', 'json'].includes(spec.type)" cols="12" md="6">
          <json-field v-if="typeof spec.default === 'object' && spec.default" :model-value="spec.default" label="Default" density="compact" rows="3" @update:model-value="update('default', $event)" />
          <v-textarea v-else :model-value="spec.default == null ? '' : String(spec.default)" label="Default" density="compact" rows="1" @update:model-value="update('default', $event === '' ? null : $event)" />
        </v-col>
        <v-col v-if="spec.type === 'number'" cols="12" md="6"><v-text-field :model-value="spec.default ?? ''" type="number" label="Default" density="compact" @update:model-value="update('default', $event === '' ? null : Number($event))" /></v-col>
        <v-col v-if="spec.type === 'number'" cols="6" md="3"><v-text-field :model-value="spec.minimum ?? ''" type="number" label="Minimum" density="compact" @update:model-value="update('minimum', $event === '' ? null : Number($event))" /></v-col>
        <v-col v-if="spec.type === 'number'" cols="6" md="3"><v-text-field :model-value="spec.maximum ?? ''" type="number" label="Maximum" density="compact" @update:model-value="update('maximum', $event === '' ? null : Number($event))" /></v-col>
        <v-col v-if="spec.type === 'boolean'" cols="6"><v-checkbox :model-value="!!spec.default" label="Default checked" density="compact" @update:model-value="update('default', $event)" /></v-col>
        <v-col v-if="spec.type === 'string'" cols="12" md="6"><v-text-field :model-value="spec.pattern || ''" label="Validation regex" density="compact" class="mono" @update:model-value="update('pattern', $event || null)" /></v-col>
        <v-col v-if="spec.type === 'cvss'" cols="12" md="6"><v-select :model-value="spec.cvss_version || null" :items="[{ title: 'Any', value: null }, 'CVSS:4.0', 'CVSS:3.1', 'CVSS:3.0']" label="CVSS version" density="compact" @update:model-value="update('cvss_version', $event)" /></v-col>
        <v-col v-if="spec.type === 'combobox'" cols="12"><v-combobox :model-value="spec.suggestions || []" label="Suggestions" multiple chips closable-chips density="compact" @update:model-value="update('suggestions', $event)" /></v-col>
        <v-col v-if="spec.type === 'enum'" cols="12">
          <div class="text-caption muted mb-1">Choices (value = label)</div>
          <div v-for="(c, i) in spec.choices || []" :key="i" class="d-flex mb-1" style="gap: 8px">
            <v-text-field :model-value="c.value" label="Value" density="compact" @update:model-value="setChoice(i, 'value', $event)" />
            <v-text-field :model-value="c.label || ''" label="Label" density="compact" @update:model-value="setChoice(i, 'label', $event)" />
            <v-btn v-if="!readonly" icon="mdi-delete" size="small" variant="text" aria-label="Remove choice" @click="removeChoice(i)" />
          </div>
          <v-btn v-if="!readonly" size="small" variant="outlined" prepend-icon="mdi-plus" @click="addChoice">Choice</v-btn>
          <v-select :model-value="spec.default ?? null" :items="(spec.choices || []).map((c) => ({ title: c.label || c.value, value: c.value }))" label="Default" density="compact" :clearable="!readonly" class="mt-2" @update:model-value="update('default', $event)" />
        </v-col>
        <v-col v-if="spec.type === 'json'" cols="12"><json-field :model-value="spec.schema ?? null" label="JSON schema" density="compact" rows="3" @update:model-value="update('schema', $event)" /></v-col>
        <v-col v-if="spec.type === 'object'" cols="12">
          <div class="text-caption muted mb-1">Properties</div>
          <field-list-editor :model-value="spec.properties || []" nested :readonly="readonly" @update:model-value="update('properties', $event)" />
        </v-col>
        <v-col v-if="spec.type === 'list'" cols="12">
          <div class="text-caption muted mb-1">Item</div>
          <field-spec-editor :spec="spec.items || { id: '', type: 'string', label: 'Item' }" nested :readonly="readonly" @update:spec="update('items', $event)" />
        </v-col>
      </v-row>
    </div>
  </v-card>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import type { FieldSpec } from '@/api/types';
import ConfirmDialog from './ConfirmDialog.vue';
import FieldListEditor from './FieldListEditor.vue';
import JsonField from './JsonField.vue';

const props = defineProps<{ spec: FieldSpec; nested?: boolean; readonly?: boolean; canUp?: boolean; canDown?: boolean }>();
const emit = defineEmits<{ (e: 'update:spec', v: FieldSpec): void; (e: 'remove'): void; (e: 'move', dir: number): void }>();
const open = ref(false);
const TYPES = ['string', 'markdown', 'cvss', 'cwe', 'date', 'number', 'boolean', 'enum', 'combobox', 'user', 'json', 'object', 'list'];
const ICONS: Record<string, string> = { string: 'mdi-form-textbox', markdown: 'mdi-language-markdown', cvss: 'mdi-gauge', cwe: 'mdi-bug', date: 'mdi-calendar', number: 'mdi-numeric', boolean: 'mdi-checkbox-marked-outline', enum: 'mdi-format-list-bulleted', combobox: 'mdi-form-dropdown', user: 'mdi-account', json: 'mdi-code-json', object: 'mdi-code-braces', list: 'mdi-view-list' };
const idRule = (v: string) => /^[a-zA-Z_][a-zA-Z0-9_-]*$/.test(v) || 'letters, digits, _ and -';
const canUp = computed(() => props.canUp ?? true);
const canDown = computed(() => props.canDown ?? true);

function update(key: keyof FieldSpec, value: unknown) {
  emit('update:spec', { ...props.spec, [key]: value } as FieldSpec);
}
function changeType(type: FieldSpec['type']) {
  const next: FieldSpec = { id: props.spec.id, type, label: props.spec.label, help_text: props.spec.help_text, origin: props.spec.origin, required: props.spec.required };
  if (type === 'object') next.properties = [];
  if (type === 'list') next.items = { id: '', type: 'string', label: 'Item' };
  if (type === 'enum') next.choices = [];
  if (type === 'boolean') next.default = false;
  emit('update:spec', next);
}
function setChoice(i: number, key: 'value' | 'label', v: string) {
  const choices = (props.spec.choices || []).map((c, j) => (j === i ? { ...c, [key]: v } : c));
  update('choices', choices);
}
function addChoice() {
  update('choices', [...(props.spec.choices || []), { value: '', label: '' }]);
}
function removeChoice(i: number) {
  update('choices', (props.spec.choices || []).filter((_, j) => j !== i));
}
</script>

<style scoped>
.rotate-180 { transform: rotate(180deg); }
.opacity-70 { opacity: 0.85; }
</style>
