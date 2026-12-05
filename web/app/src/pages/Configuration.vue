<template>
  <div class="page page-narrow">
    <div class="d-flex align-center mb-4">
      <h1 class="ax-h1">Settings</h1>
      <v-spacer />
      <v-btn v-if="dirty" variant="text" class="mr-2" :disabled="busy" @click="discard">Discard</v-btn>
      <v-btn color="primary" :loading="busy" :disabled="!dirty || !!invalidJson.length" @click="saveAll">Save</v-btn>
    </div>
    <v-alert type="info" variant="tonal" density="compact" class="mb-4">Values set through environment variables, and settings that can only be set there, are shown read-only.</v-alert>
    <v-expansion-panels v-model="open" multiple>
      <v-expansion-panel v-for="g in groups" :key="g.name" :title="g.title">
        <template #text>
          <div v-for="d in g.items" :key="d.id" class="setting mb-5">
            <v-switch v-if="d.type === 'boolean'" v-model="values[d.id]" :label="d.label || d.id" density="compact" hide-details :disabled="isLocked(d)" color="primary" />
            <v-select v-else-if="d.type === 'enum'" v-model="values[d.id]" :items="d.choices?.map((c) => ({ title: c.label || c.value, value: c.value }))" :label="d.label || d.id" hide-details :disabled="isLocked(d)" />
            <v-combobox v-else-if="d.type === 'list' && isScalarList(d)" v-model="values[d.id]" :label="d.label || d.id" hide-details multiple chips closable-chips :disabled="isLocked(d)" />
            <v-text-field v-else-if="d.type === 'number'" :model-value="values[d.id]" type="number" :label="d.label || d.id" hide-details :disabled="isLocked(d)" @update:model-value="setNumber(d.id, $event)" />
            <v-textarea
              v-else-if="isJson(d)"
              :model-value="jsonText(d.id)"
              class="code-editor"
              :label="d.label || d.id"
              :error-messages="invalidJson.includes(d.id) ? 'Not valid JSON' : undefined"
              :hide-details="!invalidJson.includes(d.id)"
              rows="4"
              auto-grow
              :disabled="isLocked(d)"
              @update:model-value="setJson(d.id, $event)"
            />
            <v-textarea v-else-if="d.type === 'markdown'" v-model="values[d.id]" :label="d.label || d.id" hide-details rows="3" auto-grow :disabled="isLocked(d)" />
            <v-text-field v-else v-model="values[d.id]" :label="d.label || d.id" hide-details :disabled="isLocked(d)" :type="d.secret || d.type === 'secret' ? 'password' : 'text'" />
            <div class="setting-help ax-meta">
              <span class="mono setting-id">{{ d.id }}</span>
              <span v-if="d.set_in_env" class="setting-flag">set in the environment</span>
              <span v-else-if="d.read_only" class="setting-flag">environment only</span>
              <span v-if="d.help_text"> · {{ d.help_text }}</span>
            </div>
          </div>
        </template>
      </v-expansion-panel>
    </v-expansion-panels>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { isEqual, cloneDeep } from 'lodash-es';
import { api } from '@/api/client';
import { useToastStore } from '@/stores/toast';

type Def = {
  id: string;
  type: string;
  label?: string;
  group?: string;
  help_text?: string | null;
  choices?: { value: string; label?: string | null }[];
  items?: { type?: string };
  set_in_env?: boolean;
  read_only?: boolean;
  secret?: boolean;
  plugin?: string | null;
};
const toast = useToastStore();
const defs = ref<Def[]>([]);
const values = ref<Record<string, unknown>>({});
const original = ref<Record<string, unknown>>({});
// Raw text of JSON settings while they do not parse.
const drafts = ref<Record<string, string>>({});
const open = ref<number[]>([0]);
const busy = ref(false);
// Plugin settings are grouped by plugin id and titled with the plugin's name (their `group`).
const groups = computed(() => {
  const by: Record<string, { title: string; items: Def[] }> = {};
  for (const d of defs.value) {
    const name = d.plugin ? `plugin:${d.plugin}` : d.group || 'general';
    (by[name] ||= { title: d.plugin ? `Plugin: ${d.group || d.plugin}` : groupTitle(name), items: [] }).items.push(d);
  }
  return Object.entries(by).map(([name, g]) => ({ name, ...g }));
});
const dirty = computed(() => !isEqual(values.value, original.value) || Object.keys(drafts.value).length > 0);
const invalidJson = computed(() => Object.keys(drafts.value));
// Settings coming from the environment, and settings that may only be set there, cannot be edited here.
const isLocked = (d: Def) => !!(d.read_only || d.set_in_env);
// Lists of plain values are edited as chips; lists of objects (status definitions, models) as JSON.
const isScalarList = (d: Def) => !d.items?.type || ['string', 'number', 'enum', 'combobox', 'user'].includes(d.items.type);
const isJson = (d: Def) => d.type === 'json' || d.type === 'object' || (d.type === 'list' && !isScalarList(d));
const ACRONYMS: Record<string, string> = { ai: 'AI', oidc: 'OIDC', pdf: 'PDF' };
function groupTitle(name: string) {
  const words = name.replace(/_/g, ' ').split(' ');
  return words.map((w, i) => ACRONYMS[w] ?? (i === 0 ? w.charAt(0).toUpperCase() + w.slice(1) : w)).join(' ');
}

async function load() {
  const [def, vals] = await Promise.all([api<{ core: Def[]; plugins: Def[] }>('GET', '/api/v1/utils/configuration/definition/'), api<Record<string, unknown>>('GET', '/api/v1/utils/configuration/')]);
  defs.value = [...def.core, ...def.plugins];
  values.value = cloneDeep(vals);
  original.value = cloneDeep(vals);
  drafts.value = {};
}
onMounted(() => load().catch((e) => toast.error(e)));

function jsonText(id: string) {
  if (id in drafts.value) return drafts.value[id];
  const v = values.value[id];
  return typeof v === 'string' ? v : v == null ? '' : JSON.stringify(v, null, 2);
}
function setJson(id: string, text: string) {
  // A setting stored as a JSON string (for example a configuration blob) stays a string.
  if (typeof original.value[id] === 'string') {
    values.value[id] = text;
    return;
  }
  if (!text.trim()) {
    values.value[id] = null;
    delete drafts.value[id];
    return;
  }
  try {
    values.value[id] = JSON.parse(text);
    delete drafts.value[id];
  } catch {
    drafts.value[id] = text;
  }
}
function setNumber(id: string, v: string | number) {
  values.value[id] = v === '' || v == null ? null : Number(v);
}
function discard() {
  values.value = cloneDeep(original.value);
  drafts.value = {};
}
async function saveAll() {
  busy.value = true;
  try {
    const changed = Object.fromEntries(Object.entries(values.value).filter(([k, v]) => !isEqual(v, original.value[k])));
    const res = await api<Record<string, unknown>>('PATCH', '/api/v1/utils/configuration/', changed);
    values.value = cloneDeep(res);
    original.value = cloneDeep(res);
    drafts.value = {};
    toast.success('Settings saved');
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
</script>

<style scoped>
.setting-help { margin-top: 4px; padding-left: 2px; line-height: 1.45; }
.setting-id { font-size: 12px; }
.setting-flag { margin-left: 8px; padding: 0 6px; border-radius: 3px; font-size: 11px; background: rgba(var(--v-theme-on-surface), 0.08); }
</style>
