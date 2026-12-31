<template>
  <div class="publish">
    <aside class="publish-side">
      <div class="publish-scroll">
        <h1 class="sr-only">Publish</h1>

        <div class="readiness" :class="`readiness--${readiness.kind}`">
          <v-icon :icon="readiness.icon" size="22" />
          <div style="min-width: 0">
            <div class="font-weight-medium">{{ readiness.title }}</div>
            <div class="ax-meta">{{ readiness.text }}</div>
          </div>
        </div>

        <div class="d-flex align-center mt-6 mb-2">
          <h2 class="ax-section-title mb-0">Checks</h2>
          <v-spacer />
          <v-btn variant="text" size="small" prepend-icon="mdi-refresh" :loading="checking" @click="runChecks">Check again</v-btn>
        </div>
        <p v-if="checks && !checking && !checks.length" class="ax-meta">Every required field is filled, nothing is left as a to-do and all findings are ready.</p>
        <div v-for="(group, key) in grouped" :key="key" class="check-group">
          <div class="check-group-title">{{ key }}</div>
          <button v-for="(m, i) in group" :key="i" type="button" class="check" :class="`check--${m.level}`" :disabled="!canOpen(m)" @click="goTo(m)">
            <v-icon :icon="m.level === 'error' ? 'mdi-alert-circle' : 'mdi-alert'" size="16" class="check-icon" />
            <span class="check-text">
              <span>{{ m.message }}</span>
              <span v-if="m.location?.path" class="ax-meta mono check-path">{{ m.location.path }}</span>
              <span v-if="m.details" class="check-details" :title="m.details">{{ m.details }}</span>
            </span>
            <v-icon v-if="canOpen(m)" icon="mdi-chevron-right" size="16" class="muted" />
          </button>
        </div>

        <h2 class="ax-section-title mt-6 mb-3">Download</h2>
        <v-text-field
          v-model="password"
          :type="showPassword ? 'text' : 'password'"
          label="PDF password (optional)"
          autocomplete="new-password"
          hint="The PDF is encrypted with AES-256 when a password is set."
          persistent-hint
          class="mb-4"
        >
          <template #append-inner>
            <v-btn :icon="showPassword ? 'mdi-eye-off-outline' : 'mdi-eye-outline'" size="x-small" variant="text" :aria-label="showPassword ? 'Hide password' : 'Show password'" @click="showPassword = !showPassword" />
            <v-btn icon="mdi-dice-5-outline" size="x-small" variant="text" title="Generate a password" aria-label="Generate a password" @click="generatePassword" />
            <v-btn v-if="password" icon="mdi-content-copy" size="x-small" variant="text" title="Copy password" aria-label="Copy password" @click="copyPassword" />
          </template>
        </v-text-field>
        <v-btn color="primary" block size="large" prepend-icon="mdi-file-pdf-box" :loading="generating" :disabled="hasRenderErrors" @click="generate">Download PDF</v-btn>
        <v-btn v-if="!store.readonly" variant="outlined" block class="mt-2" prepend-icon="mdi-lock-outline" :disabled="hasRenderErrors || generating" @click="finish">Download and mark finished</v-btn>
        <p v-if="hasRenderErrors" class="ax-meta mt-2" style="color: rgb(var(--v-theme-error))">The report does not render; see the messages above the preview.</p>
        <p v-else-if="!store.readonly" class="ax-meta mt-2">Marking the project finished makes it read-only for everyone; it can be reopened from the Overview.</p>
        <p v-else class="ax-meta mt-2">This project is finished and read-only.</p>
      </div>
    </aside>
    <section class="publish-preview">
      <pdf-preview :pdf="preview.pdf.value" :messages="preview.messages.value" :loading="preview.loading.value" :timings="preview.timings.value" @refresh="refresh" />
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api, apiBlob, download } from '@/api/client';
import type { CheckMessage } from '@/api/types';
import { useToastStore } from '@/stores/toast';
import { useProjectStore } from '@/stores/project';
import { reportingCollab } from '@/collab/reporting';
import { usePdfPreview } from '@/composables/render';
import PdfPreview from '@/components/PdfPreview.vue';

const route = useRoute();
const router = useRouter();
const toast = useToastStore();
const store = useProjectStore();
const projectId = computed(() => String(route.params.projectId));
/** Null until they could be run. */
const checks = ref<CheckMessage[] | null>(null);
const checking = ref(false);
const password = ref('');
const showPassword = ref(false);
const generating = ref(false);
const preview = usePdfPreview();

const errors = computed(() => (checks.value ?? []).filter((m) => m.level === 'error').length);
const warnings = computed(() => (checks.value ?? []).length - errors.value);
const hasRenderErrors = computed(() => preview.messages.value.some((m) => m.level === 'error'));
const readiness = computed(() => {
  if (checking.value && !checks.value?.length) return { kind: 'info', icon: 'mdi-progress-clock', title: 'Checking the report…', text: 'Fields, to-dos and finding status.' };
  if (hasRenderErrors.value) return { kind: 'error', icon: 'mdi-alert-circle', title: 'The report does not render', text: 'Fix the template errors shown with the preview.' };
  if (!checks.value) return { kind: 'warning', icon: 'mdi-help-circle-outline', title: 'The checks could not be run', text: 'Nobody knows yet whether the report is complete. Check again.' };
  if (preview.failed.value) return { kind: 'warning', icon: 'mdi-help-circle-outline', title: 'The preview could not be made', text: preview.failed.value };
  if (errors.value) return { kind: 'error', icon: 'mdi-alert-circle', title: `${errors.value} ${errors.value === 1 ? 'problem' : 'problems'} to fix`, text: warnings.value ? `and ${warnings.value} to review` : 'before the report is complete' };
  if (warnings.value) return { kind: 'warning', icon: 'mdi-alert', title: `${warnings.value} ${warnings.value === 1 ? 'thing' : 'things'} to review`, text: 'The PDF can be downloaded.' };
  return { kind: 'ok', icon: 'mdi-check-circle', title: 'Ready to publish', text: 'All checks passed.' };
});
const canOpen = (m: CheckMessage) => !!m.location?.id && (m.location.type === 'finding' || m.location.type === 'section');
function generatePassword() {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789';
  const bytes = crypto.getRandomValues(new Uint8Array(20));
  password.value = Array.from(bytes, (b) => alphabet[b % alphabet.length]).join('');
  showPassword.value = true;
}
async function copyPassword() {
  try {
    await navigator.clipboard.writeText(password.value);
    toast.success('Password copied');
  } catch {
    showPassword.value = true;
  }
}

const grouped = computed(() => {
  const out: Record<string, CheckMessage[]> = {};
  for (const m of checks.value ?? []) {
    const key = m.location ? `${m.location.type}: ${m.location.name || m.location.id || ''}` : 'General';
    (out[key] ||= []).push(m);
  }
  return out;
});

/** The PDF and its checks are about what is stored, so what is still on its way goes first. */
async function stored() {
  try {
    await reportingCollab.settle();
  } catch {
    throw new Error('Your last changes to the report are not saved yet. Try again when they are.');
  }
}
async function runChecks() {
  checking.value = true;
  try {
    await stored();
    checks.value = (await api<{ messages: CheckMessage[] }>('GET', `/api/v1/pentestprojects/${projectId.value}/check/`)).messages;
  } catch (e) {
    checks.value = null;
    toast.error(e);
  } finally {
    checking.value = false;
  }
}
function refresh() {
  void preview.run(`/api/v1/pentestprojects/${projectId.value}/preview/`, {}, stored);
}
function goTo(m: CheckMessage) {
  if (!m.location?.id) return;
  if (m.location.type === 'finding') void router.push({ name: 'finding', params: { projectId: projectId.value, findingId: m.location.id } });
  if (m.location.type === 'section') void router.push({ name: 'section', params: { projectId: projectId.value, sectionId: m.location.id } });
}
async function generate(): Promise<boolean> {
  if (generating.value) return false;
  generating.value = true;
  try {
    await stored();
    const { blob, filename } = await apiBlob('POST', `/api/v1/pentestprojects/${projectId.value}/generate/`, { password: password.value || null });
    download(blob, filename || `${store.project?.name || 'report'}.pdf`);
    return true;
  } catch (e) {
    toast.error(e, 'PDF generation failed');
    return false;
  } finally {
    generating.value = false;
  }
}
async function finish() {
  if (!(await generate())) return;
  try {
    await stored();
    await api('PUT', `/api/v1/pentestprojects/${projectId.value}/readonly/`, { readonly: true });
    await store.load(projectId.value, true);
    toast.success('Project marked as finished');
  } catch (e) {
    toast.error(e);
  }
}
onMounted(() => {
  void runChecks();
  refresh();
});
</script>

<style scoped>
.publish { display: flex; height: 100%; min-height: 0; }
.publish-side { width: 400px; flex-shrink: 0; border-right: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); min-height: 0; display: flex; flex-direction: column; }
.publish-scroll { overflow-y: auto; padding: 20px 20px 32px; }
.publish-preview { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
.readiness { display: flex; align-items: flex-start; gap: 12px; padding: 12px 14px; border: 1px solid; }
.readiness--ok { border-color: rgba(var(--v-theme-success), 0.4); background: rgba(var(--v-theme-success), 0.08); color: rgb(var(--v-theme-success)); }
.readiness--warning { border-color: rgba(var(--v-theme-warning), 0.4); background: rgba(var(--v-theme-warning), 0.08); color: rgb(var(--v-theme-warning)); }
.readiness--error { border-color: rgba(var(--v-theme-error), 0.4); background: rgba(var(--v-theme-error), 0.08); color: rgb(var(--v-theme-error)); }
.readiness--info { border-color: var(--ax-line); color: inherit; }
.readiness .font-weight-medium { color: rgb(var(--v-theme-on-surface)); }
.check-group { margin-bottom: 10px; }
.check-group-title::first-letter { text-transform: uppercase; }
.check-group-title { font: 16px/24px var(--ax-machine); color: rgba(var(--v-theme-on-surface), 0.7); padding: 6px 0 4px; }
.check { display: flex; align-items: flex-start; gap: 8px; width: 100%; text-align: left; border: 0; background: none; padding: 6px 6px; font: 14px var(--ax-font); color: inherit; cursor: pointer; }
.check:hover:not(:disabled) { background: var(--ax-hover); }
.check:disabled { cursor: default; }
.check-icon { margin-top: 2px; flex-shrink: 0; }
.check--error .check-icon { color: rgb(var(--v-theme-error)); }
.check--warning .check-icon { color: rgb(var(--v-theme-warning)); }
.check-text { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.check-path { margin-left: 6px; }
.check-details { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-size: 12px; color: rgba(var(--v-theme-on-surface), 0.6); white-space: pre-line; }
@media (max-width: 960px) {
  .publish { flex-direction: column; }
  .publish-side { width: auto; border-right: 0; border-bottom: 1px solid var(--ax-line); max-height: 50%; }
}
</style>
