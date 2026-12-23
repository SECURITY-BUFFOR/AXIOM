<template>
  <div>
    <field-spec-editor
      v-for="(f, i) in modelValue"
      :key="i"
      :spec="f"
      :nested="nested"
      :readonly="readonly"
      :can-up="i > 0"
      :can-down="i < modelValue.length - 1"
      @update:spec="set(i, $event)"
      @remove="remove(i)"
      @move="move(i, $event)"
    />
    <v-btn v-if="!readonly" size="small" variant="outlined" prepend-icon="mdi-plus" class="mt-1" @click="add">Field</v-btn>
  </div>
</template>

<script setup lang="ts">
import type { FieldSpec } from '@/api/types';
import FieldSpecEditor from './FieldSpecEditor.vue';

const props = defineProps<{ modelValue: FieldSpec[]; nested?: boolean; readonly?: boolean }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: FieldSpec[]): void }>();

function set(i: number, v: FieldSpec) {
  const next = [...props.modelValue];
  next[i] = v;
  emit('update:modelValue', next);
}
function remove(i: number) {
  emit('update:modelValue', props.modelValue.filter((_, j) => j !== i));
}
function move(i: number, dir: number) {
  const next = [...props.modelValue];
  const [x] = next.splice(i, 1);
  next.splice(i + dir, 0, x);
  emit('update:modelValue', next);
}
function add() {
  let n = props.modelValue.length + 1;
  while (props.modelValue.some((f) => f.id === `field${n}`)) n++;
  emit('update:modelValue', [...props.modelValue, { id: `field${n}`, type: 'string', label: `Field ${n}`, origin: 'custom', required: true, default: null }]);
}
</script>
