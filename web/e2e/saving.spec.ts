import { expect, test, type Page } from '@playwright/test';
import { api, confirm, gate, login, loginAsAdmin, newProject, newUser, unique } from './helpers';

// What somebody typed gets where it belongs, whatever they do next and whatever others do.

const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const project = (id: string) => `/api/v1/pentestprojects/${id}`;
const newNote = (page: Page, pid: string, data: Record<string, unknown>) => api(page, 'POST', `${project(pid)}/notes/`, data);
const noteText = async (page: Page, pid: string, id: string) => (await api(page, 'GET', `${project(pid)}/notes/${id}/`)).text;
const editor = (page: Page) => page.locator('.markdown-field .cm-content').first();
const saved = (page: Page) => expect(page.getByText('Saved', { exact: true }).first()).toBeVisible();

test('undo in one note or finding brings nothing back from another', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Undo'));
  const a = await newNote(page, pid, { title: 'First', text: 'Secret of the first' });
  const b = await newNote(page, pid, { title: 'Second', text: '' });
  await page.goto(`/projects/${pid}/notes/${a.id}`);
  await expect(editor(page)).toContainText('Secret');
  await editor(page).click();
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Delete');
  await expect.poll(() => noteText(page, pid, a.id)).toBe('');
  await page.getByRole('treeitem', { name: 'Second' }).click();
  await expect(page.getByPlaceholder('Untitled')).toHaveValue('Second');
  await editor(page).click();
  await page.keyboard.press('Control+z');
  await page.waitForTimeout(800);
  expect(await noteText(page, pid, b.id)).toBe('');

  const [one, two] = await Promise.all(['One', 'Two'].map((title) => api(page, 'POST', `${project(pid)}/findings/`, { data: { title, summary: title === 'One' ? 'Secret of one' : '' } })));
  await page.goto(`/projects/${pid}/reporting/findings/${one.id}`);
  await expect(editor(page)).toContainText('Secret');
  await editor(page).click();
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Delete');
  await saved(page);
  await page.locator('.ws-finding', { hasText: 'Two' }).click();
  await expect(page.getByLabel('Title', { exact: true })).toHaveValue('Two');
  await editor(page).click();
  await page.keyboard.press('Control+z');
  await page.waitForTimeout(800);
  expect((await api(page, 'GET', `${project(pid)}/findings/${two.id}/`)).data.summary || '').toBe('');
});

test('a picture that is still being uploaded does not get into the next note', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Picture'));
  const a = await newNote(page, pid, { title: 'First', text: 'one' });
  const b = await newNote(page, pid, { title: 'Second', text: 'two' });
  const upload = gate();
  await page.route('**/upload/', async (route) => {
    await upload.pass();
    await route.continue();
  });
  await page.goto(`/projects/${pid}/notes/${a.id}`);
  await expect(editor(page)).toContainText('one');
  await page.locator('.markdown-field input[type=file]').first().setInputFiles({ name: 'evidence.png', mimeType: 'image/png', buffer: PNG });
  await upload.arrived;
  await page.getByRole('treeitem', { name: 'Second' }).click();
  await expect(editor(page)).toContainText('two');
  const done = page.waitForResponse('**/upload/');
  upload.open();
  await done;
  await expect(page.getByText(/evidence\.png.*not inserted/)).toBeVisible();
  await page.waitForTimeout(500);
  expect(await noteText(page, pid, b.id)).toBe('two');
});

test('somebody who is offline is asked before their changes are dropped', async ({ page, context }) => {
  await login(page);
  const pid = await newProject(page, unique('Offline'));
  const note = await newNote(page, pid, { title: 'First', text: 'one' });
  // Before the page connects: the connection can be cut off later.
  let cut = false;
  const sockets: { close: () => Promise<void> }[] = [];
  await page.routeWebSocket(/\/api\/ws\//, (ws) => {
    if (cut) return void ws.close();
    ws.connectToServer();
    sockets.push(ws);
  });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await expect(editor(page)).toContainText('one');
  await saved(page);
  cut = true;
  await context.setOffline(true);
  for (const ws of sockets) await ws.close();
  await expect(page.getByText('Offline', { exact: true })).toBeVisible();
  await editor(page).click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type(' and two');
  const questions: string[] = [];
  page.on('dialog', (dialog) => (questions.push(dialog.message()), dialog.dismiss()));
  await page.getByRole('navigation', { name: 'Project' }).getByRole('link', { name: 'Overview' }).click();
  await expect.poll(() => questions.length).toBe(1);
  await expect(editor(page)).toContainText('one and two');
  cut = false;
  await context.setOffline(false);
  await expect.poll(() => noteText(page, pid, note.id), { timeout: 40_000 }).toBe('one and two');
  await page.getByRole('navigation', { name: 'Project' }).getByRole('link', { name: 'Overview' }).click();
  await expect(page.getByRole('heading', { name: 'Overview' })).toBeVisible();
  expect(questions).toHaveLength(1);
});

test('an open note goes on after signing in again in another tab', async ({ page }) => {
  test.setTimeout(100_000);
  await login(page);
  const pid = await newProject(page, unique('Session'));
  const note = await newNote(page, pid, { title: 'First', text: 'one' });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  await saved(page);
  await api(page, 'POST', '/api/v1/auth/logout/', {});
  // The server ends the connection only at its next look; a request finds out at once.
  await page.getByRole('button', { name: 'New note' }).click();
  await page.getByRole('listitem').filter({ hasText: /^New note$/ }).first().click();
  const ended = page.getByRole('dialog', { name: 'You are signed out' });
  await expect(ended).toBeVisible();
  await expect(page.getByText('Offline', { exact: true })).toBeAttached({ timeout: 45_000 });
  await confirm(page);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(ended).toHaveCount(0);
  await saved(page);
  await editor(page).click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type(' and two');
  await expect.poll(() => noteText(page, pid, note.id)).toBe('one and two');
});

test('fields of a finished project cannot be emptied', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Finished'));
  const me = await api(page, 'GET', '/api/v1/pentestusers/self/');
  const finding = await api(page, 'POST', `${project(pid)}/findings/`, { assignee: { id: me.id }, data: { title: 'One' } });
  await api(page, 'PUT', `${project(pid)}/readonly/`, { readonly: true });
  await page.goto(`/projects/${pid}/reporting/findings/${finding.id}`);
  await expect(page.locator('.meta-field input').first()).toBeVisible();
  await expect(page.locator('.editor-frame .v-field__clearable')).toHaveCount(0);
});

test('the last change to a template is saved, wherever somebody goes', async ({ page }) => {
  await loginAsAdmin(page);
  const title = unique('Template');
  const { id } = await api(page, 'POST', '/api/v1/findingtemplates/', { translations: [{ language: 'en-US', is_main: true, data: { title } }] });
  await page.goto(`/templates/${id}`);
  await page.getByLabel('Title', { exact: true }).fill(`${title} changed`);
  const unlocked = page.waitForRequest((r) => r.url().endsWith('/unlock/'));
  await page.getByRole('link', { name: 'Templates' }).first().click();
  await expect(page).toHaveURL(/\/templates$/);
  expect((await unlocked).url()).toContain(`/findingtemplates/${id}/`);
  await expect.poll(async () => (await api(page, 'GET', `/api/v1/findingtemplates/${id}/`)).translations[0].data.title).toBe(`${title} changed`);
});

test('the last change on the overview of a project is saved, wherever somebody goes', async ({ page }) => {
  await login(page);
  const name = unique('Overview');
  const pid = await newProject(page, name);
  await page.goto(`/projects/${pid}`);
  await page.getByLabel('Name', { exact: true }).fill(`${name} changed`);
  await page.getByRole('link', { name: 'Projects' }).first().click();
  await expect(page).toHaveURL(/\/projects$/);
  await expect.poll(async () => (await api(page, 'GET', `${project(pid)}/`)).name).toBe(`${name} changed`);
});

test('whoever changes one thing does not bring back what others changed meanwhile', async ({ page }) => {
  await loginAsAdmin(page);
  const pid = await newProject(page, unique('Members'));
  const me = await api(page, 'GET', '/api/v1/pentestusers/self/');
  const other = await newUser(page);
  const members = [{ id: me.id, roles: [] }, { id: other.id, roles: [] }];
  await api(page, 'PATCH', `${project(pid)}/`, { members, tags: ['old'] });
  await page.goto(`/projects/${pid}`);
  await expect(page.getByText(`@${other.username}`)).toBeVisible();
  await api(page, 'PATCH', `${project(pid)}/`, { members: members.slice(0, 1), tags: ['new'] });
  await page.getByLabel('Name', { exact: true }).fill('Another name');
  await saved(page);
  const now = await api(page, 'GET', `${project(pid)}/`);
  expect(now.name).toBe('Another name');
  expect(now.tags).toEqual(['new']);
  expect(now.members.map((m: { id: string }) => m.id)).toEqual([me.id]);

  // The same for a group and for a user.
  const group = await api(page, 'POST', '/api/v1/usergroups/', { name: unique('group'), description: '', members: [me.id, other.id] });
  await page.goto('/groups');
  await page.getByRole('row', { name: new RegExp(group.name) }).click();
  await api(page, 'PATCH', `/api/v1/usergroups/${group.id}/`, { members: [me.id] });
  await page.getByLabel('Description').fill('Internal');
  await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
  await expect(page.getByText('Group saved')).toBeVisible();
  const { description, members: left } = (await api(page, 'GET', '/api/v1/usergroups/')).find((g: { id: string }) => g.id === group.id);
  expect([description, left.map((m: { id: string }) => m.id)]).toEqual(['Internal', [me.id]]);

  await page.goto(`/users/${other.id}`);
  await expect(page.getByLabel('Active')).toBeChecked();
  await api(page, 'PATCH', `/api/v1/pentestusers/${other.id}/`, { is_active: false });
  await page.getByLabel('Phone').fill('112');
  await saved(page);
  const user = await api(page, 'GET', `/api/v1/pentestusers/${other.id}/`);
  expect([user.phone, user.is_active]).toEqual(['112', false]);
});

test('the overview can be changed after another design was chosen', async ({ page }) => {
  await loginAsAdmin(page);
  const pid = await newProject(page, unique('Design'));
  const other = await api(page, 'POST', '/api/v1/projecttypes/', { name: unique('Other design'), scope: 'global' });
  await page.goto(`/projects/${pid}`);
  const design = page.getByRole('combobox', { name: 'Design', exact: true });
  const shown = page.locator('.v-autocomplete', { has: design });
  await design.click();
  await design.fill(other.name);
  await page.getByRole('option', { name: other.name }).click();
  await saved(page);
  await expect(shown).toContainText(other.name);
  await page.getByLabel('Name', { exact: true }).fill('After the change');
  await expect.poll(async () => (await api(page, 'GET', `${project(pid)}/`)).name).toBe('After the change');
  await expect(shown).toContainText(other.name);
});

test('files go on being uploaded while somebody is in another project', async ({ page }) => {
  await login(page);
  const [a, b] = [await newProject(page, unique('First')), await newProject(page, unique('Second'))];
  const upload = gate();
  await page.route('**/fieldwork/upload/', async (route) => {
    await upload.pass();
    await route.continue();
  });
  await page.goto(`/projects/${a}/fieldwork`);
  await expect(page.getByRole('button', { name: 'Upload', exact: true })).toBeVisible();
  const files = ['one.txt', 'two.txt'].map((name) => ({ name, mimeType: 'text/plain', buffer: Buffer.from(name) }));
  await page.locator('input[type=file]').first().setInputFiles(files);
  await upload.arrived;
  await page.getByRole('link', { name: 'Projects' }).first().click();
  await page.getByText(/^Second-/).first().click();
  await expect(page).toHaveURL(new RegExp(b));
  await page.getByRole('navigation', { name: 'Project' }).getByRole('link', { name: 'Fieldwork' }).click();
  upload.open();
  const names = async (id: string) => (await api(page, 'GET', `${project(id)}/fieldwork/`)).map((f: { name: string }) => f.name).sort();
  await expect.poll(() => names(a)).toEqual(['one.txt', 'two.txt']);
  expect(await names(b)).toEqual([]);
});

test('the lock of a design or template is given back, taken over and shown', async ({ page, browser }) => {
  await loginAsAdmin(page);
  const designs = (await api(page, 'GET', '/api/v1/projecttypes/?scope=global')).results;
  const name = unique('Design');
  const { id } = await api(page, 'POST', `/api/v1/projecttypes/${designs[0].id}/copy/`, { name, scope: 'global' });
  const lockOf = async (path: string) => (await api(page, 'GET', path)).lock_info;

  // Left before it was there.
  const loading = gate();
  await page.route(`**/api/v1/projecttypes/${id}/`, async (route) => {
    await loading.pass();
    await route.continue();
  });
  await page.goto('/designs');
  await page.getByText(name).click();
  await loading.arrived;
  await page.getByRole('link', { name: 'Templates' }).first().click();
  loading.open();
  await page.waitForTimeout(800);
  await page.unroute(`**/api/v1/projecttypes/${id}/`);
  expect(await lockOf(`/api/v1/projecttypes/${id}/`)).toBeNull();

  // Somebody else has it: nothing can be changed until they leave.
  const person = await newUser(page);
  const password = `Pass-${unique('x')}`;
  await api(page, 'PATCH', `/api/v1/pentestusers/${person.id}/`, { is_designer: true, is_template_editor: true });
  await api(page, 'POST', `/api/v1/pentestusers/${person.id}/reset-password/`, { password, must_change_password: false });
  const other = await (await browser.newContext()).newPage();
  await other.request.post('/api/v1/auth/login/', { data: { username: person.username, password } });
  const template = await api(page, 'POST', '/api/v1/findingtemplates/', { translations: [{ language: 'en-US', is_main: true, data: { title: unique('T') } }] });
  for (const [path, url, field] of [
    [`/api/v1/projecttypes/${id}/`, `/designs/${id}`, 'Name'],
    [`/api/v1/findingtemplates/${template.id}/`, `/templates/${template.id}`, 'Title'],
  ]) {
    await page.clock.install();
    await api(other, 'POST', `${path}lock/`, {});
    await page.goto(url);
    await expect(page.getByText(`${person.username} is editing this`)).toBeVisible();
    await expect(page.getByLabel(field, { exact: true })).not.toBeEditable();
    const change = path.includes('projecttypes') ? { name: 'Changed by them' } : { translations: [{ ...template.translations[0], data: { title: 'Changed by them' } }] };
    await api(other, 'PATCH', path, change);
    await api(other, 'POST', `${path}unlock/`, {});
    await page.clock.runFor(31_000);
    await expect(page.getByText(`${person.username} is editing this`)).toHaveCount(0);
    await expect(page.getByLabel(field, { exact: true })).toHaveValue('Changed by them');
    await expect(page.getByLabel(field, { exact: true })).toBeEditable();
  }
  await other.context().close();
});

test('a project that arrives late does not replace the one that is open', async ({ page }) => {
  await login(page);
  const [a, b] = [await newProject(page, unique('Slow')), await newProject(page, unique('Quick'))];
  const slow = gate();
  await page.route(`**${project(a)}/`, async (route) => {
    await slow.pass();
    await route.continue();
  });
  await page.goto('/projects');
  await page.getByText(/^Slow-/).first().click();
  await slow.arrived;
  await page.getByRole('link', { name: 'Projects' }).first().click();
  await page.getByText(/^Quick-/).first().click();
  await page.getByRole('navigation', { name: 'Project' }).getByRole('link', { name: 'Overview' }).click();
  await expect(page.getByLabel('Name', { exact: true })).toHaveValue(/^Quick/);
  const answered = page.waitForResponse(`**${project(a)}/`);
  slow.open();
  await answered;
  await page.waitForTimeout(500);
  await expect(page).toHaveURL(new RegExp(b));
  await expect(page.getByRole('heading', { level: 1 }).first()).toHaveText(/^Quick/);
  await page.getByLabel('Name', { exact: true }).fill('Changed');
  await saved(page);
  expect((await api(page, 'GET', `${project(b)}/`)).name).toBe('Changed');
});

test('designs that somebody may not change are shown to them only', async ({ page, browser }) => {
  await loginAsAdmin(page);
  await confirm(page);
  const person = await newUser(page);
  const password = `Pass-${unique('x')}`;
  await api(page, 'POST', `/api/v1/pentestusers/${person.id}/reset-password/`, { password, must_change_password: false });
  const design = (await api(page, 'GET', '/api/v1/projecttypes/?scope=global')).results[0].id;
  const other = await (await browser.newContext()).newPage();
  await other.request.post('/api/v1/auth/login/', { data: { username: person.username, password } });
  await other.goto(`/designs/${design}`);
  await expect(other.getByLabel('Name', { exact: true })).not.toBeEditable();
  await expect(other.getByRole('button', { name: 'Delete' })).toHaveCount(0);
  await other.goto(`/designs/${design}/findingfields`);
  await expect(other.getByRole('heading', { name: 'Finding fields' })).toBeVisible();
  await expect(other.getByRole('button', { name: 'Sort key' })).toHaveCount(0);
  await other.goto(`/designs/${design}/reportfields`);
  await expect(other.getByRole('heading', { name: 'Report fields' })).toBeVisible();
  await expect(other.getByRole('button', { name: 'Section', exact: true })).toHaveCount(0);
  await other.context().close();
});
