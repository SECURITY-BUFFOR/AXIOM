<template>
  <div class="pde">
    <div class="pde-tabs" role="tablist">
      <button v-for="t in TABS" :key="t.id" type="button" role="tab" :aria-selected="tab === t.id" class="pde-tab" :class="{ 'pde-tab--on': tab === t.id }" @click="tab = t.id">
        {{ t.label }}<span v-if="t.id === 'findings'" class="pde-count">{{ findings.length }}</span>
      </button>
    </div>

    <div v-if="tab === 'report'" class="pde-body">
      <p class="ax-meta mb-4">Sample values for the report fields, as a project would have them.</p>
      <section v-for="s in design.report_sections" :key="s.id" class="pde-section">
        <h3 class="ax-h3 mb-3">{{ s.label || s.id }}</h3>
        <dynamic-field v-for="f in s.fields" :key="f.id" :spec="f" :model-value="report[f.id]" :readonly="readonly" @update:model-value="setReport(f.id, $event)" />
        <p v-if="!s.fields.length" class="ax-meta">No fields in this section.</p>
      </section>
    </div>

    <div v-else-if="tab === 'findings'" class="pde-findings">
      <aside class="pde-list">
        <div v-for="(f, i) in findings" :key="String(f.id ?? i)" class="pde-item" :class="{ 'pde-item--on': i === current }" role="button" tabindex="0" @click="current = i" @keydown.enter="current = i">
          <span class="sev-dot" :class="`sev-bg-${findingRisk(f).level}`" />
          <span class="text-truncate" style="flex: 1; min-width: 0">{{ (f.title as string) || 'Untitled finding' }}</span>
          <v-btn v-if="!readonly" icon="mdi-close" size="x-small" variant="text" :aria-label="`Remove ${f.title || 'finding'}`" @click.stop="removeFinding(i)" />
        </div>
        <div v-if="!findings.length" class="ax-meta pa-3">No sample findings.</div>
        <v-btn v-if="!readonly" block variant="tonal" prepend-icon="mdi-plus" class="mt-2" @click="addFinding">Add finding</v-btn>
      </aside>
      <div class="pde-body">
        <template v-if="findings[current]">
          <dynamic-field v-for="f in design.finding_fields" :key="`${current}-${f.id}`" :spec="f" :model-value="findings[current][f.id]" :readonly="readonly" @update:model-value="setFinding(current, f.id, $event)" />
        </template>
        <div v-else class="ax-empty">Add a sample finding to see how findings render.</div>
      </div>
    </div>

    <div v-else class="pde-json">
      <code-editor :model-value="jsonText" language="json" :readonly="readonly" :lint="(v) => lintJson(v.state.doc.toString())" @update:model-value="onJson" />
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { cloneDeep } from 'lodash-es';
import type { Design } from '@/api/types';
import { findingRisk } from '@/util/cvss';
import { lintJson } from '@/util/designLint';
import DynamicField from './DynamicField.vue';
import CodeEditor from './CodeEditor.vue';

type Data = { report?: Record<string, unknown>; findings?: Record<string, unknown>[]; [k: string]: unknown };
const props = defineProps<{ modelValue: Data; design: Design; readonly?: boolean }>();
const emit = defineEmits<{ (e: 'update:modelValue', v: Data): void }>();

const TABS = [
  { id: 'report', label: 'Report' },
  { id: 'findings', label: 'Findings' },
  { id: 'json', label: 'JSON' },
] as const;
const tab = ref<(typeof TABS)[number]['id']>('report');
const current = ref(0);

const report = computed(() => props.modelValue?.report ?? {});
const findings = computed(() => props.modelValue?.findings ?? []);

function update(fn: (d: Data) => void) {
  const next = cloneDeep(props.modelValue ?? {});
  fn(next);
  emit('update:modelValue', next);
}
function setReport(id: string, v: unknown) {
  update((d) => {
    d.report = { ...(d.report ?? {}), [id]: v };
  });
}
function setFinding(i: number, id: string, v: unknown) {
  update((d) => {
    d.findings = d.findings ?? [];
    d.findings[i] = { ...d.findings[i], [id]: v };
  });
}
function addFinding() {
  update((d) => {
    d.findings = [...(d.findings ?? []), { id: crypto.randomUUID(), title: 'New finding', cvss: 'CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:L/I:L/A:N' }];
    current.value = d.findings.length - 1;
  });
}
function removeFinding(i: number) {
  update((d) => {
    d.findings = (d.findings ?? []).filter((_, j) => j !== i);
  });
  current.value = Math.max(0, Math.min(current.value, findings.value.length - 2));
}
watch(() => findings.value.length, (n) => {
  if (current.value >= n) current.value = Math.max(0, n - 1);
});

// JSON view: shown as typed; applied whenever it parses.
const jsonText = ref(JSON.stringify(props.modelValue ?? {}, null, 2));
watch(
  () => props.modelValue,
  (v) => {
    try {
      if (JSON.stringify(JSON.parse(jsonText.value)) === JSON.stringify(v)) return;
    } catch {
      /* the user is mid-edit; replace only when switching back */
      if (tab.value === 'json') return;
    }
    jsonText.value = JSON.stringify(v ?? {}, null, 2);
  },
  { deep: true },
);
function onJson(text: string) {
  jsonText.value = text;
  try {
    emit('update:modelValue', JSON.parse(text));
  } catch {
    /* invalid JSON is shown by the linter */
  }
}
</script>

<style scoped>
.pde { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.pde-tabs { display: flex; gap: 4px; padding: 0 12px; border-bottom: 1px solid var(--ax-line); flex-shrink: 0; }
.pde-tab { border: 0; background: none; font: 500 13px var(--ax-font); color: rgba(var(--v-theme-on-surface), 0.64); padding: 10px 10px; border-bottom: 2px solid transparent; margin-bottom: -1px; cursor: pointer; }
.pde-tab--on { color: rgb(var(--v-theme-on-surface)); border-bottom-color: rgb(var(--v-theme-primary)); }
.pde-count { margin-left: 6px; font-family: var(--ax-mono); font-size: 12px; opacity: 0.7; }
.pde-body { flex: 1; min-width: 0; overflow-y: auto; padding: 16px 20px 48px; }
.pde-section { padding-bottom: 8px; margin-bottom: 16px; border-bottom: 1px solid var(--ax-line); }
.pde-section:last-child { border-bottom: 0; }
.pde-findings { flex: 1; display: flex; min-height: 0; }
.pde-list { width: 240px; flex-shrink: 0; overflow-y: auto; padding: 8px; border-right: 1px solid var(--ax-line); }
.pde-item { display: flex; align-items: center; gap: 8px; padding: 4px 4px 4px 10px; min-height: 34px; border-radius: var(--ax-radius); cursor: pointer; font-size: 14px; }
.pde-item:hover { background: var(--ax-hover); }
.pde-item--on { background: var(--ax-selected); }
.pde-json { flex: 1; min-height: 0; }
</style>
