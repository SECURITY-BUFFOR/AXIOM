<template>
  <v-tooltip location="bottom" theme="dark">
    <template #activator="{ props: p }">
      <div v-bind="{ ...p, ...$attrs }" class="sev-strip" role="img" :aria-label="summary">
        <span class="sev-strip-total">{{ counts.total }} {{ counts.total === 1 ? 'finding' : 'findings' }}</span>
        <span v-for="l in present" :key="l" class="sev-badge sev-strip-count" :class="`sev-bg-${l}`">{{ counts[l] }}</span>
      </div>
    </template>
    {{ summary }}
  </v-tooltip>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { LEVELS, LEVEL_LABELS, type Level } from '@/util/cvss';

defineOptions({ inheritAttrs: false });

// Findings per severity, most severe first: the project's risk profile at a glance.
const props = defineProps<{ counts: Record<Level, number> & { total: number } }>();
const present = computed(() => LEVELS.filter((l) => props.counts[l] > 0));
const summary = computed(() => LEVELS.filter((l) => props.counts[l]).map((l) => `${props.counts[l]} ${LEVEL_LABELS[l].toLowerCase()}`).join(', '));
</script>

<style scoped>
.sev-strip { display: flex; align-items: center; }
.sev-strip-total { font: 16px/24px var(--ax-machine); white-space: nowrap; margin-right: 10px; color: #c0c0c0; }
.sev-strip-count { min-width: 26px; }
</style>
