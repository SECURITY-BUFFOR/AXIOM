// Checks web/app/src/collab/engine.ts with a scripted server: what happens to local changes when
// the connection is lost, a change is refused, or others change the same place.
//
// Run from the repository root (Node 22.18+ / 23.6+, which load .ts files directly):
//   node web/app/src/collab/engine.check.mjs
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

const client = `
export class ApiError extends Error { constructor(status, data) { super('HTTP ' + status); this.status = status; this.data = data; this.code = data?.code; } }
export const api = (method, path, body) => globalThis.server(method, path, body);`;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === '@/api/client') return { url: `data:text/javascript,${encodeURIComponent(client)}`, shortCircuit: true };
    return next(context.parentURL?.endsWith('.ts') && specifier.startsWith('./') ? `${specifier}.ts` : specifier, context);
  },
});

// ---- a clock and websockets that do only what a check tells them ----

let now = 0;
let timers = [];
globalThis.window = {
  setTimeout: (run, ms) => (timers.push({ run, at: now + ms }), timers.at(-1)),
  clearTimeout: (timer) => (timers = timers.filter((t) => t !== timer)),
};
globalThis.location = { protocol: 'http:', host: 'axiom' };
const settled = () => new Promise((done) => setImmediate(done));
async function wait(ms) {
  await settled();
  const end = now + ms;
  for (;;) {
    const next = timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
    if (!next) break;
    now = next.at;
    window.clearTimeout(next);
    next.run();
    await settled();
  }
  now = end;
}

let sockets = [];
globalThis.WebSocket = class {
  static OPEN = 1;
  readyState = 0;
  sent = [];
  constructor() {
    sockets.push(this);
  }
  send(text) {
    this.sent.push(JSON.parse(text));
  }
  close() {
    this.readyState = 3;
  }
  // What the server or the network does.
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  tell(...messages) {
    for (const m of messages) this.onmessage?.({ data: JSON.stringify(m) });
  }
  end(code = 1006) {
    this.readyState = 3;
    this.onclose?.({ code });
  }
  changes(type) {
    return this.sent.filter((m) => m.type === `collab.${type}`);
  }
};

const { ReportingSession } = await import('./reporting.ts');
const { ApiError } = await import('@/api/client');
const { signedInAgain = () => {} } = await import('./engine.ts');

const F = 'findings.f1.data';
const report = (data = {}, comments = {}) => ({ project: { readonly: false }, sections: {}, findings: { f1: { id: 'f1', data: { title: 'Start', text: 'Some text', score: null, ...data } } }, comments });
const init = (version, data, write = true) => ({ type: 'collab.init', client_id: 'me/1', version, data, permissions: { read: true, write }, clients: [{ client_id: 'me/1' }] });
const insert = (length, at, text) => [...(at ? [at] : []), [0, ...text.split('\n')], ...(length - at ? [length - at] : [])];
const change = (path, version, changes, client_id = 'other/1') => ({ type: 'collab.update_text', path, version, client_id, updates: [{ changes }] });
const value = (path, version, v, client_id = 'other/1') => ({ type: 'collab.update_key', path, version, client_id, value: v });

let requests = [];
/** The HTTP side: `answers` by method, an `ApiError` or an `Error` is thrown. */
function serve(answers) {
  requests = [];
  globalThis.server = async (method, path, body) => {
    requests.push({ method, path, body: body && structuredClone(body) });
    const answer = typeof answers[method] === 'function' ? answers[method](body) : answers[method];
    if (answer instanceof Error || answer === undefined) throw answer ?? new Error('Failed to fetch');
    return answer;
  };
}
const posted = (type) => requests.flatMap((r) => r.body?.messages ?? []).filter((m) => m.type === `collab.${type}`);

/** A session that is connected and has the report. */
async function connected(data = report()) {
  now = 0;
  timers = [];
  sockets = [];
  serve({});
  const session = new ReportingSession();
  session.told = [];
  session.onRefused?.((message) => session.told.push(message));
  session.connect('p1', { base: '/ws' });
  sockets[0].open();
  sockets[0].tell(init(1, structuredClone(data)));
  await settled();
  session.field = (name) => session.state.data.findings.f1.data[name];
  session.type = (name, text) => session.setText(`${F}.${name}`, session.field(name) + text);
  return session;
}
/** The connection is lost and there again, by websocket. */
async function reconnect(session, version, data) {
  sockets.at(-1).end();
  await wait(2000);
  sockets.at(-1).open();
  sockets.at(-1).tell(init(version, data));
  await wait(0);
}

let failures = 0;
async function check(name, run) {
  try {
    await run();
  } catch (e) {
    failures += 1;
    console.error(`FAIL ${name}\n  ${String(e.message ?? e).split('\n').slice(0, 12).join('\n  ')}`);
  }
}

// ---- the connection is lost ----

await check('what is typed without a connection arrives, also when only HTTP comes back', async () => {
  const s = await connected();
  sockets[0].end();
  s.type('title', ' and more');
  serve({ GET: init(1, report()), POST: { version: 1, clients: [], messages: [] } });
  await wait(1000);
  sockets[1].end(); // the handshake is refused, the request after it works
  await wait(1000);
  assert.equal(s.field('title'), 'Start and more');
  assert.deepEqual(posted('update_text').map((m) => m.updates[0].changes), [insert(5, 5, ' and more')]);
});

await check('a session that asks over HTTP goes back to websockets', async () => {
  const s = await connected();
  sockets[0].end();
  serve({ GET: init(1, report()), POST: { version: 1, clients: [], messages: [] } });
  await wait(1000);
  sockets[1].end();
  await wait(70_000);
  assert.equal(sockets.length, 3);
  sockets[2].open();
  sockets[2].tell(init(1, report()));
  await wait(0);
  assert.equal(s.state.connection, 'connected');
  requests = [];
  await wait(10_000);
  assert.deepEqual(requests, []);
});

await check('a value that was set twice without a connection is sent once and settled with one echo', async () => {
  const s = await connected();
  sockets[0].end();
  s.updateKey(`${F}.score`, 1);
  s.updateKey(`${F}.score`, 2);
  serve({ POST: { version: 2, clients: [], messages: [value(`${F}.score`, 2, 2, 'me/1')] } });
  await wait(1000);
  sockets[1].open();
  sockets[1].tell(init(1, report()));
  await wait(0);
  assert.deepEqual(posted('update_key').map((m) => m.value), [2]);
  assert.equal(s.state.pending, 0);
  sockets[1].tell(value(`${F}.score`, 3, 7));
  assert.equal(s.field('score'), 7);
});

await check('a change is still there when the first attempt after the connection fails', async () => {
  const s = await connected();
  s.type('title', '!');
  await reconnect(s, 1, report()); // the request for what was missed fails
  assert.equal(s.field('title'), 'Start!');
  serve({ POST: { version: 1, clients: [], messages: [] } });
  await wait(5000);
  sockets.at(-1).open();
  sockets.at(-1).tell(init(1, report()));
  await wait(0);
  assert.equal(posted('update_text').length, 1);
});

await check('a change is merged when the server no longer has the events since then', async () => {
  const s = await connected();
  sockets[0].end();
  s.type('title', ' of mine');
  s.updateKey(`${F}.score`, 5);
  serve({ POST: { version: 90, clients: [], messages: [{ type: 'error', code: 'resync', message: 'Load it again.' }] } });
  await wait(1000);
  sockets[1].open();
  sockets[1].tell(init(90, report({ title: 'New start' })));
  await wait(0);
  sockets[2].open();
  sockets[2].tell(init(90, report({ title: 'New start' })));
  await wait(0);
  assert.equal(s.field('title'), 'New start of mine');
  assert.equal(s.field('score'), 5);
  assert.deepEqual(sockets[2].changes('update_text').map((m) => [m.version, m.updates[0].changes]), [[90, insert(9, 9, ' of mine')]]);
  assert.deepEqual(sockets[2].changes('update_key').map((m) => m.value), [5]);
});

await check('a connection that no longer answers is given up', async () => {
  const s = await connected();
  await wait(24_000);
  s.type('title', '!');
  await wait(12_000);
  assert.equal(s.state.connection, 'offline');
  assert.equal(sockets[0].readyState, 3);
  await wait(3000);
  assert.equal(sockets.length, 2);
});

await check('a connection that answers stays', async () => {
  const s = await connected();
  for (let i = 0; i < 5; i++) {
    await wait(25_000);
    assert.equal(sockets[0].sent.at(-1).type, 'ping');
    sockets[0].tell({ type: 'ping' });
  }
  assert.equal(s.state.connection, 'connected');
});

await check('nobody else is shown without a connection', async () => {
  const s = await connected();
  sockets[0].tell({ type: 'collab.connect', client: { client_id: 'other/1' } });
  assert.equal(s.others().length, 1);
  sockets[0].end();
  assert.equal(s.others().length, 0);
});

// ---- access ----

await check('changes stay while somebody is signed out, and are sent after signing in again', async () => {
  const s = await connected();
  s.type('title', '!');
  serve({ GET: new ApiError(401, { code: 'not_authenticated' }) });
  sockets[0].end(4443);
  await wait(60_000);
  assert.equal(s.field('title'), 'Start!');
  assert.equal(sockets.length, 1, 'nothing is tried while nobody is signed in');
  serve({ POST: { version: 1, clients: [], messages: [] } });
  signedInAgain();
  sockets.at(-1).open();
  sockets.at(-1).tell(init(1, report()));
  await wait(0);
  assert.equal(s.state.connection, 'connected');
  assert.equal(s.canWrite, true);
  assert.equal(posted('update_text').length, 1);
});

await check('whoever may only read from now on sees what is stored', async () => {
  const s = await connected();
  const reasons = [];
  s.onReload((reason) => reasons.push(reason));
  s.type('title', '!');
  serve({ GET: init(1, report(), false) });
  sockets[0].end(4443);
  await wait(2000);
  sockets[1].open();
  sockets[1].tell(init(1, report(), false));
  await wait(0);
  assert.equal(s.field('title'), 'Start');
  assert.equal(s.canWrite, false);
  assert.deepEqual(reasons, ['permissions']);
});

await check('nothing is changed or sent by somebody who may only read', async () => {
  const s = await connected();
  sockets[0].tell(value('project.readonly', 2, true));
  s.updateKey(`${F}.score`, 3);
  s.type('title', '!');
  assert.equal(s.field('score'), null);
  assert.equal(s.field('title'), 'Start');
  assert.deepEqual([...sockets[0].changes('update_key'), ...sockets[0].changes('update_text')], []);
});

// ---- refused changes ----

await check('a refused change takes only its own field back, and somebody is told', async () => {
  const s = await connected();
  s.type('title', '!');
  s.type('text', '?');
  s.updateKey(`${F}.score`, 3);
  sockets[0].tell({ type: 'error', path: `${F}.title`, message: 'Too long.' });
  assert.equal(s.field('title'), 'Start');
  assert.equal(s.field('text'), 'Some text?');
  assert.equal(s.field('score'), 3);
  sockets[0].tell({ type: 'error', path: `${F}.score`, message: 'A number is required.' });
  assert.equal(s.field('score'), null);
  assert.equal(s.state.pending, 1);
  assert.equal(sockets.length, 1);
  assert.deepEqual(s.told, ['Too long.', 'A number is required.']);
});

await check('text is merged when the field was replaced while it was on its way', async () => {
  const s = await connected();
  s.type('title', ' of mine');
  sockets[0].tell(value(`${F}.title`, 2, 'Another start'));
  s.type('title', '!');
  sockets[0].tell({ type: 'error', code: 'resync', path: `${F}.title`, message: 'Load it again.' });
  assert.equal(s.field('title'), 'Another start of mine!');
  const last = sockets[0].changes('update_text').at(-1);
  assert.equal(last.version, 2);
  assert.deepEqual(last.updates[0].changes, insert(13, 13, ' of mine!'));
  assert.equal(sockets.length, 1);
});

await check('a change that is refused again and again is given up', async () => {
  const s = await connected();
  s.type('title', '!');
  for (let i = 0; i < 4; i++) {
    sockets.at(-1).tell({ type: 'error', code: 'resync', path: `${F}.title`, message: 'Load it again.' });
    if (sockets.at(-1).readyState !== 0) break;
    sockets.at(-1).open();
    sockets.at(-1).tell(init(1, report()));
    await wait(0);
  }
  assert.equal(sockets.length, 2);
  assert.equal(s.field('title'), 'Start');
  assert.equal(s.state.pending, 0);
});

// ---- texts in lists and objects ----

await check('text in a new list entry waits until the entry is stored', async () => {
  const s = await connected(report({ list: [] }));
  s.updateKey(`${F}.list`, ['']);
  s.setText(`${F}.list.[0]`, 'typed at once');
  assert.deepEqual(sockets[0].changes('update_text'), []);
  sockets[0].tell(value(`${F}.list`, 2, [''], 'me/1'));
  assert.deepEqual(s.field('list'), ['typed at once']);
  assert.deepEqual(sockets[0].changes('update_text').map((m) => m.version), [2]);
});

await check('a list that is replaced has the text that was typed into it', async () => {
  const s = await connected(report({ list: ['a', 'b'] }));
  s.setText(`${F}.list.[0]`, 'a1');
  s.setText(`${F}.list.[0]`, 'a12');
  s.updateKey(`${F}.list`, ['a12', 'b', '']);
  sockets[0].tell(change(`${F}.list.[0]`, 2, insert(1, 1, '1'), 'me/1'), value(`${F}.list`, 3, ['a12', 'b', ''], 'me/1'));
  assert.deepEqual(s.field('list'), ['a12', 'b', '']);
  assert.equal(s.state.pending, 0);
  assert.equal(sockets[0].changes('update_text').length, 1);
  assert.equal(sockets.length, 1);
});

await check('typing of others in a list that is just replaced does no harm', async () => {
  const s = await connected(report({ list: ['first', 'b'] }));
  s.updateKey(`${F}.list`, ['b']);
  sockets[0].tell(change(`${F}.list.[0]`, 2, insert(5, 5, 'xyz')), value(`${F}.list`, 3, ['b'], 'me/1'));
  assert.deepEqual(s.field('list'), ['b']);
  assert.equal(sockets.length, 1);
});

await check('whoever types in a list entry that others remove is told', async () => {
  const s = await connected(report({ list: ['a', 'b'] }));
  s.setText(`${F}.list.[1]`, 'b!');
  sockets[0].tell(value(`${F}.list`, 2, ['a']), { type: 'error', code: 'resync', path: `${F}.list.[1]`, message: 'Load it again.' });
  assert.deepEqual(s.field('list'), ['a']);
  assert.equal(s.state.pending, 0);
  assert.equal(s.told.length, 1);
  assert.equal(sockets.length, 1);
});

await check('text below an object that is not stored yet brings the object along', async () => {
  const s = await connected(report({ contact: null }));
  s.setText(`${F}.contact.name`, 'A');
  s.setText(`${F}.contact.name`, 'Ada');
  assert.deepEqual(sockets[0].changes('update_key').map((m) => [m.path, m.value]), [[`${F}.contact`, { name: 'A' }]]);
  sockets[0].tell(value(`${F}.contact`, 2, { name: 'A', phone: '' }, 'me/1'));
  assert.deepEqual(s.field('contact'), { name: 'Ada', phone: '' });
  assert.equal(sockets[0].changes('update_text').length, 1);
});

// ---- positions and line breaks ----

await check('text is sent although a cursor is said to be behind its end', async () => {
  const s = await connected();
  sockets[0].tell({ type: 'collab.connect', client: { client_id: 'other/1' } }, { type: 'collab.connect', client: { client_id: 'other/2' } });
  sockets[0].tell({ type: 'collab.awareness', client_id: 'other/1', path: `${F}.title`, selection: { main: 0, ranges: [{ anchor: 5000, head: 5000 }] } });
  sockets[0].tell({ type: 'collab.awareness', client_id: 'other/2', path: `${F}.title`, selection: {} });
  s.type('title', '!');
  assert.equal(sockets[0].changes('update_text').length, 1);
  assert.equal(s.remoteCursors(`${F}.title`).length, 1);
});

await check('text is sent although a comment is said to be behind its end', async () => {
  const s = await connected(report({}, { c1: { id: 'c1', path: `${F}.title`, text_range: { from: 40, to: 60 }, created: '' } }));
  s.type('title', '!');
  assert.equal(sockets[0].changes('update_text').length, 1);
});

await check('a text with \\r\\n is saved with the line breaks of the editor', async () => {
  const { ChangeSet } = await import('@codemirror/state');
  const s = await connected(report({ title: 'a\r\nb\rc' }));
  // The editor has "a\nb\nc".
  assert.equal(s.updateText(`${F}.title`, ChangeSet.of([{ from: 5, insert: '!' }], 5)), true);
  assert.equal(s.field('title'), 'a\nb\nc!');
  assert.equal(sockets[0].changes('update_text').length, 1);
  assert.equal(s.updateText(`${F}.title`, ChangeSet.of([{ from: 2, insert: '!' }], 90)), false, 'the editor hears that it has another text');
});

// ---- created things ----

const failing = (promise) => {
  const outcome = { error: null };
  promise.catch((e) => (outcome.error = e));
  return outcome;
};

await check('a comment that was on its way when the connection was lost is not waited for', async () => {
  const s = await connected();
  const comment = failing(s.createComment(F, () => null, 'Really?'));
  await settled();
  assert.equal(sockets[0].changes('create').length, 1);
  sockets[0].end();
  await settled();
  assert.ok(comment.error);
});

await check('the same without websockets', async () => {
  const s = await connected();
  s.disconnect();
  serve({ GET: init(1, report()) });
  s.connect('p1', { base: '/ws', websockets: false });
  await wait(100);
  const comment = failing(s.createComment(F, () => null, 'Really?'));
  await wait(100);
  assert.equal(posted('create').length, 1);
  assert.ok(comment.error);
});

await check('a change of something unknown does not invent it but loads everything again', async () => {
  const s = await connected();
  sockets[0].tell(value('findings.f9.data.title', 2, 'Moved here'));
  assert.equal(s.state.data?.findings.f9, undefined);
  assert.equal(sockets.length, 2);
});

await check('what is no longer in the order was moved to where we may not see it', async () => {
  const s = await connected({ notes: { a: { order: 1 }, b: { order: 2 }, c: { order: 3 } } });
  sockets[0].tell({ type: 'collab.sort', path: 'notes', version: 2, client_id: 'other', sort: [{ id: 'a', order: 2 }, { id: 'c', order: 1 }] });
  assert.deepEqual(s.state.data, { notes: { a: { order: 2 }, c: { order: 1 } } });
});

await check('comments follow the entries of a list, and stay with the list when their entry is removed', async () => {
  const s = await connected();
  const comment = (path) => ({ path: `${F}.list.${path}`, text_range: { from: 1, to: 2 }, created: '' });
  s.state.data.comments = { c1: comment('[0]'), c2: comment('[1].name') };
  sockets[0].tell(value('comments.c1.path', 2, `${F}.list`), value('comments.c2.path', 3, `${F}.list.[0].name`));
  assert.deepEqual(s.state.data.comments, {
    c1: { path: `${F}.list`, text_range: null, created: '' },
    c2: { path: `${F}.list.[0].name`, text_range: { from: 1, to: 2 }, created: '' },
  });
});

if (failures) {
  console.error(`${failures} check(s) failed`);
  process.exit(1);
}
console.log('engine.ts: ok');
