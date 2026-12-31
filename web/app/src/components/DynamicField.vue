<template>
  <div class="dynamic-field mb-4">
    <!-- string -->
    <v-text-field v-if="spec.type === 'string' && !multiline" v-todo-highlight :model-value="str" :label="label" :readonly="readonly" :hint="spec.help_text || undefined" persistent-hint @update:model-value="setText($event)" />
    <v-textarea v-else-if="spec.type === 'string'" v-todo-highlight :model-value="str" :label="label" :readonly="readonly" rows="2" :hint="spec.help_text || undefined" persistent-hint @update:model-value="setText($event)" />

    <!-- markdown -->
    <markdown-field v-else-if="spec.type === 'markdown'" :model-value="str" :label="label" :help-text="spec.help_text" :readonly="readonly" :upload-url="uploadUrl" :image-base="imageBase" :rows="12" :collab-path="collabPath" @update:model-value="set($event)" />

    <!-- cvss -->
    <div v-else-if="spec.type === 'cvss'">
      <v-text-field class="mono-input" :model-value="str" :label="label" :readonly="readonly" :hint="spec.help_text || undefined" persistent-hint :placeholder="`${spec.cvss_version === 'CVSS:4.0' ? 'CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N' : `${spec.cvss_version || 'CVSS:3.1'}/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H`} or n/a`" :error-messages="cvssError" @update:model-value="set($event)">
        <template #append-inner>
          <span v-if="score !== null" class="d-inline-flex align-center text-no-wrap" style="gap: 6px"><span class="sev-badge" :class="`sev-bg-${level}`">{{ score.toFixed(1) }}</span><span class="ax-meta">{{ capitalize(level) }}</span></span>
        </template>
      </v-text-field>
    </div>

    <!-- cwe -->
    <v-autocomplete
      v-else-if="spec.type === 'cwe'"
      :model-value="str || null"
      :items="cweItems"
      :label="label"
      :readonly="readonly"
      placeholder="CWE-79"
      :hint="spec.help_text || undefined"
      persistent-hint
      :clearable="!readonly"
      @focus="loadCwes()"
      @update:model-value="set($event || null)"
    />

    <!-- date -->
    <v-text-field v-else-if="spec.type === 'date'" :model-value="str" type="date" :label="label" :readonly="readonly" :hint="spec.help_text || undefined" persistent-hint @update:model-value="set($event || null)" />

    <!-- number -->
    <v-text-field v-else-if="spec.type === 'number'" :model-value="value ?? ''" type="number" :label="label" :readonly="readonly" :min="spec.minimum ?? undefined" :max="spec.maximum ?? undefined" :hint="spec.help_text || undefined" persistent-hint @update:model-value="setNumber($event)" />

    <!-- boolean -->
    <v-checkbox v-else-if="spec.type === 'boolean'" :model-value="!!value" :label="label" :readonly="readonly" :hint="spec.help_text || undefined" persistent-hint density="compact" @update:model-value="set($event)" />

    <!-- enum -->
    <v-select v-else-if="spec.type === 'enum'" :model-value="value ?? null" :items="enumItems" item-title="label" item-value="value" :label="label" :readonly="readonly" :clearable="!readonly" :hint="spec.help_text || undefined" persistent-hint @update:model-value="set($event)" />

    <!-- combobox -->
    <v-combobox v-else-if="spec.type === 'combobox'" :model-value="str" :items="spec.suggestions || []" :label="label" :readonly="readonly" :hint="spec.help_text || undefined" persistent-hint @update:model-value="set($event)" />

    <!-- user -->
    <v-select v-else-if="spec.type === 'user'" :model-value="value ?? null" :items="users" item-title="name" item-value="id" :label="label" :readonly="readonly" :clearable="!readonly" :hint="spec.help_text || undefined" persistent-hint @update:model-value="set($event)" />

    <!-- json -->
    <json-field v-else-if="spec.type === 'json' && value != null && typeof value !== 'string'" :model-value="value" :label="label" :readonly="readonly" rows="4" :hint="spec.help_text || undefined" persistent-hint @update:model-value="set($event)" />
    <v-textarea v-else-if="spec.type === 'json'" :model-value="str" class="code-editor" :label="label" :readonly="readonly" rows="4" :hint="spec.help_text || undefined" persistent-hint :error-messages="jsonError" @update:model-value="setText($event)" />

    <!-- object -->
    <div v-else-if="spec.type === 'object'">
      <div class="text-subtitle-2 mb-1">{{ label }}</div>
      <div class="field-group">
        <dynamic-field v-for="p in spec.properties || []" :key="p.id" :spec="p" :model-value="objValue[p.id]" :readonly="readonly" :users="users" :upload-url="uploadUrl" :image-base="imageBase" :collab-path="childPath(p.id)" @update:model-value="setProp(p.id, $event)" />
      </div>
    </div>

    <!-- list -->
    <div v-else-if="spec.type === 'list'">
      <div class="d-flex align-center mb-1">
        <span class="text-subtitle-2">{{ label }}</span>
        <v-spacer />
        <v-btn v-if="!readonly" size="x-small" variant="outlined" prepend-icon="mdi-plus" @click="addItem">Add</v-btn>
      </div>
      <div class="field-group">
        <div v-for="(item, i) in listValue" :key="i" class="d-flex align-start" style="gap: 8px">
          <div class="flex-grow-1">
            <!-- A new field after entries moved: the old one could undo into another entry. -->
            <dynamic-field v-if="spec.items" :key="moves" :spec="{ ...spec.items, label: `${label} ${i + 1}` }" :model-value="item" :readonly="readonly" :users="users" :upload-url="uploadUrl" :image-base="imageBase" :collab-path="childPath(`[${i}]`)" @update:model-value="setItem(i, $event)" />
          </div>
          <div v-if="!readonly" class="d-flex pt-2">
            <v-btn size="x-small" variant="text" icon="mdi-chevron-up" aria-label="Move up" :disabled="i === 0" @click="moveItem(i, -1)" />
            <v-btn size="x-small" variant="text" icon="mdi-chevron-down" aria-label="Move down" :disabled="i === listValue.length - 1" @click="moveItem(i, 1)" />
            <v-btn size="x-small" variant="text" icon="mdi-delete-outline" aria-label="Remove" @click="removeItem(i)" />
          </div>
        </div>
        <div v-if="!listValue.length" class="text-caption muted">No items</div>
      </div>
    </div>

    <v-alert v-else type="warning" density="compact" variant="tonal">Unsupported field type "{{ spec.type }}"</v-alert>
  </div>
</template>

<script setup lang="ts">
import { computed, inject, onMounted, ref } from 'vue';
import { FIELD_COLLAB } from '@/collab/context';
import type { FieldSpec, UserShort } from '@/api/types';
import MarkdownField from './MarkdownField.vue';
import JsonField from './JsonField.vue';
import { finalScoreOf, ratingForScore, vectorFitsField } from '@/util/cvss';
import { vTodoHighlight } from '@/util/todoHighlight';
import { cweItems, loadCwes } from '@/util/cwe';

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

const props = defineProps<{
  spec: FieldSpec;
  modelValue: unknown;
  readonly?: boolean;
  users?: UserShort[];
  uploadUrl?: string;
  imageBase?: string;
  /** Path of this value in a collaboration session; edits then go to the session directly. */
  collabPath?: string;
}>();
const emit = defineEmits<{ (e: 'update:modelValue', v: unknown): void }>();

const value = computed(() => props.modelValue);
const str = computed(() => (props.modelValue == null ? '' : String(props.modelValue)));
const label = computed(() => props.spec.label || props.spec.id);
const multiline = computed(() => (props.spec.default != null && String(props.spec.default).includes('\n')) || str.value.includes('\n'));
const enumItems = computed(() => (props.spec.choices || []).map((c) => ({ value: c.value, label: c.label || c.value })));
const objValue = computed(() => (props.modelValue && typeof props.modelValue === 'object' && !Array.isArray(props.modelValue) ? (props.modelValue as Record<string, unknown>) : {}));
const listValue = computed(() => (Array.isArray(props.modelValue) ? (props.modelValue as unknown[]) : []));
const score = computed(() => (props.spec.type === 'cvss' ? finalScoreOf(str.value) : null));
const level = computed(() => ratingForScore(score.value));
const cvssError = computed(() => (vectorFitsField(str.value, props.spec.cvss_version) ? [] : [`Not a valid vector${props.spec.cvss_version ? ` of ${props.spec.cvss_version}` : ''}`]));
const jsonError = computed(() => {
  if (props.spec.type !== 'json' || !str.value.trim()) return [];
  try {
    JSON.parse(str.value);
    return [];
  } catch (e) {
    return [(e as Error).message];
  }
});

const collab = inject(FIELD_COLLAB, null);
const live = computed(() => !!collab && !!props.collabPath);
const childPath = (key: string) => (props.collabPath ? `${props.collabPath}.${key}` : undefined);

function set(v: unknown) {
  if (live.value) collab!.updateKey(props.collabPath!, v, { updateAwareness: true });
  else emit('update:modelValue', v);
}
/** Text inputs: send minimal text changes so concurrent edits merge. */
function setText(v: string | null) {
  if (live.value) collab!.setText(props.collabPath!, v ?? '');
  else emit('update:modelValue', v);
}
function setNumber(v: string) {
  set(v === '' ? null : Number(v));
}
function setProp(id: string, v: unknown) {
  // In a session the child already wrote its own path.
  if (!live.value) set({ ...objValue.value, [id]: v });
}
function defaultFor(spec: FieldSpec | undefined): unknown {
  if (!spec) return null;
  if (spec.default !== undefined) return spec.default;
  if (spec.type === 'object') return Object.fromEntries((spec.properties || []).map((p) => [p.id, defaultFor(p)]));
  if (spec.type === 'list') return [];
  if (spec.type === 'boolean') return false;
  return null;
}
function addItem() {
  set([...listValue.value, defaultFor(props.spec.items)]);
}
function setItem(i: number, v: unknown) {
  if (live.value) return;
  const next = [...listValue.value];
  next[i] = v;
  set(next);
}
/** Goes up when entries got other numbers. */
const moves = ref(0);
/** `order` has the old numbers of the entries in their new order. */
function rearrange(order: number[]) {
  const next = order.map((old) => listValue.value[old]);
  // Tells the server where the entries are now, so comments on them follow.
  const sort = listValue.value.map((_, old) => ({ id: old, order: order.includes(old) ? order.indexOf(old) : null }));
  if (live.value) collab!.updateKey(props.collabPath!, next, { sort, updateAwareness: true });
  else set(next);
  moves.value++;
}
function removeItem(i: number) {
  rearrange([...listValue.value.keys()].filter((old) => old !== i));
}
function moveItem(i: number, dir: number) {
  const order = [...listValue.value.keys()];
  order.splice(i + dir, 0, ...order.splice(i, 1));
  rearrange(order);
}

onMounted(() => {
  if (props.spec.type === 'cwe') void loadCwes();
});
</script>

<style scoped>
.mono-input :deep(input) { font-family: var(--ax-mono); font-size: 13px; }
</style>
