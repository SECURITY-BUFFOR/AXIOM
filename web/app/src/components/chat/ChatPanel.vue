<template>
  <div class="chat-panel d-flex flex-column fill-height">
    <div class="d-flex align-center pa-2 ga-1">
      <v-btn v-if="view === 'thread'" icon="mdi-arrow-left" size="small" variant="text" title="All chats" @click="showList" />
      <span class="text-subtitle-2 text-truncate">{{ view === 'list' ? 'AI chats' : currentTitle || 'New chat' }}</span>
      <v-spacer />
      <v-btn icon="mdi-plus" size="small" variant="text" title="New chat" @click="newChat" />
      <v-btn icon="mdi-close" size="small" variant="text" title="Close" @click="$emit('close')" />
    </div>
    <v-divider />

    <!-- thread list -->
    <div v-if="view === 'list'" class="flex-grow-1 overflow-y-auto">
      <v-list density="compact">
        <v-list-item v-for="t in threads" :key="t.id" :title="t.title || 'Untitled'" :subtitle="`${t.agent === 'project_agent' ? 'Agent' : 'Ask'} · ${new Date(t.created).toLocaleString()}`" @click="openThread(t.id)">
          <template #append>
            <v-progress-circular v-if="t.run_status === 'running'" indeterminate size="14" width="2" class="mr-2" />
            <confirm-dialog title="Delete chat?" :text="`“${t.title || 'Untitled'}” is deleted.`" button-text="Delete" :action="() => remove(t.id)">
              <template #activator="{ props: p }"><v-btn v-bind="p" icon="mdi-delete-outline" size="x-small" variant="text" title="Delete chat" aria-label="Delete chat" @click.stop /></template>
            </confirm-dialog>
          </template>
        </v-list-item>
        <v-list-item v-if="!threads.length" title="No chats yet" subtitle="Ask about this project or let the agent work on it." />
      </v-list>
    </div>

    <!-- thread -->
    <div v-else ref="scroller" class="flex-grow-1 overflow-y-auto pa-3">
      <div v-if="!state.messages.length" class="text-medium-emphasis text-body-2">
        <p class="mb-2"><b>Ask</b> answers questions about the project and changes nothing.</p>
        <p><b>Agent</b> can also create findings and notes and edit fields, as you.</p>
      </div>
      <template v-for="m in state.messages" :key="`${m.role} ${m.id} ${m.timestamp}`">
        <ToolCallItem v-if="m.role === 'tool' && m.tool_call && m.tool_call.name !== QUESTION_TOOL" :call="m.tool_call" :project-id="projectId" />
        <div v-else-if="m.role === 'tool' && m.tool_call" class="text-body-2 my-2">
          <v-icon icon="mdi-help-circle-outline" size="16" /> {{ m.tool_call.args.question }}
          <div v-if="m.tool_call.output?.answer" class="ml-5 text-medium-emphasis">→ {{ m.tool_call.output.answer }}</div>
        </div>
        <div v-else-if="m.role === 'user'" class="msg-user my-2">{{ m.text }}</div>
        <div v-else class="my-2">
          <details v-if="m.reasoning" class="reasoning text-body-2 text-medium-emphasis mb-1">
            <summary>Reasoning</summary>
            <div class="pre">{{ m.reasoning }}</div>
          </details>
          <chat-text v-if="m.text" :text="m.text" />
        </div>
      </template>
      <div v-if="running && !lastIsStreaming" class="text-medium-emphasis text-body-2 my-2"><v-progress-circular indeterminate size="14" width="2" class="mr-1" /> Working…</div>
      <v-alert v-if="state.error && state.status !== 'cancelled'" type="error" variant="tonal" density="compact" class="my-2">{{ state.error }}</v-alert>
      <div v-if="state.status === 'cancelled'" class="text-medium-emphasis text-caption my-2">Stopped.</div>

      <v-card v-for="i in state.interrupts" :key="i.id" variant="outlined" class="my-2 pa-3">
        <div class="text-body-2 mb-2">{{ i.value.question }}</div>
        <div class="d-flex flex-wrap ga-1 mb-2">
          <v-btn v-for="o in i.value.options" :key="o" size="small" variant="outlined" :disabled="busy" @click="answer(i.id, o)">{{ o }}</v-btn>
        </div>
        <v-text-field v-model="otherAnswer" density="compact" hide-details placeholder="Other answer…" :disabled="busy" @keydown.enter="onEnter($event, () => otherAnswer.trim() && answer(i.id, otherAnswer.trim()))" />
      </v-card>
    </div>

    <template v-if="view === 'thread'">
      <v-divider />
      <div class="pa-2">
        <v-textarea
          v-model="input"
          :placeholder="mode === 'project_agent' ? 'Tell the agent what to do…' : 'Ask about this project…'"
          rows="2"
          max-rows="8"
          auto-grow
          density="compact"
          hide-details
          variant="outlined"
          :disabled="running || busy"
          @keydown.enter.exact="onEnter($event, send)"
        />
        <div class="d-flex align-center ga-1 mt-1">
          <v-btn-toggle v-model="mode" density="compact" mandatory divided variant="outlined" :disabled="running">
            <v-btn value="project_ask" size="small">Ask</v-btn>
            <v-btn value="project_agent" size="small" :disabled="readonly" :title="readonly ? 'You cannot change this project' : ''">Agent</v-btn>
          </v-btn-toggle>
          <v-select v-if="models.length > 1" v-model="model" :items="models" item-title="label" item-value="id" density="compact" hide-details variant="plain" class="model-select" :disabled="running" />
          <v-spacer />
          <v-btn v-if="running" icon="mdi-stop" size="small" color="error" variant="outlined" title="Stop" @click="stop" />
          <v-btn v-else icon="mdi-send" size="small" color="primary" :disabled="!input.trim() || busy" title="Send (Enter)" @click="send" />
        </div>
        <div v-if="disclaimer" class="text-caption text-medium-emphasis mt-1">{{ disclaimer }}</div>
      </div>
    </template>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from 'vue';
import { useRoute } from 'vue-router';
import { ApiError } from '@/api/client';
import ChatText from '@/components/chat/ChatText.vue';
import ToolCallItem from '@/components/chat/ToolCallItem.vue';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import { QUESTION_TOOL, cancelRun, deleteThread, emptyState, followThread, listThreads, startRun, type ChatState, type ThreadSummary } from '@/chat/stream';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';

const props = defineProps<{ projectId: string; readonly?: boolean }>();
defineEmits<{ close: [] }>();

const route = useRoute();
const auth = useAuthStore();
const toast = useToastStore();

const view = ref<'list' | 'thread'>('thread');
const threads = ref<ThreadSummary[]>([]);
const state = reactive<ChatState>(emptyState());
const input = ref('');
const otherAnswer = ref('');
const busy = ref(false);
const scroller = ref<HTMLElement | null>(null);
const models = computed(() => auth.settings?.ai_agent_models ?? []);
const disclaimer = computed(() => auth.settings?.ai_agent_disclaimer);
const model = ref<string | null>(models.value[0]?.id ?? null);
const mode = ref<'project_ask' | 'project_agent'>('project_ask');
const running = computed(() => state.status === 'running');
const currentTitle = computed(() => threads.value.find((t) => t.id === state.threadId)?.title || state.messages.find((m) => m.role === 'user')?.text?.slice(0, 60));
const lastIsStreaming = computed(() => {
  const last = state.messages[state.messages.length - 1];
  return last?.role === 'assistant' || (last?.role === 'tool' && last.tool_call?.status === 'pending');
});

const STORE_KEY = 'axiom.chat.thread';
let abort: AbortController | null = null;

function remember(id: string | null) {
  try {
    if (id) localStorage.setItem(`${STORE_KEY}.${props.projectId}`, id);
    else localStorage.removeItem(`${STORE_KEY}.${props.projectId}`);
  } catch {
    /* storage unavailable */
  }
}
function remembered(): string | null {
  try {
    return localStorage.getItem(`${STORE_KEY}.${props.projectId}`);
  } catch {
    return null;
  }
}

/** The page the user is on, for the agent's context. */
const pageContext = computed(() => ({
  finding_id: route.params.findingId ? String(route.params.findingId) : null,
  section_id: route.params.sectionId ? String(route.params.sectionId) : null,
  note_id: route.params.noteId ? String(route.params.noteId) : null,
}));

async function refreshList() {
  const project = props.projectId;
  try {
    const now = await listThreads(project);
    if (project === props.projectId) threads.value = now;
  } catch (e) {
    toast.error(e);
  }
}

/** Shows what a chat does until its run ends; a stream that breaks before that is opened again. */
async function follow(id: string, tries = 0) {
  abort?.abort();
  abort = new AbortController();
  const { signal } = abort;
  const started = Date.now();
  let failure: Error | null = null;
  try {
    await followThread(id, state, signal);
  } catch (e) {
    failure = e as Error;
  }
  if (signal.aborted) return;
  const refused = failure instanceof ApiError && failure.status < 500;
  if (state.status === 'running' && !refused) {
    const again = Date.now() - started > 30_000 ? 0 : tries;
    return void window.setTimeout(() => !signal.aborted && void follow(id, again + 1), Math.min(1000 * 2 ** again, 30_000));
  }
  if (failure) {
    state.error = failure.message;
    state.status = null;
  }
  void refreshList();
}

/** Another one for each chat that is shown: an answer may come when somebody has gone on already. */
let visit = 0;
function reset() {
  visit++;
  abort?.abort();
  Object.assign(state, emptyState());
}

function newChat() {
  reset();
  remember(null);
  view.value = 'thread';
}

function showList() {
  view.value = 'list';
  refreshList();
}

function openThread(id: string) {
  reset();
  state.threadId = id;
  const t = threads.value.find((x) => x.id === id);
  if (t?.agent) mode.value = t.agent as typeof mode.value;
  if (t?.model && models.value.some((m) => m.id === t.model)) model.value = t.model;
  remember(id);
  view.value = 'thread';
  void follow(id);
}

/** False when the message was not taken. */
async function run(body: Parameters<typeof startRun>[0]): Promise<boolean> {
  const mine = visit;
  busy.value = true;
  try {
    const r = await startRun(body);
    if (mine !== visit) return true;
    state.status = 'running';
    state.error = null;
    state.interrupts = [];
    if (state.threadId !== r.thread_id) {
      state.threadId = r.thread_id;
      remember(r.thread_id);
    }
    void follow(r.thread_id);
    return true;
  } catch (e) {
    toast.error(e);
    return false;
  } finally {
    busy.value = false;
  }
}

/** Enter sends, unless it only takes what an input method suggests. */
function onEnter(e: KeyboardEvent, then: () => unknown) {
  if (e.isComposing) return;
  e.preventDefault();
  then();
}

async function send() {
  const text = input.value.trim();
  if (!text || running.value || busy.value) return;
  if (await run({ id: state.threadId, agent: mode.value, model: model.value, project: props.projectId, messages: [text], context: pageContext.value })) input.value = '';
}

async function answer(id: string, value: string) {
  if (busy.value) return;
  if (await run({ id: state.threadId, agent: mode.value, model: model.value, project: props.projectId, resume: { [id]: value }, context: pageContext.value })) otherAnswer.value = '';
}

async function stop() {
  if (!state.threadId) return;
  try {
    await cancelRun(state.threadId);
  } catch (e) {
    toast.error(e);
  }
}

async function remove(id: string) {
  try {
    await deleteThread(id);
    if (state.threadId === id) newChat();
    await refreshList();
    view.value = 'list';
  } catch (e) {
    toast.error(e);
  }
}

watch(
  () => state.messages.length + (state.messages[state.messages.length - 1]?.text?.length ?? 0),
  async () => {
    await nextTick();
    const el = scroller.value;
    if (el && el.scrollHeight - el.scrollTop - el.clientHeight < 200) el.scrollTop = el.scrollHeight;
  },
);

watch(
  () => props.projectId,
  async (project) => {
    reset();
    threads.value = [];
    await refreshList();
    if (project !== props.projectId) return;
    const last = remembered();
    if (last && threads.value.some((t) => t.id === last)) openThread(last);
    else view.value = 'thread';
  },
  { immediate: true },
);
onBeforeUnmount(() => abort?.abort());
</script>

<style scoped>
.chat-panel { min-height: 0; }
.msg-user { background: var(--ax-hover); padding: 6px 10px; white-space: pre-wrap; margin-left: 24px; }
.reasoning summary { cursor: pointer; }
.reasoning .pre { white-space: pre-wrap; padding-left: 12px; border-left: 2px solid rgba(var(--v-theme-on-surface), 0.12); }
.model-select { max-width: 170px; }
</style>
