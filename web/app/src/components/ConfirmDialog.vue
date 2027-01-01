<template>
  <v-dialog v-model="open" max-width="440">
    <template #activator="{ props: p }">
      <slot name="activator" v-bind="{ props: p }" />
    </template>
    <v-card>
      <v-card-title>{{ title }}</v-card-title>
      <v-card-text>
        <p v-if="text">{{ text }}</p>
        <v-text-field v-if="confirmInput" v-model="typed" :label="`Type “${confirmInput}” to confirm`" class="mt-3" autofocus />
      </v-card-text>
      <v-card-actions>
        <v-spacer />
        <v-btn variant="text" @click="open = false">Cancel</v-btn>
        <v-btn variant="flat" :color="color || 'error'" :disabled="confirmInput ? typed !== confirmInput : false" :loading="busy" @click="confirm">{{ buttonText || 'Confirm' }}</v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue';
import { useToastStore } from '@/stores/toast';

const props = defineProps<{ title: string; text?: string; buttonText?: string; color?: string; confirmInput?: string; action: () => Promise<unknown> | unknown }>();
const toast = useToastStore();
const open = ref(false);
const busy = ref(false);
const typed = ref('');
watch(open, () => (typed.value = ''));
async function confirm() {
  if (busy.value) return;
  busy.value = true;
  try {
    await props.action();
    open.value = false;
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
</script>
