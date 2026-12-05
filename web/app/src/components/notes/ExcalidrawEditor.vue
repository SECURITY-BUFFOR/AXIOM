<template>
  <div class="excalidraw-wrap">
    <div v-if="state !== 'ready'" class="excalidraw-status text-caption muted">
      {{ state === 'loading' ? 'Loading drawing…' : state === 'readonly' ? 'Live sync unavailable, showing the saved drawing (read-only)' : 'Connection lost, reconnecting…' }}
    </div>
    <div ref="host" class="excalidraw-host" />
  </div>
</template>

<script setup lang="ts">
// Drawing notes. Excalidraw is a React component, mounted on demand (its bundle is large).
// Sync protocol: every element carries `version`/`versionNonce`; changed elements are sent over
// the note's websocket, remote ones replace local copies when they are newer. The server stores
// the merged scene, so reloading always shows the latest drawing.
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { api } from '@/api/client';
import { useTheme } from 'vuetify';

type El = { id: string; version: number; versionNonce: number; [k: string]: unknown };
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type ExcalidrawApi = any;

const props = defineProps<{ wsPath: string; restPath: string; readonly?: boolean }>();
const host = ref<HTMLElement>();
const state = ref<'loading' | 'ready' | 'offline' | 'readonly'>('loading');
const theme = useTheme();

let root: import('react-dom/client').Root | null = null;
let excalidrawApi: ExcalidrawApi = null;
let ws: WebSocket | null = null;
let stopped = false;
let canWrite = false;
let clientId = '';
const known = new Map<string, number>();
let outgoing = new Map<string, El>();
let flushTimer: number | undefined;
let reconnectTimer: number | undefined;
let renderComponent: ((elements: El[], viewOnly: boolean) => void) | null = null;

const wins = (a: El, b: El | undefined) => !b || a.version > b.version || (a.version === b.version && a.versionNonce > b.versionNonce);

function onLocalChange(elements: readonly El[]) {
  if (!canWrite) return;
  for (const el of elements) {
    if ((known.get(el.id) ?? -1) < el.version) {
      known.set(el.id, el.version);
      outgoing.set(el.id, el);
    }
  }
  if (outgoing.size && !flushTimer) flushTimer = window.setTimeout(flush, 150);
}

function flush() {
  flushTimer = undefined;
  if (!outgoing.size || ws?.readyState !== WebSocket.OPEN) return;
  ws.send(JSON.stringify({ type: 'collab.update_excalidraw', elements: [...outgoing.values()] }));
  outgoing = new Map();
}

function applyRemote(remote: El[]) {
  if (!excalidrawApi) return;
  const current = new Map<string, El>((excalidrawApi.getSceneElementsIncludingDeleted() as El[]).map((e) => [e.id, e]));
  let changed = false;
  for (const el of remote) {
    if (wins(el, current.get(el.id))) {
      current.set(el.id, el);
      known.set(el.id, el.version);
      changed = true;
    }
  }
  if (changed) excalidrawApi.updateScene({ elements: [...current.values()] });
}

async function mount(elements: El[], viewOnly: boolean) {
  const [React, ReactDOM, ex] = await Promise.all([import('react'), import('react-dom/client'), import('@excalidraw/excalidraw')]);
  await import('@excalidraw/excalidraw/index.css');
  if (stopped || !host.value) return;
  for (const e of elements) known.set(e.id, e.version);
  root = ReactDOM.createRoot(host.value);
  renderComponent = (els, ro) => {
    root!.render(
      React.createElement(ex.Excalidraw as never, {
        initialData: { elements: els, appState: { viewBackgroundColor: '#ffffff' } },
        excalidrawAPI: (a: ExcalidrawApi) => (excalidrawApi = a),
        onChange: (els2: readonly El[]) => onLocalChange(els2),
        viewModeEnabled: ro,
        theme: theme.global.current.value.dark ? 'dark' : 'light',
        UIOptions: { canvasActions: { loadScene: false, saveToActiveFile: false } },
      } as never),
    );
  };
  renderComponent(elements, viewOnly);
}

function connect() {
  if (stopped) return;
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(`${proto}//${location.host}${props.wsPath}`);
  ws = socket;
  socket.onmessage = async (e) => {
    const msg = JSON.parse(e.data);
    if (msg.type === 'collab.init') {
      clientId = msg.client_id;
      canWrite = !!msg.permissions?.write && !props.readonly;
      state.value = 'ready';
      if (!root) await mount(msg.elements as El[], !canWrite);
      else applyRemote(msg.elements as El[]);
    } else if (msg.type === 'collab.update_excalidraw' && msg.client_id !== clientId) {
      applyRemote(msg.elements as El[]);
    }
  };
  socket.onclose = async () => {
    if (socket !== ws || stopped) return;
    ws = null;
    if (!root) {
      // Never connected: show the stored drawing read-only.
      state.value = 'readonly';
      const data = await api<{ elements: El[] }>('GET', props.restPath).catch(() => ({ elements: [] }));
      await mount(data.elements, true);
      return;
    }
    state.value = 'offline';
    reconnectTimer = window.setTimeout(connect, 2000);
  };
}

onMounted(connect);
watch(() => props.wsPath, () => {
  ws?.close();
  ws = null;
  known.clear();
  root?.unmount();
  root = null;
  excalidrawApi = null;
  state.value = 'loading';
  connect();
});
onBeforeUnmount(() => {
  stopped = true;
  flush();
  window.clearTimeout(flushTimer);
  window.clearTimeout(reconnectTimer);
  ws?.close();
  root?.unmount();
});
</script>

<style scoped>
.excalidraw-wrap { position: relative; height: calc(100vh - 272px); min-height: 420px; border: 1px solid rgba(var(--v-border-color), var(--v-border-opacity)); border-radius: 4px; overflow: hidden; }
.excalidraw-host { position: absolute; inset: 0; }
.excalidraw-status { position: absolute; top: 4px; right: 8px; z-index: 5; background: rgb(var(--v-theme-surface)); padding: 2px 6px; border-radius: 3px; }
</style>
