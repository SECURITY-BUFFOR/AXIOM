<template>
  <div class="tool-call text-body-2" :class="{ failed: call.status === 'error' }">
    <div class="d-flex align-center ga-1 cursor-pointer" role="button" tabindex="0" :aria-expanded="open" @click="open = !open" @keydown.enter="open = !open" @keydown.space.prevent="open = !open">
      <v-progress-circular v-if="call.status === 'pending'" indeterminate size="14" width="2" />
      <v-icon v-else :icon="call.status === 'success' ? meta.icon : 'mdi-alert-circle-outline'" :color="call.status === 'success' ? undefined : 'error'" size="16" />
      <span class="font-weight-medium text-no-wrap">{{ label }}</span>
      <span class="text-medium-emphasis text-truncate" :title="detail">{{ detail }}</span>
      <v-spacer />
      <v-icon :icon="open ? 'mdi-chevron-up' : 'mdi-chevron-down'" size="16" />
    </div>
    <div v-if="link" class="ml-5">
      <router-link :to="link">{{ call.output?.title || 'Open' }}</router-link>
    </div>
    <ul v-if="call.name === 'plan_steps'" class="plan ml-5">
      <li v-for="(s, i) in call.args.steps || []" :key="i" :class="s.state">
        <v-icon :icon="s.state === 'done' ? 'mdi-checkbox-marked-outline' : s.state === 'active' ? 'mdi-progress-clock' : 'mdi-checkbox-blank-outline'" size="14" />
        {{ s.step }}
      </li>
    </ul>
    <div v-if="call.status === 'error' && call.output?.error" class="ml-5 text-error">{{ call.output.error }}</div>
    <pre v-if="open" class="tool-args ml-5">{{ JSON.stringify(call.args, null, 2) }}<template v-if="call.output?.message || call.output?.answer">

{{ call.output.message || call.output.answer }}</template></pre>
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue';
import type { ToolCall } from '@/chat/stream';

const props = defineProps<{ call: ToolCall; projectId: string }>();
const open = ref(false);

/** How each assistant tool is shown: label while running, label when done, icon. */
type ToolMeta = { running: string; done: string; icon: string };
const TOOLS: Record<string, ToolMeta> = {
  outline: { running: 'Reading the outline', done: 'Read the outline', icon: 'mdi-file-tree-outline' },
  open_item: { running: 'Opening', done: 'Opened', icon: 'mdi-file-document-outline' },
  search_project: { running: 'Searching the project for', done: 'Searched the project for', icon: 'mdi-text-search' },
  find_templates: { running: 'Searching templates', done: 'Searched templates', icon: 'mdi-database-search-outline' },
  template_details: { running: 'Reading template', done: 'Read template', icon: 'mdi-file-document-multiple-outline' },
  read_guide: { running: 'Reading guide', done: 'Read guide', icon: 'mdi-book-open-variant' },
  plan_steps: { running: 'Updating the plan', done: 'Plan', icon: 'mdi-format-list-checks' },
  delegate: { running: 'Helper is working on', done: 'Helper finished', icon: 'mdi-account-arrow-right-outline' },
  inspect_image: { running: 'Looking at image', done: 'Looked at image', icon: 'mdi-image-search-outline' },
  add_finding: { running: 'Creating finding', done: 'Created finding', icon: 'mdi-plus-box-outline' },
  add_note: { running: 'Creating note', done: 'Created note', icon: 'mdi-note-plus-outline' },
  set_field: { running: 'Changing', done: 'Changed', icon: 'mdi-pencil-outline' },
  edit_text: { running: 'Editing text in', done: 'Edited text in', icon: 'mdi-text-box-edit-outline' },
};
const meta = computed<ToolMeta>(() => TOOLS[props.call.name] ?? { running: props.call.name, done: props.call.name, icon: 'mdi-wrench-outline' });
const label = computed(() => {
  if (props.call.status === 'pending') return `${meta.value.running}…`;
  if (props.call.status === 'error') return `${meta.value.done} (failed)`;
  return meta.value.done;
});

/** `finding:<uuid>` → "finding 1a2b3c4d"; `section:scope` → "section scope". */
function shortRef(r: unknown): string {
  if (typeof r !== 'string') return '';
  const [kind, id] = r.split(':', 2);
  if (!id) return r;
  return `${kind} ${/^[0-9a-f-]{36}$/i.test(id) ? id.slice(0, 8) : id}`;
}

const detail = computed(() => {
  const a = props.call.args || {};
  const o = props.call.output || {};
  const item = o.title ? `“${o.title}”` : shortRef(a.ref);
  switch (props.call.name) {
    case 'outline':
      return a.part && a.part !== 'all' ? a.part : '';
    case 'open_item':
      return item;
    case 'search_project':
      return a.text ? `“${a.text}”` : '';
    case 'find_templates':
      return [a.query, a.tag && `#${a.tag}`].filter(Boolean).join(' ');
    case 'template_details':
      return o.title ? `“${o.title}”` : '';
    case 'read_guide':
      return a.guide ? `“${a.guide}”` : '';
    case 'delegate':
      return a.task || '';
    case 'inspect_image':
      return a.image || '';
    case 'add_finding':
    case 'add_note':
      return o.title || a.values?.title || a.title ? `“${o.title || a.values?.title || a.title}”` : '';
    case 'set_field':
    case 'edit_text':
      return [a.field, item && `of ${item}`].filter(Boolean).join(' ');
    default:
      return '';
  }
});

const link = computed(() => {
  const o = props.call.output;
  if (props.call.status !== 'success' || !o?.id || !o.type) return null;
  const projectId = props.projectId;
  if (o.type === 'finding') return { name: 'finding', params: { projectId, findingId: o.id } };
  if (o.type === 'section') return { name: 'section', params: { projectId, sectionId: o.id } };
  if (o.type === 'note') return { name: 'project-notes', params: { projectId, noteId: o.id } };
  return null;
});
</script>

<style scoped>
.tool-call { border-left: 2px solid rgba(var(--v-theme-on-surface), 0.15); padding: 2px 0 2px 8px; margin: 4px 0; }
.tool-call.failed { border-left-color: rgba(var(--v-theme-error), 0.6); }
.tool-args { font-size: 12px; white-space: pre-wrap; word-break: break-word; max-height: 240px; overflow: auto; background: rgba(var(--v-theme-on-surface), 0.04); padding: 6px; }
.plan { list-style: none; padding: 0; }
.plan .done { text-decoration: line-through; opacity: 0.6; }
.plan .active { font-weight: 500; }
</style>
