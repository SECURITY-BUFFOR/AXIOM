<template>
  <auth-frame title="Page not found" :on="false">
    <p class="mb-6">Nothing is at this address. It may have been moved or deleted, or the link may be wrong.</p>
    <v-btn color="primary" :to="{ name: 'projects' }">Back to projects</v-btn>
  </auth-frame>
</template>

<script setup lang="ts">
import AuthFrame from '@/components/shell/AuthFrame.vue';
</script>
