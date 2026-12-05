// Client side of the real-time collaboration protocol (spec S11).
//
// A CollabSession keeps a live copy of a channel's data (`collab.init`) and applies the server's
// events in version order. Text fields are edited with CodeMirror change sets: local changes are
// applied at once, sent one batch per field at a time (the next batch waits for the server's
// confirmation and collects further typing meanwhile), and remote changes are rebased over the
// unconfirmed local ones the same way the server rebases (server changes first at equal
// positions). Other values are last-writer-wins per path.
//
// Transport: a websocket, or the HTTP fallback (`…/fallback/`, polling) when websockets are off
// or cannot be opened. After a connection loss the session reconnects with the same client id;
// unconfirmed changes are sent again through the fallback endpoint (the server ignores those it
// already applied) together with the events that were missed. When the server answers `resync`
// the data is loaded again.

import { reactive } from 'vue';
import { ChangeSet, EditorSelection, Text } from '@codemirror/state';
import { api, ApiError } from '@/api/client';
import type { CollabClientInfo, Comment, SelectionJSON } from '@/api/types';

export type ConnectionState = 'disconnected' | 'connecting' | 'connected' | 'fallback' | 'offline' | 'denied';
export type ReloadReason = 'permissions' | 'resync' | 'design';
export type ConnectOptions = { base: string; websockets?: boolean };
export type UpdateKeyOptions = { sort?: { id: number; order: number }[]; updateAwareness?: boolean };

export type CollabState<T> = {
  connection: ConnectionState;
  permissions: { read: boolean; write: boolean };
  data: T | null;
  version: number;
  clientId: string | null;
  clients: CollabClientInfo[];
  /** Local changes not yet confirmed by the server. */
  pending: number;
};

/** A remote cursor or selection in a text field. */
export type RemoteCursor = { clientId: string; color: string; name: string; selection: SelectionJSON };

type Msg = Record<string, unknown> & { type: string };

/** Sync state of one text field: one batch on the way, later typing collected meanwhile. */
type TextSync = { inflight: ChangeSet | null; inflightMsg: Msg | null; queued: ChangeSet | null; queuedSelection: SelectionJSON | null };

const CLOSE_FORBIDDEN = 4443;
const POLL_MS = 1500;
const PING_MS = 25000;

// ---- paths: `a.b.[2].c` ----

function segments(path: string): string[] {
  return path.split('.');
}
function index(seg: string): number | null {
  const m = /^\[(\d+)\]$/.exec(seg);
  return m ? Number(m[1]) : null;
}
export function getAt(root: unknown, path: string): unknown {
  let cur = root as Record<string, unknown> | unknown[] | null | undefined;
  for (const s of segments(path)) {
    if (cur == null || typeof cur !== 'object') return undefined;
    const i = index(s);
    cur = (i !== null && Array.isArray(cur) ? cur[i] : (cur as Record<string, unknown>)[s]) as typeof cur;
  }
  return cur;
}
function setAt(root: unknown, path: string, value: unknown): boolean {
  const segs = segments(path);
  let cur = root as Record<string, unknown>;
  for (const s of segs.slice(0, -1)) {
    const i = index(s);
    let next = (i !== null && Array.isArray(cur) ? (cur as unknown[])[i] : cur[s]) as Record<string, unknown> | undefined;
    if (next == null || typeof next !== 'object') {
      if (i !== null) return false;
      next = {};
      cur[s] = next;
    }
    cur = next;
  }
  const last = segs[segs.length - 1];
  const i = index(last);
  if (i !== null && Array.isArray(cur)) (cur as unknown[])[i] = value;
  else cur[last] = value;
  return true;
}
function deleteAt(root: unknown, path: string) {
  const segs = segments(path);
  const parent = segs.length > 1 ? getAt(root, segs.slice(0, -1).join('.')) : root;
  if (parent && typeof parent === 'object' && !Array.isArray(parent)) delete (parent as Record<string, unknown>)[segs[segs.length - 1]];
}
/** `path` is `prefix` or below it. */
export function within(path: string | null | undefined, prefix: string): boolean {
  return !!path && (path === prefix || path.startsWith(prefix + '.'));
}

/** Minimal change set turning `a` into `b` (common prefix and suffix kept, surrogate pairs intact). */
export function diffText(a: string, b: string): ChangeSet {
  let start = 0;
  const max = Math.min(a.length, b.length);
  while (start < max && a.charCodeAt(start) === b.charCodeAt(start)) start++;
  if (start > 0 && isHigh(a.charCodeAt(start - 1))) start--;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a.charCodeAt(endA - 1) === b.charCodeAt(endB - 1)) {
    endA--;
    endB--;
  }
  if (endA < a.length && isLow(a.charCodeAt(endA))) {
    endA++;
    endB++;
  }
  return ChangeSet.of([{ from: start, to: endA, insert: b.slice(start, endB) }], a.length, '\n');
}

/** Applies a change set to a plain string (only `\n` separates lines, as on the server). */
export function applyText(changes: ChangeSet, text: string): string {
  return changes.apply(Text.of(text.split('\n'))).sliceString(0, undefined, '\n');
}
const isHigh = (c: number) => c >= 0xd800 && c < 0xdc00;
const isLow = (c: number) => c >= 0xdc00 && c < 0xe000;

function mapSelection(sel: SelectionJSON, changes: ChangeSet): SelectionJSON {
  return { main: sel.main, ranges: sel.ranges.map((r) => ({ anchor: changes.mapPos(r.anchor, 1), head: changes.mapPos(r.head, 1) })) };
}
function selectionJSON(sel: EditorSelection | SelectionJSON | null | undefined): SelectionJSON | null {
  if (!sel) return null;
  if (sel instanceof EditorSelection) return sel.toJSON() as SelectionJSON;
  return sel;
}

export class CollabSession<T extends object> {
  readonly state: CollabState<T>;
  protected readonly kind: string;
  private base: string | null = null;
  private target: string | null = null;
  private useWebsockets = true;
  private ws: WebSocket | null = null;
  private generation = 0;
  private texts = new Map<string, TextSync>();
  /** Paths with update_key messages awaiting their echo, and the last message per path. */
  private keyCounts = new Map<string, number>();
  private keyMsgs = new Map<string, Msg>();
  private outbox: Msg[] = [];
  private polling = false;
  private pollTimer: number | null = null;
  private pingTimer: number | null = null;
  private retryTimer: number | null = null;
  private retries = 0;
  /** Events that arrived while missed events are fetched. */
  private holding: Msg[] | null = null;
  private remoteListeners = new Map<string, Set<(changes: ChangeSet) => void>>();
  private reloadListeners = new Set<(reason: ReloadReason) => void>();
  private settleWaiters: (() => void)[] = [];
  private awareness: { path: string | null; selection: SelectionJSON | null } = { path: null, selection: null };
  private awarenessTimer: number | null = null;
  protected createWaiters: { path: string; resolve: (v: unknown) => void; reject: (e: unknown) => void }[] = [];

  constructor(kind: string) {
    this.kind = kind;
    this.state = reactive({
      connection: 'disconnected',
      permissions: { read: false, write: false },
      data: null,
      version: 0,
      clientId: null,
      clients: [],
      pending: 0,
    }) as CollabState<T>;
  }

  get canWrite(): boolean {
    return this.state.permissions.write && this.state.connection !== 'denied';
  }

  // ---- connection ----

  /** Connects to `opts.base` (websocket path without trailing slash) for object `id`. */
  connect(id: string, opts: ConnectOptions) {
    if (this.target === id && this.base === opts.base && this.state.connection !== 'disconnected') return;
    this.disconnect();
    this.target = id;
    this.base = opts.base;
    this.useWebsockets = opts.websockets !== false;
    this.state.connection = 'connecting';
    this.open();
  }

  disconnect() {
    this.generation++;
    this.closeSocket();
    this.stopTimers();
    this.target = null;
    this.base = null;
    this.reset();
    this.state.connection = 'disconnected';
    this.state.data = null;
    this.state.clients = [];
    this.state.clientId = null;
    this.state.permissions = { read: false, write: false };
  }

  onReload(cb: (reason: ReloadReason) => void): () => void {
    this.reloadListeners.add(cb);
    return () => this.reloadListeners.delete(cb);
  }

  private reset() {
    this.texts.clear();
    this.keyCounts.clear();
    this.keyMsgs.clear();
    this.outbox = [];
    this.holding = null;
    for (const w of this.createWaiters) w.reject(new Error('Connection reset'));
    this.createWaiters = [];
    this.updatePending();
  }

  private stopTimers() {
    for (const t of [this.pollTimer, this.pingTimer, this.retryTimer, this.awarenessTimer]) if (t !== null) window.clearTimeout(t);
    this.pollTimer = this.pingTimer = this.retryTimer = this.awarenessTimer = null;
    this.polling = false;
  }

  private closeSocket() {
    const ws = this.ws;
    this.ws = null;
    if (ws) {
      ws.onopen = ws.onmessage = ws.onclose = ws.onerror = null;
      ws.close();
    }
  }

  private url(path: string, query = true): string {
    const q = query && this.state.clientId ? `?client_id=${encodeURIComponent(this.state.clientId)}` : '';
    return `${this.base}/${path}${q}`;
  }

  private open() {
    const gen = this.generation;
    if (!this.useWebsockets) {
      void this.startPolling(gen);
      return;
    }
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    let opened = false;
    const ws = new WebSocket(`${proto}//${location.host}${this.url('')}`);
    this.ws = ws;
    ws.onopen = () => {
      opened = true;
    };
    ws.onmessage = (e) => {
      if (gen !== this.generation) return;
      let msg: Msg;
      try {
        msg = JSON.parse(e.data as string) as Msg;
      } catch {
        return;
      }
      this.receive(msg, 'ws');
    };
    ws.onclose = (e) => {
      if (gen !== this.generation || this.ws !== ws) return;
      this.ws = null;
      if (this.pingTimer !== null) window.clearTimeout(this.pingTimer);
      if (e.code === CLOSE_FORBIDDEN) {
        this.denied();
        return;
      }
      if (!opened) {
        // The handshake was refused or the network is down: ask the fallback why.
        void this.probe(gen);
        return;
      }
      this.state.connection = 'offline';
      this.scheduleRetry(gen);
    };
  }

  /** The websocket could not be opened: no access, no network, or no websockets (proxy). */
  private async probe(gen: number) {
    try {
      const init = await api<Msg>('GET', this.url('fallback/'));
      if (gen !== this.generation) return;
      // Reachable over HTTP but not over a websocket (e.g. a proxy): poll instead.
      this.useWebsockets = false;
      this.polling = true;
      await this.onInit(init, 'fallback');
      this.schedulePoll(POLL_MS);
    } catch (e) {
      if (gen !== this.generation) return;
      if (e instanceof ApiError && [401, 403, 404].includes(e.status)) {
        this.state.connection = 'denied';
        this.state.permissions = { read: false, write: false };
        return;
      }
      this.state.connection = 'offline';
      this.scheduleRetry(gen);
    }
  }

  private scheduleRetry(gen: number) {
    const delay = Math.min(30000, 1000 * 2 ** Math.min(this.retries, 5));
    this.retries++;
    this.retryTimer = window.setTimeout(() => {
      if (gen === this.generation) this.open();
    }, delay);
  }

  /** Lost (write) access: show read-only, tell the page, then reconnect read-only if possible. */
  private denied() {
    this.state.connection = 'denied';
    this.state.permissions.write = false;
    this.reset();
    this.emitReload('permissions');
    const gen = this.generation;
    this.retryTimer = window.setTimeout(() => {
      if (gen === this.generation) this.open();
    }, 1500);
  }

  private emitReload(reason: ReloadReason) {
    for (const cb of this.reloadListeners) cb(reason);
  }

  /** Throws away local state and loads everything again. */
  resync(reason: ReloadReason = 'resync') {
    if (!this.base || !this.target) return;
    const gen = ++this.generation;
    this.closeSocket();
    this.stopTimers();
    this.reset();
    this.state.version = 0;
    this.state.connection = 'connecting';
    this.emitReload(reason);
    if (gen === this.generation) this.open();
  }

  private send(msg: Msg) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(msg));
    else if (this.polling) {
      this.outbox.push(msg);
      this.schedulePoll(50);
    }
    // Offline: text and key changes are kept and sent again after reconnecting.
  }

  private keepAlive(gen: number) {
    this.pingTimer = window.setTimeout(() => {
      if (gen !== this.generation) return;
      this.send({ type: 'ping' });
      this.keepAlive(gen);
    }, PING_MS);
  }

  // ---- polling (HTTP fallback) ----

  private async startPolling(gen: number) {
    try {
      const init = await api<Msg>('GET', this.url('fallback/'));
      if (gen !== this.generation) return;
      this.polling = true;
      await this.onInit(init, 'fallback');
      this.schedulePoll(POLL_MS);
    } catch (e) {
      if (gen !== this.generation) return;
      if (e instanceof ApiError && [401, 403, 404].includes(e.status)) {
        this.state.connection = 'denied';
        this.state.permissions = { read: false, write: false };
        return;
      }
      this.state.connection = 'offline';
      this.scheduleRetry(gen);
    }
  }

  private schedulePoll(ms: number) {
    if (!this.polling) return;
    if (this.pollTimer !== null) {
      if (ms > 100) return;
      window.clearTimeout(this.pollTimer);
    }
    const gen = this.generation;
    this.pollTimer = window.setTimeout(() => {
      this.pollTimer = null;
      if (gen === this.generation) void this.poll(gen);
    }, ms);
  }

  private async poll(gen: number) {
    const messages = this.outbox.splice(0);
    try {
      const res = await api<{ version: number; clients: CollabClientInfo[]; permissions?: { write: boolean }; messages: Msg[] }>('POST', this.url('fallback/', false), {
        version: this.state.version,
        client_id: this.state.clientId,
        messages,
      });
      if (gen !== this.generation) return;
      this.state.connection = 'fallback';
      this.retries = 0;
      for (const m of res.messages) this.receive(m, 'poll');
      if (gen !== this.generation) return;
      this.state.clients = res.clients ?? this.state.clients;
      if (res.permissions) this.state.permissions.write = res.permissions.write;
      this.schedulePoll(this.outbox.length ? 50 : POLL_MS);
    } catch (e) {
      if (gen !== this.generation) return;
      if (e instanceof ApiError && [401, 403, 404].includes(e.status)) {
        this.polling = false;
        this.denied();
        return;
      }
      // Unknown outcome: send the unconfirmed changes again with the next poll.
      this.state.connection = 'offline';
      this.outbox.unshift(...this.unconfirmedMessages());
      this.schedulePoll(Math.min(30000, 2000 * ++this.retries));
    }
  }

  // ---- incoming ----

  private receive(msg: Msg, via: 'ws' | 'poll') {
    if (msg.type === 'collab.init') {
      void this.onInit(msg, via === 'ws' ? 'connected' : 'fallback');
      return;
    }
    if (this.holding && typeof msg.version === 'number') {
      this.holding.push(msg);
      return;
    }
    this.dispatch(msg);
  }

  private async onInit(msg: Msg, connection: 'connected' | 'fallback') {
    const gen = this.generation;
    this.retries = 0;
    const hadData = this.state.data !== null && this.state.clientId === msg.client_id;
    this.state.clientId = msg.client_id as string;
    this.state.permissions = { read: true, write: !!(msg.permissions as { write?: boolean })?.write };
    this.state.clients = (msg.clients as CollabClientInfo[]) ?? [];
    if (connection === 'connected') this.keepAlive(gen);
    const unconfirmed = this.unconfirmedMessages();
    const local = unconfirmed.length > 0 || [...this.texts.values()].some((t) => t.queued);
    if (hadData && local && !this.polling) {
      // Reconnected with unsaved changes: send them again (duplicates are ignored) and fetch
      // what was missed since our version, then continue with the live events.
      this.holding = [];
      try {
        const res = await api<{ messages: Msg[] }>('POST', this.url('fallback/', false), { version: this.state.version, client_id: this.state.clientId, messages: unconfirmed });
        if (gen !== this.generation) return;
        for (const m of res.messages) this.dispatch(m);
      } catch {
        if (gen !== this.generation) return;
        this.holding = null;
        this.resync();
        return;
      }
      const held = this.holding ?? [];
      this.holding = null;
      for (const m of held) this.dispatch(m);
    } else {
      this.reset();
      this.state.version = msg.version as number;
      this.state.data = ((msg.data as T) ?? null) as CollabState<T>['data'];
      this.afterInit();
    }
    this.state.connection = connection;
    for (const path of this.texts.keys()) this.flushText(path);
    if (this.awareness.path) this.sendAwareness();
    this.updatePending();
  }

  /** Hook for subclasses (e.g. derived state). */
  protected afterInit() {}

  private dispatch(msg: Msg) {
    switch (msg.type) {
      case 'ping':
        return;
      case 'error':
        this.onError(msg);
        return;
      case 'collab.connect': {
        const c = msg.client as CollabClientInfo;
        if (c && !this.state.clients.some((x) => x.client_id === c.client_id)) this.state.clients.push(c);
        return;
      }
      case 'collab.disconnect':
        if (msg.client_id !== this.state.clientId) this.state.clients = this.state.clients.filter((c) => c.client_id !== msg.client_id);
        return;
      case 'collab.awareness': {
        const c = this.state.clients.find((x) => x.client_id === msg.client_id);
        if (c) {
          c.path = (msg.path as string | null) ?? null;
          c.selection = (msg.selection as SelectionJSON | null) ?? null;
        }
        return;
      }
    }
    if (typeof msg.version !== 'number') return;
    if (msg.version <= this.state.version) return;
    this.state.version = msg.version;
    const mine = !!msg.client_id && msg.client_id === this.state.clientId;
    const path = msg.path as string;
    switch (msg.type) {
      case 'collab.update_text':
        this.onText(path, msg, mine);
        break;
      case 'collab.update_key':
        this.onKey(path, msg.value, mine);
        break;
      case 'collab.create':
        this.applyCreate(path, msg.value, mine);
        break;
      case 'collab.delete':
        this.applyDelete(path);
        break;
      case 'collab.sort':
        this.applySort(path, (msg.sort as Record<string, unknown>[]) ?? []);
        break;
    }
    this.updatePending();
  }

  protected onError(msg: Msg) {
    const path = msg.path as string | undefined;
    const waiter = path ? this.createWaiters.findIndex((w) => w.path === path) : -1;
    if (waiter >= 0) {
      this.createWaiters.splice(waiter, 1)[0].reject(new Error(String(msg.message ?? 'Failed')));
      return;
    }
    if (msg.code === 'resync' || (path && (this.texts.has(path) || this.keyCounts.has(path)))) {
      // The server did not take a local change: start again from the stored data.
      this.resync();
      return;
    }
    console.warn('collaboration error', msg);
  }

  // ---- text ----

  private onText(path: string, msg: Msg, mine: boolean) {
    const sync = this.texts.get(path);
    if (mine && sync?.inflight) {
      // Our batch is stored: the next one can go.
      sync.inflight = null;
      sync.inflightMsg = null;
      if (!sync.queued) this.texts.delete(path);
      this.flushText(path);
      return;
    }
    if (mine) return;
    const doc = getAt(this.state.data, path);
    let text = typeof doc === 'string' ? doc : '';
    for (const u of (msg.updates as { changes: unknown }[]) ?? []) {
      let c: ChangeSet;
      try {
        c = ChangeSet.fromJSON(u.changes);
      } catch {
        this.resync();
        return;
      }
      if (sync?.inflight) {
        if (c.length !== sync.inflight.length) return this.resync();
        const c1 = c.map(sync.inflight.desc, true);
        sync.inflight = sync.inflight.map(c.desc, false);
        c = c1;
      }
      if (sync?.queued) {
        if (c.length !== sync.queued.length) return this.resync();
        const c2 = c.map(sync.queued.desc, true);
        sync.queued = sync.queued.map(c.desc, false);
        c = c2;
      }
      if (c.length !== text.length) return this.resync();
      text = applyText(c, text);
      this.afterTextChange(path, c);
      setAt(this.state.data, path, text);
      for (const cb of this.remoteListeners.get(path) ?? []) cb(c);
    }
  }

  /** A local text change (from an editor): applied at once, sent when the field is free. */
  updateText(path: string, changes: ChangeSet, selection?: EditorSelection | SelectionJSON | null) {
    if (!this.state.data || changes.empty) return;
    const doc = getAt(this.state.data, path);
    const text = typeof doc === 'string' ? doc : '';
    if (changes.length !== text.length) return this.resync();
    setAt(this.state.data, path, applyText(changes, text));
    this.afterTextChange(path, changes);
    let sync = this.texts.get(path);
    if (!sync) {
      sync = { inflight: null, inflightMsg: null, queued: null, queuedSelection: null };
      this.texts.set(path, sync);
    }
    sync.queued = sync.queued ? sync.queued.compose(changes) : changes;
    sync.queuedSelection = selectionJSON(selection);
    // The server announces the selection sent with the change to the others.
    if (sync.queuedSelection) this.awareness = { path, selection: sync.queuedSelection };
    this.flushText(path);
    this.updatePending();
  }

  /** Replace a text value (plain inputs): sent as a minimal change set. */
  setText(path: string, value: string) {
    if (!this.state.data) return;
    const doc = getAt(this.state.data, path);
    const text = typeof doc === 'string' ? doc : '';
    if (text === value) return;
    this.updateText(path, diffText(text, value));
  }

  private flushText(path: string) {
    const sync = this.texts.get(path);
    if (!sync || sync.inflight || !sync.queued) return;
    if (!this.isOnline()) return;
    const msg: Msg = {
      type: 'collab.update_text',
      path,
      version: this.state.version,
      updates: [{ changes: sync.queued.toJSON(), ...(sync.queuedSelection ? { selection: sync.queuedSelection } : {}) }],
    };
    sync.inflight = sync.queued;
    sync.inflightMsg = msg;
    sync.queued = null;
    sync.queuedSelection = null;
    this.send(msg);
  }

  private isOnline() {
    return (this.ws && this.ws.readyState === WebSocket.OPEN && this.holding === null) || this.polling;
  }

  /** Comments ranges and remote cursors follow text changes. */
  private afterTextChange(path: string, changes: ChangeSet) {
    const comments = (this.state.data as { comments?: Record<string, Comment> } | null)?.comments;
    if (comments) {
      for (const c of Object.values(comments)) {
        if (c.path !== path || !c.text_range) continue;
        const wasEmpty = c.text_range.from >= c.text_range.to;
        const from = changes.mapPos(c.text_range.from, 1);
        const to = Math.max(from, changes.mapPos(c.text_range.to, -1));
        c.text_range = !wasEmpty && from >= to ? null : { from, to };
      }
    }
    for (const c of this.state.clients) {
      if (c.client_id !== this.state.clientId && c.path === path && c.selection) c.selection = mapSelection(c.selection, changes);
    }
  }

  onRemoteChanges(path: string, cb: (changes: ChangeSet) => void): () => void {
    let set = this.remoteListeners.get(path);
    if (!set) {
      set = new Set();
      this.remoteListeners.set(path, set);
    }
    set.add(cb);
    return () => {
      set!.delete(cb);
      if (!set!.size) this.remoteListeners.delete(path);
    };
  }

  // ---- other values ----

  updateKey(path: string, value: unknown, opts: UpdateKeyOptions = {}) {
    if (!this.state.data) return;
    setAt(this.state.data, path, value);
    const msg: Msg = { type: 'collab.update_key', path, value, version: this.state.version, ...(opts.sort ? { sort: opts.sort } : {}) };
    this.keyCounts.set(path, (this.keyCounts.get(path) ?? 0) + 1);
    this.keyMsgs.set(path, msg);
    this.send(msg);
    if (opts.updateAwareness) this.setAwareness(path);
    this.updatePending();
  }

  private onKey(path: string, value: unknown, mine: boolean) {
    if (mine && this.keyCounts.has(path)) {
      const n = (this.keyCounts.get(path) ?? 1) - 1;
      if (n > 0) {
        this.keyCounts.set(path, n);
        return;
      }
      this.keyCounts.delete(path);
      this.keyMsgs.delete(path);
    } else if (this.keyCounts.has(path)) {
      // Our newer value is on its way and will win.
      return;
    }
    if (path === 'project.project_type') {
      this.resync('design');
      return;
    }
    if (path === 'project.readonly') {
      setAt(this.state.data, path, value);
      if (value) this.state.permissions.write = false;
      else this.resync('permissions');
      return;
    }
    setAt(this.state.data, path, value);
  }

  protected applyCreate(path: string, value: unknown, mine: boolean) {
    setAt(this.state.data, path, value);
    if (mine) {
      const prefix = path.split('.')[0];
      const i = this.createWaiters.findIndex((w) => w.path === prefix);
      if (i >= 0) this.createWaiters.splice(i, 1)[0].resolve(value);
    }
  }

  protected applyDelete(path: string) {
    deleteAt(this.state.data, path);
  }

  protected applySort(path: string, items: Record<string, unknown>[]) {
    const list = getAt(this.state.data, path) as Record<string, Record<string, unknown>> | undefined;
    if (!list) return;
    for (const it of items) {
      const obj = list[String(it.id)];
      if (!obj) continue;
      for (const [k, v] of Object.entries(it)) if (k !== 'id') obj[k] = v;
    }
  }

  /** Sends `collab.create` and resolves with the created value once the server stored it. */
  protected create(path: string, value: unknown): Promise<unknown> {
    if (!this.isOnline()) return Promise.reject(new Error('Not connected'));
    return new Promise((resolve, reject) => {
      this.createWaiters.push({ path, resolve, reject });
      this.send({ type: 'collab.create', path, value, version: this.state.version });
    });
  }

  // ---- awareness ----

  setAwareness(path: string | null, selection?: EditorSelection | SelectionJSON | null) {
    this.awareness = { path, selection: selectionJSON(selection) };
    if (this.awarenessTimer !== null) return;
    this.awarenessTimer = window.setTimeout(() => {
      this.awarenessTimer = null;
      this.sendAwareness();
    }, 80);
  }

  private sendAwareness() {
    if (!this.state.clientId) return;
    this.send({ type: 'collab.awareness', path: this.awareness.path, selection: this.awareness.selection });
    const me = this.state.clients.find((c) => c.client_id === this.state.clientId);
    if (me) {
      me.path = this.awareness.path;
      me.selection = this.awareness.selection;
    }
  }

  /** Other clients, optionally only those at or below `path`. */
  others(path?: string): CollabClientInfo[] {
    return this.state.clients.filter((c) => c.client_id !== this.state.clientId && (!path || within(c.path, path)));
  }

  remoteCursors(path: string): RemoteCursor[] {
    return this.state.clients
      .filter((c) => c.client_id !== this.state.clientId && c.path === path && c.selection?.ranges?.length)
      .map((c) => ({ clientId: c.client_id, color: c.client_color, name: c.user?.name || c.user?.username || 'Anonymous', selection: c.selection! }));
  }

  // ---- bookkeeping ----

  /** Messages of changes the server has not confirmed (sent again after reconnecting). */
  private unconfirmedMessages(): Msg[] {
    const out: Msg[] = [];
    for (const sync of this.texts.values()) if (sync.inflightMsg) out.push(sync.inflightMsg);
    for (const m of this.keyMsgs.values()) out.push(m);
    return out;
  }

  private updatePending() {
    let n = 0;
    for (const s of this.texts.values()) n += (s.inflight ? 1 : 0) + (s.queued ? 1 : 0);
    for (const c of this.keyCounts.values()) n += c;
    this.state.pending = n;
    if (n === 0 && this.settleWaiters.length) {
      const waiters = this.settleWaiters.splice(0);
      for (const w of waiters) w();
    }
  }

  /** Resolves when every local change is stored (rejects after `ms`). */
  settle(ms = 10000): Promise<void> {
    if (this.state.pending === 0 || this.state.connection === 'disconnected') return Promise.resolve();
    return new Promise((resolve, reject) => {
      const timer = window.setTimeout(() => {
        this.settleWaiters = this.settleWaiters.filter((w) => w !== done);
        reject(new Error('Changes are not saved yet (connection problem).'));
      }, ms);
      const done = () => {
        window.clearTimeout(timer);
        resolve();
      };
      this.settleWaiters.push(done);
    });
  }
}
