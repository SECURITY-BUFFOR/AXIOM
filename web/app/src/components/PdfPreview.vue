<template>
  <div class="pdf-preview">
    <div class="pp-bar">
      <v-btn size="small" variant="tonal" prepend-icon="mdi-refresh" :loading="loading" @click="emit('refresh')">Refresh</v-btn>
      <v-switch v-if="autoToggle" :model-value="auto" label="Auto" density="compact" hide-details class="pp-auto" @update:model-value="emit('update:auto', !!$event)" />
      <span v-if="timing" class="ax-meta">{{ timing }}</span>
      <v-spacer />
      <button v-if="messages.length" type="button" class="pp-summary" :aria-expanded="showMessages" @click="showMessages = !showMessages">
        <span v-if="errors.length" class="pp-count pp-count--error"><v-icon icon="mdi-alert-circle" size="15" />{{ errors.length }}</span>
        <span v-if="warnings.length" class="pp-count pp-count--warning"><v-icon icon="mdi-alert" size="15" />{{ warnings.length }}</span>
        <span v-if="infos.length" class="pp-count"><v-icon icon="mdi-information-outline" size="15" />{{ infos.length }}</span>
        <v-icon :icon="showMessages ? 'mdi-chevron-up' : 'mdi-chevron-down'" size="16" />
      </button>
      <span v-else-if="url" class="ax-meta d-inline-flex align-center" style="gap: 4px"><v-icon icon="mdi-check-circle-outline" size="15" color="success" />No problems</span>
    </div>
    <div v-if="showMessages && messages.length" class="pp-messages">
      <div v-for="(m, i) in messages" :key="i" class="pp-msg" :class="`pp-msg--${m.level}`">
        <v-icon :icon="m.level === 'error' ? 'mdi-alert-circle' : m.level === 'warning' ? 'mdi-alert' : 'mdi-information-outline'" size="16" class="pp-msg-icon" />
        <div style="min-width: 0">
          <div class="pp-msg-title">{{ m.message }}<span v-if="m.location?.name" class="ax-meta"> in {{ m.location.type }} “{{ m.location.name }}”</span></div>
          <pre v-if="m.details" class="pp-msg-details">{{ m.details }}</pre>
        </div>
      </div>
    </div>
    <div class="pp-doc">
      <iframe v-if="url" :src="url" title="PDF preview" />
      <div v-else class="pp-empty">
        <v-progress-circular v-if="loading" indeterminate size="28" />
        <span v-else>{{ errors.length ? 'The template has errors; fix them to see the PDF.' : 'No preview yet.' }}</span>
      </div>
      <div v-if="loading && url" class="pp-loading"><v-progress-linear indeterminate color="primary" height="2" /></div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import type { CheckMessage } from '@/api/types';

const props = defineProps<{ pdf: string | null; messages: CheckMessage[]; loading: boolean; timings?: Record<string, number> | null; auto?: boolean; /** Show the auto-refresh switch (v-model:auto). */ autoToggle?: boolean }>();
const emit = defineEmits<{ (e: 'refresh'): void; (e: 'update:auto', v: boolean): void }>();
const url = ref<string | null>(null);
const showMessages = ref(false);
const errors = computed(() => props.messages.filter((m) => m.level === 'error'));
const warnings = computed(() => props.messages.filter((m) => m.level === 'warning'));
const infos = computed(() => props.messages.filter((m) => m.level !== 'error' && m.level !== 'warning'));
const timing = computed(() => (props.timings?.total ? `Rendered in ${props.timings.total.toFixed(1)} s` : ''));
// Errors open the list; a clean render closes it.
watch(errors, (e) => {
  if (e.length) showMessages.value = true;
});

function revoke() {
  if (url.value) URL.revokeObjectURL(url.value.split('#')[0]);
  url.value = null;
}
watch(
  () => props.pdf,
  (b64) => {
    if (!b64) return;
    revoke();
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    url.value = URL.createObjectURL(new Blob([bytes], { type: 'application/pdf' })) + '#toolbar=0&view=FitH';
  },
  { immediate: true },
);
onBeforeUnmount(revoke);
</script>

<style scoped>
.pdf-preview { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.pp-bar { display: flex; align-items: center; gap: 12px; padding: 6px 12px; min-height: 44px; border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); flex-shrink: 0; }
.pp-auto { flex: none; }
.pp-auto :deep(.v-label) { font-size: 13px; }
.pp-summary { display: inline-flex; align-items: center; gap: 10px; border: 0; background: none; cursor: pointer; padding: 4px 6px; border-radius: var(--ax-radius-sm); color: inherit; font: 500 13px var(--ax-font); }
.pp-summary:hover { background: var(--ax-hover); }
.pp-count { display: inline-flex; align-items: center; gap: 3px; }
.pp-count--error { color: rgb(var(--v-theme-error)); }
.pp-count--warning { color: rgb(var(--v-theme-warning)); }
.pp-messages { max-height: 32%; overflow-y: auto; border-bottom: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); flex-shrink: 0; }
.pp-msg { display: flex; gap: 10px; padding: 8px 14px; border-bottom: 1px solid var(--ax-line); font-size: 13px; }
.pp-msg:last-child { border-bottom: 0; }
.pp-msg--error .pp-msg-icon { color: rgb(var(--v-theme-error)); }
.pp-msg--warning .pp-msg-icon { color: rgb(var(--v-theme-warning)); }
.pp-msg-icon { margin-top: 2px; flex-shrink: 0; }
.pp-msg-title { font-weight: 500; overflow-wrap: anywhere; }
.pp-msg-details { font-family: var(--ax-mono); font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere; margin: 4px 0 0; color: rgba(var(--v-theme-on-surface), 0.72); }
.pp-doc { position: relative; flex: 1; min-height: 0; background: #525659; }
.pp-doc iframe { border: 0; width: 100%; height: 100%; display: block; }
.pp-empty { height: 100%; display: flex; align-items: center; justify-content: center; color: #e8eaed; font-size: 14px; padding: 24px; text-align: center; }
.pp-loading { position: absolute; top: 0; left: 0; right: 0; }
</style>
