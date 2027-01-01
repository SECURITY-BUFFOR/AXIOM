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
// the data is loaded again and the local changes are put on top of it. A change that the server
// refuses takes back its own field only.
//
// What happens to local changes is checked by `engine.check.mjs`.

import { reactive } from 'vue';
import { ChangeSet, EditorSelection, Text } from '@codemirror/state';
import { api, ApiError } from '@/api/client';
import type { CollabClientInfo, Comment, SelectionJSON } from '@/api/types';

export type ConnectionState = 'disconnected' | 'connecting' | 'connected' | 'fallback' | 'offline' | 'denied';
export type ReloadReason = 'permissions' | 'resync' | 'design';
export type ConnectOptions = { base: string; websockets?: boolean };
/** `sort` says for each entry of a list where it is now (`order`), or that it is gone (null). */
export type UpdateKeyOptions = { sort?: { id: number; order: number | null }[]; updateAwareness?: boolean };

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
type TextSync = {
  /** The text without the local changes. */
  stored: string;
  inflight: ChangeSet | null;
  inflightMsg: Msg | null;
  queued: ChangeSet | null;
  queuedSelection: SelectionJSON | null;
  /** The text was replaced while a batch was on the way: that one will be refused, `queued` has it, too. */
  overtaken: boolean;
  /** Refused and put on top of newer data already once. */
  retried: boolean;
};
/** A value that is on its way: how often, the last message, and what the server had before. */
type KeySync = { stored: unknown; count: number; msg: Msg };

const CLOSE_FORBIDDEN = 4443;
const POLL_MS = 1500;
const PING_MS = 25000;
/** How long the answer to a ping may take. */
const PONG_MS = 10000;
/** First pause before a session that polls tries a websocket again. */
const UPGRADE_MS = 60000;
const NO_ACCESS = [401, 403, 404];

// ---- paths: `a.b.[2].c` ----

function segments(path: string): string[] {
  return path.split('.');
}
function index(seg: string): number | null {
  const m = /^\[(\d+)\]$/.exec(seg);
  return m ? Number(m[1]) : null;
}
function getAt(root: unknown, path: string): unknown {
  let cur = root as Record<string, unknown> | unknown[] | null | undefined;
  for (const s of segments(path)) {
    if (cur == null || typeof cur !== 'object') return undefined;
    const i = index(s);
    cur = (i !== null && Array.isArray(cur) ? cur[i] : (cur as Record<string, unknown>)[s]) as typeof cur;
  }
  return cur;
}
/** Creates objects that are missing on the way, but not the finding or note itself. */
function setAt(root: unknown, path: string, value: unknown): boolean {
  const segs = segments(path);
  let cur = root as Record<string, unknown>;
  for (const [depth, s] of segs.slice(0, -1).entries()) {
    const i = index(s);
    let next = (i !== null && Array.isArray(cur) ? (cur as unknown[])[i] : cur[s]) as Record<string, unknown> | undefined;
    if (next == null || typeof next !== 'object') {
      if (i !== null || depth < 2) return false;
      next = {};
      cur[s] = next;
    }
    cur = next;
  }
  const last = segs[segs.length - 1];
  const i = index(last);
  if (i !== null && Array.isArray(cur)) {
    if (i >= cur.length) return false;
    cur[i] = value;
  } else cur[last] = value;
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

/**
 * Editors count a line break as one character, also where an imported text has two (`\r\n`): the
 * first change makes one of them.
 */
function forStored(text: string, changes: ChangeSet): ChangeSet {
  if (changes.length === text.length || !text.includes('\r')) return changes;
  const breaks = Array.from(text.matchAll(/\r(\n?)/g), (m) => ({ from: m.index, to: m.index + 1, insert: m[1] ? '' : '\n' }));
  const unified = ChangeSet.of(breaks, text.length, '\n');
  return unified.newLength === changes.length ? unified.compose(changes) : changes;
}

/** Applies a change set to a plain string (only `\n` separates lines, as on the server). */
export function applyText(changes: ChangeSet, text: string): string {
  return changes.apply(Text.of(text.split('\n'))).sliceString(0, undefined, '\n');
}
const isHigh = (c: number) => c >= 0xd800 && c < 0xdc00;
const isLow = (c: number) => c >= 0xdc00 && c < 0xe000;

/** Positions come from others and from stored comments: they may be behind the end of the text. */
const mapPos = (pos: number, changes: ChangeSet, side: number) => changes.mapPos(Math.max(0, Math.min(pos, changes.length)), side);
function mapSelection(sel: SelectionJSON, changes: ChangeSet): SelectionJSON {
  return { main: sel.main, ranges: sel.ranges.map((r) => ({ anchor: mapPos(r.anchor, changes, 1), head: mapPos(r.head, changes, 1) })) };
}
/** The selection of somebody else, if it is one. */
function receivedSelection(value: unknown): SelectionJSON | null {
  const ranges = (value as SelectionJSON | null)?.ranges;
  const valid = Array.isArray(ranges) && ranges.every((r) => Number.isFinite(r?.anchor) && Number.isFinite(r?.head));
  return valid ? (value as SelectionJSON) : null;
}
const canWriteAfter = (init: Msg) => !!(init.permissions as { write?: boolean } | undefined)?.write;
function selectionJSON(sel: EditorSelection | SelectionJSON | null | undefined): SelectionJSON | null {
  if (!sel) return null;
  if (sel instanceof EditorSelection) return sel.toJSON() as SelectionJSON;
  return sel;
}

/** Sessions that wait until somebody is signed in again. */
const signedOut = new Set<() => void>();
/** Somebody is signed in again: open sessions connect and send what was kept. */
export function signedInAgain() {
  const waiting = [...signedOut];
  signedOut.clear();
  for (const connect of waiting) connect();
}

export class CollabSession<T extends object> {
  readonly state: CollabState<T>;
  private base: string | null = null;
  private target: string | null = null;
  private useWebsockets = true;
  private ws: WebSocket | null = null;
  private generation = 0;
  private texts = new Map<string, TextSync>();
  /** Values awaiting their echo, the last one set at the end. */
  private keys = new Map<string, KeySync>();
  private outbox: Msg[] = [];
  private polling = false;
  /** A poll is waiting for its answer. */
  private asking = false;
  private pollTimer: number | null = null;
  private upgradeTimer: number | null = null;
  private upgrades = 0;
  private pingTimer: number | null = null;
  private retryTimer: number | null = null;
  private retries = 0;
  /** Events that arrived while missed events are fetched. */
  private holding: Msg[] | null = null;
  private remoteListeners = new Map<string, Set<(changes: ChangeSet) => void>>();
  private reloadListeners = new Set<(reason: ReloadReason) => void>();
  private refusedListeners = new Set<(message: string) => void>();
  private settleWaiters: (() => void)[] = [];
  private awareness: { path: string | null; selection: SelectionJSON | null } = { path: null, selection: null };
  private awarenessTimer: number | null = null;
  protected createWaiters: { path: string; resolve: (v: unknown) => void; reject: (e: unknown) => void }[] = [];

  constructor() {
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
    signedOut.delete(this.signedIn);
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

  /** Calls `cb` with the reason when a local change was not taken and its field was set back. */
  onRefused(cb: (message: string) => void): () => void {
    this.refusedListeners.add(cb);
    return () => this.refusedListeners.delete(cb);
  }

  private reset() {
    this.texts.clear();
    this.keys.clear();
    this.outbox = [];
    this.holding = null;
    this.failCreates();
    this.updatePending();
  }

  /** Whatever was being created: its answer will not come any more. */
  private failCreates() {
    for (const w of this.createWaiters.splice(0)) w.reject(new Error('The connection was lost before the server answered.'));
  }

  private stopTimers() {
    for (const t of [this.pollTimer, this.upgradeTimer, this.pingTimer, this.retryTimer, this.awarenessTimer]) if (t !== null) window.clearTimeout(t);
    this.pollTimer = this.upgradeTimer = this.pingTimer = this.retryTimer = this.awarenessTimer = null;
    this.polling = false;
    this.asking = false;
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
      void this.probe(gen);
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
      if (this.pingTimer !== null) this.keepAlive(gen);
      this.receive(msg, 'ws');
    };
    ws.onclose = (e) => {
      if (gen !== this.generation || this.ws !== ws) return;
      this.ws = null;
      // The handshake was refused or the network is down: ask over HTTP why.
      if (!opened) void this.probe(gen);
      else if (e.code === CLOSE_FORBIDDEN) void this.askForAccess(gen);
      else this.lost(gen);
    };
  }

  /** The connection is gone: local changes are kept, and it is tried again. */
  private lost(gen: number) {
    this.closeSocket();
    this.offline();
    this.scheduleRetry(gen);
  }

  private offline() {
    if (this.pingTimer !== null) window.clearTimeout(this.pingTimer);
    this.pingTimer = null;
    this.holding = null;
    this.state.connection = 'offline';
    this.state.clients = [];
    this.failCreates();
  }

  /** No websocket (they are off, a proxy lets none through, no network): polls over HTTP if that works. */
  private async probe(gen: number) {
    try {
      const init = await api<Msg>('GET', this.url('fallback/'));
      if (gen !== this.generation) return;
      this.polling = true;
      await this.onInit(init, 'fallback');
      if (gen !== this.generation) return;
      this.schedulePoll(POLL_MS);
      this.scheduleUpgrade(gen);
    } catch (e) {
      if (gen === this.generation) this.unreachable(e, gen);
    }
  }

  /** A request of its own did not work: there is no connection, nobody is signed in, or no access. */
  private unreachable(e: unknown, gen: number) {
    const status = e instanceof ApiError ? e.status : 0;
    if (!NO_ACCESS.includes(status)) return this.lost(gen);
    this.stopTimers();
    this.closeSocket();
    if ((e as ApiError).code === 'not_authenticated') {
      // Local changes are kept until somebody is signed in again.
      this.offline();
      signedOut.add(this.signedIn);
      return;
    }
    this.reset();
    this.state.connection = 'denied';
    this.state.permissions = { read: false, write: false };
  }

  private readonly signedIn = () => {
    this.retries = 0;
    this.state.connection = 'connecting';
    this.open();
  };

  /** The server ended the connection or refused a request: signed out, no access, or read-only now. */
  private async askForAccess(gen: number) {
    this.stopTimers();
    this.offline();
    try {
      const init = await api<Msg>('GET', this.url('fallback/'));
      if (gen !== this.generation) return;
      if (!canWriteAfter(init)) {
        this.reset();
        this.state.version = 0;
        this.state.permissions.write = false;
        this.emitReload('permissions');
      }
      this.retryTimer = window.setTimeout(() => {
        if (gen === this.generation) this.open();
      }, 1500);
    } catch (e) {
      if (gen !== this.generation) return;
      this.unreachable(e, gen);
      if (this.state.connection === 'denied') this.emitReload('permissions');
    }
  }

  private scheduleRetry(gen: number) {
    const delay = Math.min(30000, 1000 * 2 ** Math.min(this.retries, 5));
    this.retries++;
    this.retryTimer = window.setTimeout(() => {
      if (gen === this.generation) this.open();
    }, delay);
  }

  /** Perhaps there was no websocket only for the moment, e.g. while the server was starting. */
  private scheduleUpgrade(gen: number) {
    if (!this.useWebsockets) return;
    const attempt = () => {
      if (gen !== this.generation) return;
      if (this.asking || this.outbox.length || this.createWaiters.length) {
        this.upgradeTimer = window.setTimeout(attempt, POLL_MS);
        return;
      }
      this.stopTimers();
      this.open();
    };
    this.upgradeTimer = window.setTimeout(attempt, UPGRADE_MS * 2 ** Math.min(this.upgrades++, 4));
  }

  private emitReload(reason: ReloadReason) {
    for (const cb of this.reloadListeners) cb(reason);
  }

  /** Loads everything again and puts the local changes on top of it. */
  resync(reason: ReloadReason = 'resync') {
    if (!this.base || !this.target) return;
    const gen = ++this.generation;
    this.closeSocket();
    this.stopTimers();
    this.outbox = [];
    this.holding = null;
    this.failCreates();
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

  /** Asks for a sign of life after a while without one. Browsers notice a dead connection only after minutes. */
  private keepAlive(gen: number) {
    if (this.pingTimer !== null) window.clearTimeout(this.pingTimer);
    this.pingTimer = window.setTimeout(() => {
      if (gen !== this.generation) return;
      this.send({ type: 'ping' });
      this.pingTimer = window.setTimeout(() => {
        if (gen === this.generation) this.lost(gen);
      }, PONG_MS);
    }, PING_MS);
  }

  // ---- polling (HTTP fallback) ----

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
    this.asking = true;
    try {
      const res = await api<{ version: number; clients: CollabClientInfo[]; permissions?: { write: boolean }; messages: Msg[] }>('POST', this.url('fallback/', false), {
        version: this.state.version,
        client_id: this.state.clientId,
        messages,
      });
      if (gen !== this.generation) return;
      this.asking = false;
      this.state.connection = 'fallback';
      this.retries = 0;
      for (const m of res.messages) this.receive(m, 'poll');
      if (gen !== this.generation) return;
      this.state.clients = res.clients ?? this.state.clients;
      if (res.permissions) this.state.permissions.write = res.permissions.write;
      this.schedulePoll(this.outbox.length ? 50 : POLL_MS);
    } catch (e) {
      if (gen !== this.generation) return;
      this.asking = false;
      if (e instanceof ApiError && NO_ACCESS.includes(e.status)) {
        void this.askForAccess(gen);
        return;
      }
      // Unknown outcome: send the unconfirmed changes again with the next poll.
      this.offline();
      this.outbox = this.unconfirmedMessages();
      this.updatePending();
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
    const continues = this.state.data !== null && this.state.version > 0 && this.state.clientId === msg.client_id;
    this.state.clientId = msg.client_id as string;
    this.state.permissions = { read: true, write: canWriteAfter(msg) };
    this.state.clients = ((msg.clients as CollabClientInfo[]) ?? []).map((c) => ({ ...c, selection: receivedSelection(c.selection) }));
    if (connection === 'connected') {
      this.upgrades = 0;
      this.keepAlive(gen);
    }
    const local = this.texts.size > 0 || this.keys.size > 0;
    if (local && continues) {
      // Reconnected with unsaved changes: send them again (duplicates are ignored) and fetch
      // what was missed since our version, then continue with the live events.
      this.holding = [];
      try {
        const res = await api<{ messages: Msg[] }>('POST', this.url('fallback/', false), { version: this.state.version, client_id: this.state.clientId, messages: this.unconfirmedMessages() });
        if (gen !== this.generation) return;
        for (const m of res.messages) this.dispatch(m);
        if (gen !== this.generation) return;
      } catch (e) {
        if (gen !== this.generation) return;
        if (e instanceof ApiError && NO_ACCESS.includes(e.status)) {
          this.closeSocket();
          void this.askForAccess(gen);
        } else {
          this.stopTimers();
          this.lost(gen);
        }
        return;
      }
      const held = this.holding ?? [];
      this.holding = null;
      for (const m of held) this.dispatch(m);
      if (gen !== this.generation) return;
    } else {
      this.state.version = msg.version as number;
      this.state.data = ((msg.data as T) ?? null) as CollabState<T>['data'];
      if (local) this.restore();
    }
    this.state.connection = connection;
    for (const path of this.texts.keys()) this.flushText(path);
    if (this.awareness.path) this.sendAwareness();
    this.updatePending();
  }

  /** Puts the local changes on top of data that was loaded anew, and sends the values again. */
  private restore() {
    for (const [path, key] of this.keys) {
      key.stored = getAt(this.state.data, path);
      if (this.state.permissions.write && setAt(this.state.data, path, key.msg.value)) {
        key.count = 1;
        key.msg.version = this.state.version;
        this.send(key.msg);
      } else this.drop(this.keys, path);
    }
    for (const [path, sync] of this.texts) {
      if (sync.inflight && !sync.overtaken && getAt(this.state.data, path) === applyText(sync.inflight, sync.stored)) this.confirm(sync);
      if (!this.state.permissions.write || !this.rebase(path, sync)) this.drop(this.texts, path);
    }
  }

  /** There is no place for a local change any more. */
  private drop(local: Map<string, unknown>, path: string) {
    local.delete(path);
    this.tellRefused('What you were editing was removed or replaced meanwhile. Your last change there was not saved.');
  }

  private tellRefused(message: string) {
    for (const cb of this.refusedListeners) cb(message);
  }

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
          c.selection = receivedSelection(msg.selection);
        }
        return;
      }
    }
    if (typeof msg.version !== 'number') return;
    if (msg.version <= this.state.version) return;
    this.state.version = msg.version;
    const mine = !!msg.client_id && msg.client_id === this.state.clientId;
    const path = msg.path as string;
    const [kind, id, ...below] = segments(path);
    if (below.length && !getAt(this.state.data, `${kind}.${id}`)) {
      // Something that we do not know, e.g. a note that was moved to where we may see it.
      this.resync();
      return;
    }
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
    const sync = path ? this.texts.get(path) : undefined;
    if (sync?.overtaken) {
      sync.overtaken = false;
      sync.inflight = null;
      this.flushText(path!);
    } else if (msg.code === 'resync' && (!path || (sync && !sync.retried))) {
      if (sync) sync.retried = true;
      this.resync();
    } else if (path && (sync || this.keys.has(path))) this.refuse(path, String(msg.message ?? 'A change was not saved.'));
    else console.warn('collaboration error', msg);
    this.updatePending();
  }

  /** The server did not take a change: its field gets back what is stored, everything else stays. */
  private refuse(path: string, message: string) {
    const sync = this.texts.get(path);
    if (sync) {
      this.texts.delete(path);
      const text = getAt(this.state.data, path);
      if (!this.isReplaced(path) && typeof text === 'string') {
        this.afterTextChange(path, diffText(text, sync.stored));
        setAt(this.state.data, path, sync.stored);
      }
    } else {
      const { stored } = this.keys.get(path)!;
      this.keys.delete(path);
      this.setStored(path, stored);
    }
    this.tellRefused(message);
  }

  // ---- text ----

  private onText(path: string, msg: Msg, mine: boolean) {
    const sync = this.texts.get(path);
    if (mine && sync?.inflight) {
      // Our batch is stored: the next one can go.
      this.confirm(sync);
      if (!sync.queued) this.texts.delete(path);
      this.flushText(path);
      return;
    }
    // Our value for all of it is on its way and will win.
    if (mine || this.isReplaced(path)) return;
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
      if (sync) {
        if (c.length !== sync.stored.length) return this.resync();
        sync.stored = applyText(c, sync.stored);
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

  /** The batch on the way is stored. */
  private confirm(sync: TextSync) {
    sync.stored = applyText(sync.inflight!, sync.stored);
    sync.inflight = null;
    sync.inflightMsg = null;
    sync.retried = false;
  }

  /** `state.data` has another stored text now: puts the local changes on top. False when there is no text. */
  private rebase(path: string, sync: TextSync): boolean {
    const text = getAt(this.state.data, path) ?? '';
    if (typeof text !== 'string') return false;
    const local = sync.inflight && sync.queued ? sync.inflight.compose(sync.queued) : (sync.inflight ?? sync.queued);
    if (!local) return false;
    const mapped = local.map(diffText(sync.stored, text), false);
    if (!setAt(this.state.data, path, applyText(mapped, text))) return false;
    this.afterTextChange(path, mapped);
    Object.assign(sync, { stored: text, inflight: null, inflightMsg: null, queued: mapped, overtaken: false });
    return true;
  }

  /**
   * A local text change (from an editor): applied at once, sent when the field is free. False when
   * it does not fit the text here or nothing may be changed.
   */
  updateText(path: string, change: ChangeSet, selection?: EditorSelection | SelectionJSON | null): boolean {
    if (!this.state.data || !this.canWrite) return false;
    const doc = getAt(this.state.data, path) ?? '';
    if (typeof doc !== 'string') return false;
    const changes = forStored(doc, change);
    if (changes.length !== doc.length) return false;
    if (changes.empty) return true;
    const text = applyText(changes, doc);
    if (this.setMissingParent(path, text)) return true;
    if (!setAt(this.state.data, path, text)) return false;
    // The change is kept first: nothing after this may lose it.
    let sync = this.texts.get(path);
    if (!sync) {
      sync = { stored: doc, inflight: null, inflightMsg: null, queued: null, queuedSelection: null, overtaken: false, retried: false };
      this.texts.set(path, sync);
    }
    sync.queued = sync.queued ? sync.queued.compose(changes) : changes;
    sync.queuedSelection = selectionJSON(selection);
    this.afterTextChange(path, changes);
    // The server announces the selection sent with the change to the others.
    if (sync.queuedSelection) this.awareness = { path, selection: sync.queuedSelection };
    this.flushText(path);
    this.updatePending();
    return true;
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
    // The server refuses changes of a text that is replaced: they go after the new value.
    if (!this.isOnline() || this.isReplaced(path)) return;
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
    return this.holding === null && ((this.ws && this.ws.readyState === WebSocket.OPEN) || this.polling);
  }

  /** A value for `path` or something around it is on its way. */
  private isReplaced(path: string): boolean {
    for (const key of this.keys.keys()) if (within(path, key)) return true;
    return false;
  }

  /** Comments ranges and remote cursors follow text changes. */
  private afterTextChange(path: string, changes: ChangeSet) {
    const comments = (this.state.data as { comments?: Record<string, Comment> } | null)?.comments;
    if (comments) {
      for (const c of Object.values(comments)) {
        if (c.path !== path || !c.text_range) continue;
        const wasEmpty = c.text_range.from >= c.text_range.to;
        const from = mapPos(c.text_range.from, changes, 1);
        const to = Math.max(from, mapPos(c.text_range.to, changes, -1));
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
    if (!this.state.data || !this.canWrite) return;
    if (this.setMissingParent(path, value)) return;
    const before = this.keys.get(path);
    const stored = before ? before.stored : getAt(this.state.data, path);
    if (!setAt(this.state.data, path, value)) return;
    // The new value has what was typed below it.
    for (const [p, sync] of this.texts) {
      if (!within(p, path)) continue;
      sync.queued = null;
      if (!sync.inflight || sync.overtaken) this.texts.delete(p);
    }
    const msg: Msg = { type: 'collab.update_key', path, value, version: this.state.version, ...(opts.sort ? { sort: opts.sort } : {}) };
    this.keys.delete(path);
    this.keys.set(path, { stored, count: (before?.count ?? 0) + 1, msg });
    this.send(msg);
    if (opts.updateAwareness) this.setAwareness(path);
    this.updatePending();
  }

  /**
   * An object that is not stored yet (a field that was added to the design later) has no place for
   * values below it: the object is set, with the value in it.
   */
  private setMissingParent(path: string, value: unknown): boolean {
    const segs = segments(path);
    for (let end = 3; end < segs.length; end++) {
      const parent = segs.slice(0, end).join('.');
      if (getAt(this.state.data, parent) != null) continue;
      const below = segs.slice(end);
      if (below.some((s) => index(s) !== null)) return false;
      this.updateKey(parent, below.reduceRight<unknown>((inner, s) => ({ [s]: inner }), value));
      return true;
    }
    return false;
  }

  protected onKey(path: string, value: unknown, mine: boolean) {
    const key = this.keys.get(path);
    if (key) {
      key.stored = value;
      if (mine) key.count--;
      // Our newer value is on its way and will win.
      if (!mine || key.count > 0) return;
      this.keys.delete(path);
    }
    if (this.isReplaced(path)) return;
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
    this.setStored(path, value);
  }

  /** A value of the server replaces what was there; local changes below it stay. */
  private setStored(path: string, value: unknown) {
    setAt(this.state.data, path, value);
    for (const [p, key] of this.keys) {
      if (!within(p, path)) continue;
      key.stored = getAt(this.state.data, p);
      if (!setAt(this.state.data, p, key.msg.value)) this.drop(this.keys, p);
    }
    for (const [p, sync] of this.texts) {
      if (!within(p, path)) continue;
      const underway = !!sync.inflight;
      if (!this.rebase(p, sync)) this.drop(this.texts, p);
      else if (underway) {
        // The server had the other text when our batch came, or will have it: that one is refused.
        sync.inflight = ChangeSet.empty(sync.stored.length);
        sync.overtaken = true;
      } else this.flushText(p);
    }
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
    for (const local of [this.texts, this.keys]) for (const p of local.keys()) if (within(p, path)) local.delete(p);
  }

  protected applySort(path: string, items: Record<string, unknown>[]) {
    const list = getAt(this.state.data, path) as Record<string, Record<string, unknown>> | undefined;
    if (!list) return;
    // Something that we do not know was moved to where we may see it.
    if (items.some((it) => !list[String(it.id)])) return this.resync();
    // The order names everything that we may see.
    const named = new Set(items.map((it) => String(it.id)));
    for (const id of Object.keys(list)) if (!named.has(id)) this.applyDelete(`${path}.${id}`);
    for (const it of items) {
      for (const [k, v] of Object.entries(it)) if (k !== 'id') list[String(it.id)][k] = v;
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

  /** Changes the server has not confirmed, to be sent again: one message for each field from now on. */
  private unconfirmedMessages(): Msg[] {
    const out: Msg[] = [];
    for (const sync of this.texts.values()) {
      if (sync.inflightMsg) out.push(sync.inflightMsg);
      else sync.inflight = null; // its refusal went with the connection
      sync.overtaken = false;
    }
    for (const key of this.keys.values()) {
      key.count = 1;
      out.push(key.msg);
    }
    return out;
  }

  private updatePending() {
    let n = 0;
    for (const s of this.texts.values()) n += (s.inflight ? 1 : 0) + (s.queued ? 1 : 0);
    for (const key of this.keys.values()) n += key.count;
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
