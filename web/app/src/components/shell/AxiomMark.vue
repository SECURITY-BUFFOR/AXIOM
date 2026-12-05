<template>
  <svg :width="size" :height="size" viewBox="0 0 64 64" aria-hidden="true" class="axiom-mark">
    <rect width="64" height="64" rx="14" fill="rgb(var(--v-theme-primary))" />
    <path d="M14 48 32 14l18 34h-8l-10-20-10 20z" fill="rgb(var(--v-theme-on-primary))" />
    <rect x="24" y="40" width="16" height="6" rx="2" fill="rgb(var(--v-theme-on-primary))" />
  </svg>
</template>

<script setup lang="ts">
withDefaults(defineProps<{ size?: number }>(), { size: 24 });
</script>
