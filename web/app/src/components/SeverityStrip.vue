<template>
  <v-tooltip location="bottom">
    <template #activator="{ props: p }">
      <div v-bind="p" class="sev-strip" role="img" :aria-label="summary">
        <div class="sev-strip-bar">
          <span v-for="l in present" :key="l" :class="`sev-bg-${l}`" :style="{ flexGrow: counts[l] }" />
        </div>
        <span class="sev-strip-total">{{ counts.total }} {{ counts.total === 1 ? 'finding' : 'findings' }}</span>
      </div>
    </template>
    <div class="sev-strip-legend">
      <div v-for="l in LEVELS" :key="l" class="d-flex align-center" style="gap: 8px">
        <span class="sev-dot" :class="`sev-bg-${l}`" />
        <span style="min-width: 64px">{{ LEVEL_LABELS[l] }}</span>
        <span class="mono">{{ counts[l] }}</span>
      </div>
    </div>
  </v-tooltip>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { LEVELS, LEVEL_LABELS, type Level } from '@/util/cvss';

// Distribution of findings by severity: the project's risk profile at a glance.
const props = defineProps<{ counts: Record<Level, number> & { total: number } }>();
const present = computed(() => LEVELS.filter((l) => props.counts[l] > 0));
const summary = computed(() => LEVELS.filter((l) => props.counts[l]).map((l) => `${props.counts[l]} ${LEVEL_LABELS[l].toLowerCase()}`).join(', '));
</script>

<style scoped>
.sev-strip { display: flex; align-items: center; gap: 10px; }
.sev-strip-bar { display: flex; gap: 2px; width: 120px; height: 8px; }
.sev-strip-bar > span { flex-basis: 0; border-radius: 2px; min-width: 4px; }
.sev-strip-total { font-size: 13px; color: rgba(var(--v-theme-on-surface), 0.64); white-space: nowrap; }
.sev-strip-legend { display: grid; gap: 4px; font-size: 13px; padding: 2px 0; }
</style>
