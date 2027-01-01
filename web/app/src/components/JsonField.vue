<template>
  <v-textarea class="code-editor" :model-value="text" :error-messages="error" @update:model-value="typed" />
</template>

<script setup lang="ts">
// A value that is edited as JSON. The text stays as somebody types it, and the value follows whenever it can be read.
import { ref, watch } from 'vue';
import { isEqual } from 'lodash-es';

const props = defineProps<{ modelValue: unknown }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: unknown): void; (e: 'valid', v: boolean): void }>();

const textOf = (v: unknown) => (v == null ? '' : JSON.stringify(v, null, 2));
/** The value that the text stands for. */
let own = props.modelValue;
const text = ref(textOf(own));
const error = ref('');

watch(() => props.modelValue, (v) => {
  if (isEqual(v, own)) return;
  own = v;
  text.value = textOf(v);
  error.value = '';
});
function typed(v: string) {
  text.value = v;
  try {
    own = v.trim() ? JSON.parse(v) : null;
    error.value = '';
    emit('update:modelValue', own);
  } catch (e) {
    error.value = `Not valid JSON: ${(e as Error).message}`;
  }
  emit('valid', !error.value);
}
</script>
