<template>
  <v-container class="fill-height">
    <v-row justify="center" align="center">
      <v-col cols="12" md="6" class="text-center">
        <v-icon icon="mdi-compass-off" size="64" class="mb-4 muted" />
        <div class="text-h5 mb-2">Page not found</div>
        <v-btn color="primary" :to="{ name: 'projects' }">Back to projects</v-btn>
      </v-col>
    </v-row>
  </v-container>
</template>
