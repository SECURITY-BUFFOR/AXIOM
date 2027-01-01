<template>
  <div class="page page-narrow">
    <div class="d-flex align-center mb-4" style="gap: 16px">
      <axiom-mark :size="40" />
      <h1 class="ax-h1">About AXIOM</h1>
    </div>
    <p class="mb-6" style="max-width: 72ch">AXIOM is a platform for writing pentest reports: in Markdown, designed in HTML, delivered as PDF.</p>
    <v-card>
      <v-list lines="two" class="py-0">
        <template v-for="(link, i) in LINKS" :key="link.href">
          <v-divider v-if="i" />
          <v-list-item :href="link.href" target="_blank" rel="noopener noreferrer" :title="link.title" :subtitle="link.text" :prepend-icon="link.icon" append-icon="mdi-open-in-new" />
        </template>
      </v-list>
    </v-card>
  </div>
</template>

<script setup lang="ts">
import AxiomMark from '@/components/shell/AxiomMark.vue';

const LINKS = [
  { title: 'Documentation', text: 'How to install and use AXIOM', icon: 'mdi-book-open-page-variant-outline', href: 'https://axiom.securitybuffor.com/docs/' },
  { title: 'SECURITY-BUFFOR', text: 'The company behind AXIOM: securitybuffor.com', icon: 'mdi-web', href: 'https://securitybuffor.com/' },
  { title: 'About the creator', text: 'Who made AXIOM', icon: 'mdi-account-outline', href: 'https://securitybuffor.com/about/' },
];
</script>
