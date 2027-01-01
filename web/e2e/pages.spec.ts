import { expect, test, type Page, type Route } from '@playwright/test';
import { api, confirm, gate, login, loginAsAdmin, newProject, unique } from './helpers';

// Pages say what happened, also when something did not work.

const project = (id: string) => `/api/v1/pentestprojects/${id}`;
const refuse = (route: Route, status: number, detail = 'Not now.', code?: string) => route.fulfill({ status, json: { detail, code } });
const editor = (page: Page) => page.locator('.markdown-field .cm-content').first();

test('everybody finds the documentation and who made AXIOM', async ({ page }) => {
  await login(page);
  await page.getByRole('navigation').getByRole('link', { name: 'About', exact: true }).click();
  await expect(page).toHaveURL(/\/about$/);
  await expect(page.getByRole('heading', { name: 'About AXIOM' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Documentation' })).toHaveAttribute('href', 'https://axiom.securitybuffor.com/docs/');
  await expect(page.getByRole('link', { name: 'SECURITY-BUFFOR' })).toHaveAttribute('href', 'https://securitybuffor.com/');
  await expect(page.getByRole('link', { name: 'About the creator' })).toHaveAttribute('href', 'https://securitybuffor.com/about/');
});

test('a drawing keeps what is drawn without a connection, and stops with the project', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Drawing'));
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Sketch', type: 'excalidraw' });
  const stored = async () => (await api(page, 'GET', `${project(pid)}/notes/${note.id}/excalidraw/`)).elements.filter((el: { isDeleted?: boolean }) => !el.isDeleted).length;
  // A connection that takes everything and passes nothing on, which is how a dying one looks.
  let alive = true;
  const sockets: { close: () => void }[] = [];
  await page.routeWebSocket(/excalidraw/, (ws) => {
    const server = ws.connectToServer();
    sockets.push({ close: () => (ws.close(), server.close()) });
    ws.onMessage((message) => void (alive && server.send(message)));
  });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  const canvas = page.locator('.excalidraw canvas.interactive');
  await expect(canvas).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText('Loading drawing')).toHaveCount(0);
  // A picture would be an empty frame for everybody else.
  await expect(page.getByTestId('toolbar-rectangle')).toBeAttached();
  await expect(page.getByTestId('toolbar-image')).toHaveCount(0);
  const draw = async (x: number) => {
    await page.keyboard.press('r');
    const box = (await canvas.boundingBox())!;
    await page.mouse.move(box.x + x, box.y + 200);
    await page.mouse.down();
    await page.mouse.move(box.x + x + 60, box.y + 260, { steps: 4 });
    await page.mouse.up();
  };
  await canvas.click({ position: { x: 30, y: 300 } });
  await draw(200);
  await expect.poll(stored).toBe(1);
  alive = false;
  await draw(320);
  await page.waitForTimeout(500);
  expect(await stored()).toBe(1);
  alive = true;
  for (const socket of sockets.splice(0)) socket.close();
  await expect.poll(stored, { timeout: 20_000 }).toBe(2);

  await api(page, 'PUT', `${project(pid)}/readonly/`, { readonly: true });
  await draw(440);
  await expect(page.getByText('Your last changes were not saved.')).toBeVisible();
  await expect(page.getByTestId('toolbar-rectangle')).toHaveCount(0);
  expect(await stored()).toBe(2);
});

test('a drawing that cannot be read does not look empty', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Unread'));
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Sketch', type: 'excalidraw' });
  await page.routeWebSocket(/excalidraw/, (ws) => ws.close());
  await page.route('**/excalidraw/', (route) => refuse(route, 500));
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await expect(page.getByText('The drawing could not be loaded')).toBeVisible();
});

test('a report is not ready when nobody could check it', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Checks'));
  await page.route('**/check/', (route) => refuse(route, 500));
  await page.goto(`/projects/${pid}/publish`);
  await expect(page.getByText('The checks could not be run')).toBeVisible();
  await expect(page.getByText('Ready to publish')).toHaveCount(0);
});

test('a report is saved under its own name, whatever is in it', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Names'));
  const headers = ['attachment; filename="100% remote.pdf"', `attachment; filename="50_ _.pdf"; filename*=UTF-8''50%25%20%C5%BC.pdf`];
  await page.route('**/generate/', (route) => route.fulfill({ body: '%PDF-', headers: { 'content-type': 'application/pdf', 'content-disposition': headers.shift()! } }));
  await page.goto(`/projects/${pid}/publish`);
  for (const name of ['100% remote.pdf', '50% ż.pdf']) {
    const download = page.waitForEvent('download', { timeout: 10_000 });
    await page.getByRole('button', { name: 'Download PDF' }).click();
    expect((await download).suggestedFilename()).toBe(name);
  }
});

test('HTML in a text stays inside the preview', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Cover'));
  const text = 'Text\n\n<a href="https://example.org/" style="position:fixed;inset:0;z-index:99999;opacity:0">x</a>';
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Cover', text });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await expect(page.locator('.markdown-preview a')).toBeAttached();
  const covered = await page.evaluate(() => {
    const at = (x: number, y: number) => !!document.elementFromPoint(x, y)?.closest('.markdown-preview');
    return [at(20, 20), at(20, innerHeight - 20), at(innerWidth / 2, 20)];
  });
  expect(covered).toEqual([false, false, false]);
});

/** A picture of black and white stripes, as a file of the project. */
async function stripes(page: Page, pid: string, name: string, first: number, size = 1) {
  const png = await page.evaluate(([odd, k]) => {
    const c = document.createElement('canvas');
    [c.width, c.height] = [240 * k, 48 * k];
    const ctx = c.getContext('2d')!;
    ctx.scale(k, k);
    for (let i = 0; i < 12; i++) {
      ctx.fillStyle = i % 2 === odd ? '#fff' : '#000';
      ctx.fillRect(i * 20, 0, 20, 48);
    }
    return c.toDataURL('image/png').split(',')[1];
  }, [first, size]);
  const csrf = (await page.context().cookies()).find((c) => c.name === 'csrftoken')?.value || '';
  const res = await page.request.post(`${project(pid)}/images/`, { headers: { 'X-CSRFToken': csrf }, multipart: { file: { name, mimeType: 'image/png', buffer: Buffer.from(png, 'base64') } } });
  expect(res.ok(), await res.text()).toBeTruthy();
  return (await res.json()).name as string;
}

test('what was pixelated cannot be computed back', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Pixels'));
  const names = [await stripes(page, pid, 'one.png', 0), await stripes(page, pid, 'two.png', 1)];
  const saved: string[] = [];
  for (const name of names) {
    const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: name, text: `![](/images/name/${name})` });
    await page.goto(`/projects/${pid}/notes/${note.id}`);
    await page.locator('.markdown-preview img').click();
    const canvas = page.locator('.img-canvas');
    await expect(canvas).toBeVisible();
    await page.getByRole('button', { name: 'Pixelate' }).click();
    const box = (await canvas.boundingBox())!;
    await page.mouse.move(box.x + 1, box.y + 1);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width - 1, box.y + box.height - 1, { steps: 5 });
    await page.mouse.up();
    await expect(page.getByRole('button', { name: 'Undo', exact: true }).last()).toBeEnabled();
    await page.waitForTimeout(100);
    saved.push(await canvas.evaluate((c) => [...(c as HTMLCanvasElement).getContext('2d')!.getImageData(2, 2, 236, 44).data].map((v) => v >> 3).join()));
    // Neither Escape nor "Cancel" throws a drawing away without a question.
    const questions: string[] = [];
    page.once('dialog', (d) => (questions.push(d.message()), void d.dismiss()));
    await page.keyboard.press('Escape');
    await expect.poll(() => questions.length).toBe(1);
    await expect(canvas).toBeVisible();
    page.once('dialog', (d) => void d.accept());
    await page.getByRole('button', { name: 'Cancel' }).click();
    await expect(canvas).toHaveCount(0);
  }
  expect(saved[0] === saved[1], 'two pictures with other stripes look the same afterwards').toBe(true);
});

test('a picture that was cropped and restored fits the window', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Crop'));
  const name = await stripes(page, pid, 'crop.png', 0, 10);
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Crop', text: `![](/images/name/${name})` });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await page.locator('.markdown-preview img').click();
  const canvas = page.locator('.img-canvas');
  const width = async () => Math.round((await canvas.boundingBox())!.width);
  await expect(canvas).toBeVisible();
  const before = await width();
  await page.getByRole('button', { name: 'Rotate right' }).click();
  await expect.poll(width).toBeLessThan(before);
  await page.getByRole('button', { name: 'Undo', exact: true }).last().click();
  await expect.poll(width).toBe(before);
});

test('a link to a note is only ever extended', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Share'));
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Shared', text: '' });
  const day = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString().slice(0, 10);
  await api(page, 'POST', `${project(pid)}/notes/${note.id}/shareinfos/`, { expire_date: day(60), permissions_write: false });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await page.getByRole('button', { name: 'Share', exact: true }).click();
  await expect(page.getByText(`until ${day(60)}`)).toBeVisible();
  await page.getByRole('button', { name: 'Extend 14 days' }).click();
  await expect(page.getByText(`until ${day(74)}`)).toBeVisible();
});

test('the link of a finished project can be closed', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Closed'));
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Shared', text: '' });
  await api(page, 'POST', `${project(pid)}/notes/${note.id}/shareinfos/`, { expire_date: '2199-01-01', permissions_write: false });
  await api(page, 'PATCH', `${project(pid)}/readonly/`, { readonly: true });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await page.getByRole('button', { name: 'Share', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog.getByRole('button', { name: 'Extend 14 days' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Revoke' }).click();
  await expect(dialog.getByText('Revoked')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Reactivate' })).toHaveCount(0);
});

test('a shared note asks for its password once at a time', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Password'));
  const note = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Shared', text: '' });
  const share = await api(page, 'POST', `${project(pid)}/notes/${note.id}/shareinfos/`, { expire_date: '2099-01-01', permissions_write: false, password: 'Right-Password-1' });
  let asked = 0;
  const answer = gate();
  await page.route('**/shareinfos/*/auth/', async (route) => {
    asked++;
    await answer.pass();
    await route.continue();
  });
  await page.goto(`/shared/${share.id}/notes`);
  const password = page.getByLabel('Password');
  await password.press('Enter');
  await password.fill('Right-Password-1');
  await password.press('Enter');
  await answer.arrived;
  await password.press('Enter');
  await page.waitForTimeout(300);
  expect(asked).toBe(1);
  answer.open();
  await expect(page.getByRole('treeitem', { name: 'Shared' })).toBeVisible();
});

test('the notes can be reached and changed with the keyboard', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Keys'));
  const parent = await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Parent', text: '' });
  await api(page, 'POST', `${project(pid)}/notes/`, { title: 'Child', text: '', parent: parent.id });
  await page.goto(`/projects/${pid}/notes/${parent.id}`);
  const row = (name: string) => page.getByRole('treeitem', { name });
  await row('Child').focus();
  await row('Parent').getByRole('button', { name: 'Collapse' }).click();
  await expect(row('Child')).toHaveCount(0);
  await expect(page.locator('.note-row[tabindex="0"]')).toHaveCount(1);
  await row('Parent').focus();
  await page.keyboard.press('Shift+F10');
  await expect(page.locator('.v-list-item').filter({ hasText: 'New sub-note' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await api(page, 'GET', `${project(pid)}/notes/`)).filter((n: { parent: string | null }) => n.parent === parent.id).length).toBe(2);
});

test('the order of findings changes for everybody', async ({ page, browser }) => {
  await login(page);
  const pid = await newProject(page, unique('Order'));
  for (const [title, cvss] of [['Low one', 'CVSS:3.1/AV:P/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N'], ['Critical one', 'CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H']]) await api(page, 'POST', `${project(pid)}/findings/`, { data: { title, cvss } });
  const other = await (await browser.newContext({ storageState: await page.context().storageState() })).newPage();
  await other.goto(`/projects/${pid}/reporting`);
  await expect(other.locator('.ws-finding').first()).toContainText('Critical one');
  await api(page, 'PATCH', `${project(pid)}/`, { override_finding_order: true });
  await expect(other.locator('.ws-finding').first()).toContainText('Low one');
  await other.context().close();
});

test('a comment stays with its words while somebody else types', async ({ page, browser }) => {
  await login(page);
  const pid = await newProject(page, unique('Comment'));
  const finding = await api(page, 'POST', `${project(pid)}/findings/`, { data: { title: 'One', summary: 'alpha beta gamma' } });
  const url = `/projects/${pid}/reporting/findings/${finding.id}`;
  await page.goto(url);
  await expect(editor(page)).toContainText('alpha beta gamma');
  const other = await (await browser.newContext({ storageState: await page.context().storageState() })).newPage();
  await other.goto(url);
  await expect(editor(other)).toContainText('alpha beta gamma');
  await editor(page).click();
  await page.keyboard.press('Control+End');
  for (let i = 0; i < 5; i++) await page.keyboard.press('Shift+ArrowLeft');
  await page.keyboard.press('Control+Alt+m');
  await page.getByLabel('Comment', { exact: true }).fill('Which one?');
  await editor(other).click();
  await other.keyboard.press('Control+Home');
  await other.keyboard.type('Something before. ');
  await expect(editor(page)).toContainText('Something before.');
  await page.getByRole('button', { name: 'Add comment' }).last().click();
  const comments = () => api(page, 'GET', `${project(pid)}/comments/`).then((r) => r.results ?? r);
  await expect.poll(async () => (await comments()).length).toBe(1);
  const text = (await api(page, 'GET', `${project(pid)}/findings/${finding.id}/`)).data.summary as string;
  const range = (await comments())[0].text_range;
  expect(text.slice(range.from, range.to)).toBe('gamma');
  await other.context().close();
});

test('an old version is only restored when it was', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('History'));
  const finding = await api(page, 'POST', `${project(pid)}/findings/`, { data: { title: 'Before' } });
  await api(page, 'PATCH', `${project(pid)}/findings/${finding.id}/`, { data: { title: 'After' } });
  await page.goto(`/projects/${pid}/reporting/findings/${finding.id}`);
  await page.getByRole('button', { name: 'History' }).click();
  await page.locator('.history-timeline').getByText('created').click();
  await page.route(`**/findings/${finding.id}/`, (route) => refuse(route, 400, 'This cannot be stored.'));
  await page.getByRole('button', { name: 'Restore this version' }).click();
  await expect(page.getByText('This cannot be stored.')).toBeVisible();
  await expect(page.getByText('Version restored')).toHaveCount(0);
});

test('a question that was refused is not lost, and an answer that breaks off is read again', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Chat'));
  let refused = true;
  await page.route('**/api/v1/utils/chat/', (route) => {
    if (route.request().method() !== 'POST') return route.fulfill({ json: [] });
    return refused ? refuse(route, 429, 'Too many chats.') : route.fulfill({ status: 201, json: { thread_id: 't1', run_id: 'r1' } });
  });
  let streams = 0;
  const frame = (type: string, content: unknown) => `data: ${JSON.stringify({ type, content })}\n\n`;
  await page.route('**/api/v1/utils/chat/t1/stream/', (route) => {
    const last = ++streams > 1;
    const messages = [{ id: 'a', role: 'user', text: 'My question' }, ...(last ? [{ id: 'b', role: 'assistant', text: 'The answer' }] : [])];
    return route.fulfill({ contentType: 'text/event-stream', body: frame('snapshot', { thread_id: 't1', messages, interrupts: [], run_status: last ? 'finished' : 'running', run_error: null }) });
  });
  await page.goto(`/projects/${pid}`);
  await page.getByRole('button', { name: 'Assistant' }).click();
  const input = page.getByPlaceholder('Ask about this project…');
  await input.fill('My question');
  await input.press('Enter');
  await expect(page.getByText('Too many chats.')).toBeVisible();
  await expect(input).toHaveValue('My question');
  refused = false;
  await input.press('Enter');
  await expect(page.getByText('The answer')).toBeVisible();
  await expect(page.getByText('Working…')).toHaveCount(0);
});

test('steps of later answers are their own, whatever the model calls them', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Steps'));
  const sent: string[] = [];
  await page.route('**/api/v1/utils/chat/', (route) => {
    if (route.request().method() !== 'POST') return route.fulfill({ json: [] });
    sent.push(route.request().postDataJSON().messages[0]);
    return route.fulfill({ status: 201, json: { thread_id: 't1', run_id: 'r1' } });
  });
  const frame = (type: string, content: unknown) => `data: ${JSON.stringify({ type, content })}\n\n`;
  const step = (query: string, timestamp: string) =>
    frame('tool_call', { id: 'call_0', timestamp, name: 'search_project', status: 'pending', args: { query } }) + frame('tool_call_status', { id: 'call_0', status: 'success', output: {} });
  await page.route('**/api/v1/utils/chat/t1/stream/', (route) =>
    route.fulfill({
      contentType: 'text/event-stream',
      body: frame('snapshot', { thread_id: 't1', messages: [], interrupts: [], run_status: 'running', run_error: null }) + step('passwords', '2027-01-01T10:00:00Z') + step('certificates', '2027-01-01T10:00:05Z') + frame('run_status', { status: 'completed' }),
    }),
  );
  await page.goto(`/projects/${pid}`);
  await page.getByRole('button', { name: 'Assistant' }).click();
  const input = page.getByPlaceholder('Ask about this project…');
  await input.fill('パス');
  // Enter that only takes what an input method suggests.
  await input.evaluate((el) => el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true })));
  await page.waitForTimeout(300);
  expect(sent).toEqual([]);
  await input.press('Enter');
  await expect(page.getByText('Searched the project for')).toHaveCount(2);
});

test('the audit log shows what was changed, from what and to what', async ({ page }) => {
  await login(page);
  const data = { changed: ['email', 'is_superuser'], old: { email: 'ada@example.com', is_superuser: false }, new: { email: null, is_superuser: true } };
  const entry = { id: 'e1', created: '2027-01-01T10:00:00Z', type: 'user.updated', actor: null, actor_name: 'root', subject: { type: 'user', id: 'u1', name: 'ada' }, data };
  await page.route('**/api/v1/utils/auditlog/**', (route) => route.fulfill({ json: { next: null, previous: null, results: [entry] } }));
  await page.goto('/admin/auditlog');
  await expect(page.getByText('Email: ada@example.com → —')).toBeVisible();
  await expect(page.getByText('Superuser: no → yes')).toBeVisible();
});

test('a list shows the newest search, says when it could not be read, and is open to the keyboard', async ({ page }) => {
  await login(page);
  const name = unique('Listed');
  await newProject(page, name);
  const slow = gate();
  await page.route(/pentestprojects\/\?.*search=/, async (route) => {
    if (!route.request().url().includes(`search=${name}`)) await slow.pass();
    await route.continue();
  });
  await page.goto('/projects');
  const search = page.getByPlaceholder('Search').first();
  await search.fill('zzz-nothing');
  await slow.arrived;
  await search.fill(name);
  const link = page.getByRole('link', { name });
  await expect(link).toBeVisible();
  slow.open();
  await page.waitForTimeout(500);
  await expect(link).toBeVisible();
  await link.focus();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/\/projects\/[0-9a-f-]{36}/);

  await page.unrouteAll();
  await page.route(/\/api\/v1\/pentestprojects\/\?/, (route) => refuse(route, 500));
  await page.goto('/projects');
  await expect(page.getByText('This list could not be loaded.')).toBeVisible();
  await expect(page.getByText('Nothing here yet.')).toHaveCount(0);
});

const sso = (extra: object) => async (route: Route) => {
  const response = await route.fetch();
  const json = await response.json();
  await route.fulfill({ response, json: { ...json, auth_providers: [{ id: 'local', type: 'local', name: 'Local' }, { id: 'company', type: 'oidc', name: 'Company' }], ...extra } });
};
/** Pages that nobody was asked for by name: what the browser wanted to load for a sign-in. */
async function atProvider(page: Page) {
  const wanted: string[] = [];
  await page.route('**/oidc/company/begin/**', (route) => {
    wanted.push(new URL(route.request().url()).search);
    return route.fulfill({ contentType: 'text/html', body: '<title>Company</title>' });
  });
  return wanted;
}

test('single sign-on leads back to where somebody was', async ({ page }) => {
  await page.route('**/utils/settings/', sso({}));
  await atProvider(page);
  await page.goto('/projects?search=mine');
  await expect(page).toHaveURL(/\/login/);
  await page.getByRole('button', { name: 'Sign in with Company' }).click();
  await expect(page).toHaveTitle('Company');
  await confirm(page);
  await page.route('**/oidc/company/complete/**', (route) => route.fulfill({ json: { status: 'success' } }));
  await page.goto('/login/oidc/company/callback?code=1&state=2');
  await expect(page).toHaveURL(/\/projects\?search=mine/);
});

test('the usual provider is taken without asking, but not after signing out', async ({ page }) => {
  await login(page);
  await page.route('**/utils/settings/', sso({ default_auth_provider: 'company', default_reauth_provider: 'company' }));
  const wanted = await atProvider(page);
  await page.goto('/login/reauth?redirect=/users/self/security');
  await expect(page).toHaveTitle('Company');
  await page.goto('/projects');
  await page.getByRole('button', { name: /^Account menu/ }).click();
  await page.getByText('Log out').click();
  await expect(page.getByLabel('Username')).toBeVisible();
  expect(wanted).toEqual(['?reauth=1']);
  await page.goto('/projects');
  await expect(page).toHaveTitle('Company');
  expect(wanted).toEqual(['?reauth=1', '']);
});

test('signing out says so when it did not work', async ({ page }) => {
  await login(page);
  await page.route('**/auth/logout/', (route) => refuse(route, 500));
  await page.goto('/projects');
  await page.getByRole('button', { name: /^Account menu/ }).click();
  await page.getByText('Log out').click();
  await expect(page.locator('.v-snackbar, .toast, [role="alert"]').first()).toBeVisible();
  await page.goto('/projects');
  await expect(page.getByRole('heading', { name: 'Projects' })).toBeVisible();
});

test('a server that does not answer is not taken for being signed out', async ({ page }) => {
  await login(page);
  await page.route('**/pentestusers/self/', (route) => refuse(route, 500));
  await page.goto('/projects?search=mine');
  await expect(page.getByText('The server does not answer')).toBeVisible();
  await page.unrouteAll();
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page).toHaveURL(/\/projects\?search=mine/);
  await expect(page.getByRole('heading', { name: 'Projects' })).toBeVisible();
});

test('keys for archives ask who somebody is, and before they are deleted', async ({ page }) => {
  await login(page);
  const key = { id: 'k1', name: 'Laptop', enabled: true, public_key_info: { fingerprint: 'ABCD', uids: ['me'], algorithm: 'ed25519' } };
  const asked: string[] = [];
  await page.route(/\/api\/v1\/pentestusers\/self\/publickeys\//, (route) => {
    const { method, url } = { method: route.request().method(), url: route.request().url() };
    if (method === 'GET') return route.fulfill({ json: [key] });
    asked.push(`${method} ${url.split('/publickeys/')[1]}`);
    return refuse(route, 403, 'Confirm who you are.', 'reauth-required');
  });
  const steps: [string, () => Promise<unknown>][] = [
    ['PATCH k1/', () => page.getByLabel('Enabled').click()],
    ['DELETE k1/', () => page.getByRole('button', { name: 'Delete' }).click().then(() => page.locator('.v-dialog').getByRole('button', { name: 'Delete' }).click())],
    ['POST register/begin/', async () => {
      await page.getByRole('button', { name: 'Add key' }).click();
      await page.getByLabel('Name').fill('Phone');
      await page.getByLabel(/Public key/).fill('-----BEGIN PGP PUBLIC KEY BLOCK-----');
      await page.getByRole('button', { name: 'Continue' }).click();
    }],
  ];
  for (const [request, act] of steps) {
    await page.goto('/users/self/publickeys');
    await expect(page.getByText('Laptop')).toBeVisible();
    await act();
    await expect(page.getByText('Confirm it is you')).toBeVisible();
    expect(asked.pop()).toBe(request);
  }
});

test('changed settings count at once', async ({ page }) => {
  await loginAsAdmin(page);
  let read = 0;
  await page.route('**/utils/settings/', (route) => (read++, route.continue()));
  await page.goto('/settings');
  await page.getByRole('button', { name: 'Sharing' }).click();
  const field = page.locator('.setting input[type="checkbox"]:visible:not([disabled])').first();
  await expect(field).toBeVisible();
  const before = read;
  await page.route(/\/api\/v1\/utils\/configuration/, (route) => (route.request().method() === 'GET' ? route.continue() : route.fulfill({ json: {} })));
  await field.click();
  await page.getByRole('button', { name: 'Save' }).first().click();
  await expect.poll(() => read).toBeGreaterThan(before);
});

test('a group that is refused says why', async ({ page }) => {
  await loginAsAdmin(page);
  await page.goto('/groups');
  await page.route('**/usergroups/', (route) => (route.request().method() === 'GET' ? route.continue() : refuse(route, 403, 'Only for administrators.')));
  await page.getByRole('button', { name: 'New group' }).click();
  await page.locator('.v-dialog').getByLabel('Name').fill(unique('Group'));
  await page.locator('.v-dialog').getByRole('button', { name: /Create|Save/ }).click();
  await expect(page.getByText('Only for administrators.')).toBeVisible();
});

test('a project is created once, however often somebody clicks', async ({ page }) => {
  await login(page);
  const name = unique('Twice');
  let sent = 0;
  const answer = gate();
  await page.route('**/api/v1/pentestprojects/', async (route) => {
    if (route.request().method() !== 'POST') return route.continue();
    sent++;
    await answer.pass();
    await route.continue();
  });
  await page.goto('/projects/new');
  await page.getByLabel('Name').fill(name);
  await page.getByRole('combobox', { name: 'Design' }).click();
  await page.getByRole('option').first().click();
  await page.getByLabel('Name').press('Enter');
  await page.getByLabel('Name').press('Enter');
  await page.waitForTimeout(300);
  expect(sent).toBe(1);
  answer.open();
  await expect(page).toHaveURL(/\/reporting/);
});

test('a vector that does not fit is marked where it is typed', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Vector'));
  const finding = await api(page, 'POST', `${project(pid)}/findings/`, { data: { title: 'One' } });
  await page.goto(`/projects/${pid}/reporting/findings/${finding.id}`);
  const field = page.locator('.mono-input').first();
  await field.locator('input').fill('CVSS:3.1/AV:X');
  await expect(field).toHaveClass(/v-input--error/);
  await field.locator('input').fill('');
  await expect(field).not.toHaveClass(/v-input--error/);
});

test('the server is told which entries of a list stay and where', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('List'));
  const finding = await api(page, 'POST', `${project(pid)}/findings/`, { data: { title: 'One', affected_components: ['a', 'b', 'c'] } });
  const removals: unknown[] = [];
  page.on('websocket', (ws) =>
    ws.on('framesent', ({ payload }) => {
      const message = JSON.parse(String(payload));
      if (message.type === 'collab.update_key' && message.sort) removals.push([message.path.split('.').pop(), message.value, message.sort]);
    }),
  );
  await page.goto(`/projects/${pid}/reporting/findings/${finding.id}`);
  const components = page.locator('.dynamic-field', { has: page.getByRole('button', { name: 'Add', exact: true }), hasText: 'Affected Components' });
  await expect(components.getByRole('textbox')).toHaveCount(3);
  await components.getByRole('button', { name: 'Remove' }).nth(1).click();
  await expect(components.getByRole('textbox')).toHaveCount(2);
  await expect.poll(() => removals).toEqual([['affected_components', ['a', 'c'], [{ id: 0, order: 0 }, { id: 1, order: null }, { id: 2, order: 1 }]]]);
  await expect.poll(async () => (await api(page, 'GET', `${project(pid)}/findings/${finding.id}/`)).data.affected_components).toEqual(['a', 'c']);
});
