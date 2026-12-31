<template>
  <!-- eslint-disable-next-line vue/no-v-html -->
  <div class="markdown-preview text-body-2" v-html="html" />
</template>

<script setup lang="ts">
// One message, so only the one that is being written is rendered again and again.
import { computed } from 'vue';
import { renderMarkdown } from '@/util/markdown';

const props = defineProps<{ text: string }>();
const html = computed(() => renderMarkdown(props.text));
</script>
