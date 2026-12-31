<template>
  <v-alert type="warning" density="compact" variant="tonal" class="ma-2" icon="mdi-lock-outline">
    {{ refused.locked ? `${refused.message} You can change the ${what} as soon as they leave it.` : `You can look at this ${what}, but not change it.` }}
  </v-alert>
</template>

<script setup lang="ts">
// Says why a design or template cannot be changed right now.
defineProps<{ refused: { locked: boolean; message: string }; what: string }>();
</script>
