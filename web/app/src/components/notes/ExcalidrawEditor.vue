<template>
  <div class="excalidraw-wrap">
    <div v-if="HINTS[state]" class="excalidraw-status text-caption muted">{{ HINTS[state] }}</div>
    <div ref="host" class="excalidraw-host" />
  </div>
</template>

<script setup lang="ts">
// Drawing notes. Excalidraw is a React component, mounted on demand (its bundle is large).
// Sync protocol: every element carries `version`/`versionNonce`; changed elements are sent over
// the note's websocket, remote ones replace local copies when they are newer. The server stores
// the merged scene and sends back what it took, so what it does not have is known at any time.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useTheme } from 'vuetify';
import { api, ApiError } from '@/api/client';
import { useLeaveGuard } from '@/composables/unsaved';
import { useToastStore } from '@/stores/toast';

type Mark = { version: number; versionNonce: number };
type El = Mark & { id: string; type?: string; [k: string]: unknown };
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type ExcalidrawApi = any;

const PING_MS = 25_000;
const PONG_MS = 10_000;
const HINTS = {
  loading: 'Loading drawing…',
  ready: '',
  offline: 'Connection lost, reconnecting…',
  readonly: 'Live sync unavailable, showing the saved drawing (read-only)',
  unreadable: 'The drawing could not be loaded, trying again…',
  gone: 'You no longer have access to this drawing',
};

const props = defineProps<{ wsPath: string; restPath: string; readonly?: boolean }>();
const host = ref<HTMLElement>();
const state = ref<keyof typeof HINTS>('loading');
const theme = useTheme();
const toast = useToastStore();
const canWrite = ref(false);
const viewOnly = computed(() => !!props.readonly || !canWrite.value);

let root: import('react-dom/client').Root | null = null;
let excalidrawApi: ExcalidrawApi = null;
let render = () => {};
let ws: WebSocket | null = null;
let stopped = false;
let failures = 0;
/** What the server has, and what is on its way there. Only marks: Excalidraw changes its elements in place. */
const stored = new Map<string, Mark>();
const sent = new Map<string, Mark>();
/** Elements that arrived before Excalidraw could show them. */
let early: El[] = [];
let flushTimer: number | undefined;
let retryTimer: number | undefined;
let pingTimer: number | undefined;

const wins = (a: Mark, b: Mark | undefined) => !b || a.version > b.version || (a.version === b.version && a.versionNonce > b.versionNonce);
const mark = ({ version, versionNonce }: Mark): Mark => ({ version, versionNonce });
const scene = (): El[] => excalidrawApi?.getSceneElementsIncludingDeleted() ?? [];
const unsaved = () => (viewOnly.value ? [] : scene().filter((el) => wins(el, stored.get(el.id))));

function flush() {
  window.clearTimeout(flushTimer);
  flushTimer = undefined;
  if (ws?.readyState !== WebSocket.OPEN) return;
  const elements = unsaved().filter((el) => wins(el, sent.get(el.id)));
  if (!elements.length) return;
  ws.send(JSON.stringify({ type: 'collab.update_excalidraw', elements }));
  for (const el of elements) sent.set(el.id, mark(el));
}

function receive(elements: El[]) {
  for (const el of elements) if (wins(el, stored.get(el.id))) stored.set(el.id, mark(el));
  if (!excalidrawApi) return void early.push(...elements);
  const current = new Map(scene().map((el) => [el.id, el]));
  const newer = elements.filter((el) => wins(el, current.get(el.id)));
  for (const el of newer) current.set(el.id, el);
  if (newer.length) excalidrawApi.updateScene({ elements: [...current.values()] });
}

/** Pictures are not stored with a drawing: others, and the next visit, would show an empty frame. */
function onPaste(data: { elements?: readonly El[] }) {
  if (!data.elements?.some((el) => el.type === 'image')) return true;
  toast.push('Pictures cannot be put into a drawing. Add them to a text note.', 'warning');
  return false;
}

let mounting: Promise<void> | null = null;
const mount = () => (mounting ??= load());
async function load() {
  const [React, ReactDOM, ex] = await Promise.all([import('react'), import('react-dom/client'), import('@excalidraw/excalidraw')]);
  await import('@excalidraw/excalidraw/index.css');
  if (stopped || !host.value) return;
  root = ReactDOM.createRoot(host.value);
  const initial = early;
  early = [];
  const fixed = {
    initialData: { elements: initial, appState: { viewBackgroundColor: '#ffffff' } },
    excalidrawAPI: (a: ExcalidrawApi) => {
      excalidrawApi = a;
      receive(early.splice(0));
    },
    onChange: () => (flushTimer ??= window.setTimeout(flush, 150)),
    onPaste,
    UIOptions: { canvasActions: { loadScene: false, saveToActiveFile: false }, tools: { image: false } },
  };
  render = () => root!.render(React.createElement(ex.Excalidraw as never, { ...fixed, viewModeEnabled: viewOnly.value, theme: theme.global.current.value.dark ? 'dark' : 'light' } as never));
  render();
}
watch([viewOnly, () => theme.global.current.value.dark], () => render());

function connect() {
  if (stopped) return;
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(`${proto}//${location.host}${props.wsPath}`);
  let connected = false;
  ws = socket;
  socket.onmessage = async (e) => {
    if (socket !== ws) return;
    window.clearTimeout(pingTimer);
    pingTimer = window.setTimeout(ping, PING_MS);
    const msg = JSON.parse(e.data);
    if (msg.type === 'collab.init') {
      connected = true;
      failures = 0;
      const refused = !msg.permissions?.write && unsaved().length > 0;
      canWrite.value = !!msg.permissions?.write;
      receive(msg.elements as El[]);
      if (refused) {
        excalidrawApi?.updateScene({ elements: msg.elements });
        toast.push('This drawing cannot be changed any more. Your last changes were not saved.', 'warning');
      }
      await mount();
      if (socket !== ws) return;
      state.value = 'ready';
      // What was drawn while the connection was away.
      flush();
    } else if (msg.type === 'collab.update_excalidraw') {
      receive(msg.elements as El[]);
    }
  };
  socket.onclose = () => socket === ws && void lost(connected);
}
/** A connection can be gone without being closed: whoever does not answer is given up. */
function ping() {
  const socket = ws;
  if (socket?.readyState !== WebSocket.OPEN) return;
  socket.send(JSON.stringify({ type: 'ping' }));
  pingTimer = window.setTimeout(() => {
    if (socket !== ws) return;
    void lost(true);
    socket.close();
  }, PONG_MS);
}

async function lost(connected: boolean) {
  ws = null;
  window.clearTimeout(pingTimer);
  sent.clear();
  if (root) state.value = 'offline';
  if (!connected && !(await readSaved())) return;
  if (stopped) return;
  retryTimer = window.setTimeout(connect, Math.min(2000 * 2 ** failures++, 30_000));
}
/** Without a live connection the saved drawing is shown. False when somebody may not see it any more. */
async function readSaved(): Promise<boolean> {
  try {
    receive((await api<{ elements: El[] }>('GET', props.restPath)).elements);
    if (root) return true;
    await mount();
    state.value = 'readonly';
  } catch (e) {
    const status = e instanceof ApiError ? e.status : 0;
    // Signed out: whoever signs in again goes on here.
    if (status === 403 || status === 404) {
      canWrite.value = false;
      state.value = 'gone';
      return false;
    }
    if (!root) state.value = 'unreadable';
  }
  return true;
}

useLeaveGuard({
  isUnsaved: () => unsaved().length > 0,
  async settle() {
    flush();
    for (let i = 0; i < 30 && ws && unsaved().length; i++) await new Promise((done) => setTimeout(done, 100));
  },
});
onMounted(connect);
onBeforeUnmount(() => {
  flush();
  stopped = true;
  for (const timer of [flushTimer, retryTimer, pingTimer]) window.clearTimeout(timer);
  const socket = ws;
  ws = null;
  socket?.close();
  root?.unmount();
});
</script>

<style scoped>
.excalidraw-wrap { position: relative; height: calc(100vh - 272px); min-height: 420px; border: 1px solid rgba(var(--v-border-color), var(--v-border-opacity)); overflow: hidden; }
.excalidraw-host { position: absolute; inset: 0; }
.excalidraw-status { position: absolute; top: 4px; right: 8px; z-index: 5; background: rgb(var(--v-theme-surface)); padding: 2px 6px; }
</style>
