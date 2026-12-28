import { expect, test, type APIRequestContext, type Browser, type Page } from '@playwright/test';
import { login, password, username } from './helpers';

// Two people in two browsers on the same project: live text merging, presence, notes.

async function csrfHeaders(page: Page) {
  const csrf = (await page.context().cookies()).find((c) => c.name === 'csrftoken')?.value || '';
  return { 'X-CSRFToken': csrf, 'Content-Type': 'application/json' };
}

async function post(req: APIRequestContext, page: Page, url: string, data: unknown) {
  const res = await req.post(url, { headers: await csrfHeaders(page), data });
  expect(res.ok(), `${url}: ${await res.text()}`).toBeTruthy();
  return res.json();
}

/** Second user, a project with both as members and one finding, created by the (superuser) E2E user. */
async function setup(page: Page) {
  const req = page.request;
  await post(req, page, '/api/v1/auth/login/', { username, password }); // recent login for superuser mode
  await post(req, page, '/api/v1/pentestusers/self/admin/enable/', {});
  const name = `collab-${Date.now().toString(36)}`;
  const pw = `Collab-${Math.random().toString(36).slice(2)}-Pw9!`;
  const other = await post(req, page, '/api/v1/pentestusers/', { username: name, password: pw, is_active: true });
  const designs = await (await req.get('/api/v1/projecttypes/?scope=global&search=Security%20Buffor%20Penetration%20Test%20Report')).json();
  const design = designs.results?.find((d: { name: string }) => d.name === 'Security Buffor Penetration Test Report')?.id;
  expect(design, 'the starter design is seeded (axiom seed)').toBeTruthy();
  const me = await (await req.get('/api/v1/pentestusers/self/')).json();
  const project = await post(req, page, '/api/v1/pentestprojects/', {
    name: `Collab ${name}`,
    project_type: design,
    members: [
      { id: me.id, roles: ['lead'] },
      { id: other.id, roles: ['pentester'] },
    ],
  });
  const finding = await post(req, page, `/api/v1/pentestprojects/${project.id}/findings/`, { data: { title: 'Shared finding', description: 'Start.' } });
  await post(req, page, '/api/v1/pentestusers/self/admin/disable/', {});
  return { project: project.id as string, finding: finding.id as string, other: { name, pw } };
}

async function secondUser(browser: Browser, name: string, pw: string) {
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  await page.goto('/login');
  await page.getByLabel('Username').fill(name);
  await page.getByLabel('Password').fill(pw);
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page).not.toHaveURL(/\/login/);
  return page;
}

const description = (page: Page) => page.locator('.markdown-field', { has: page.locator('.md-label', { hasText: /description/i }) }).first().locator('.cm-content');

/** Editor text without the name labels of other people's cursors. */
const docText = (loc: ReturnType<Page['locator']>) =>
  loc.evaluate((el) => {
    const copy = el.cloneNode(true) as HTMLElement;
    copy.querySelectorAll('.cm-remote-cursor').forEach((c) => c.remove());
    return Array.from(copy.querySelectorAll('.cm-line')).map((l) => l.textContent).join('\n');
  });

test('two people edit the same finding at the same time', async ({ page, browser }) => {
  await login(page);
  const { project, finding, other } = await setup(page);
  const bob = await secondUser(browser, other.name, other.pw);
  const url = `/projects/${project}/reporting/findings/${finding}`;
  await page.goto(url);
  await bob.goto(url);
  const a = description(page);
  const b = description(bob);
  await expect(a).toContainText('Start.');
  await expect(b).toContainText('Start.');

  // Both type at once: Alice at the end, Bob at the start.
  await a.click();
  await page.keyboard.press('Control+End');
  await b.click();
  await bob.keyboard.press('Control+Home');
  await Promise.all([page.keyboard.type(' Alice was here.', { delay: 25 }), bob.keyboard.type('Bob first. ', { delay: 25 })]);
  const merged = 'Bob first. Start. Alice was here.';
  await expect.poll(() => docText(a)).toBe(merged);
  await expect.poll(() => docText(b)).toBe(merged);

  // Presence: each sees the other's cursor in the field.
  await expect(page.locator('.cm-remote-cursor').first()).toBeVisible();
  await expect(bob.locator('.cm-remote-cursor').first()).toBeVisible();

  // A plain text field merges too.
  const titleA = page.getByLabel('Title', { exact: true });
  const titleB = bob.getByLabel('Title', { exact: true });
  await titleA.click();
  await titleA.press('End');
  await page.keyboard.type(' (confirmed)', { delay: 20 });
  await expect(titleB).toHaveValue('Shared finding (confirmed)');
  // Sidebar of the other person follows the title.
  await expect(bob.locator('.ws-finding', { hasText: 'Shared finding (confirmed)' })).toBeVisible();

  // Survives a reload (saved on the server, not just exchanged).
  await page.waitForTimeout(1000);
  await bob.reload();
  await expect.poll(() => docText(description(bob))).toBe(merged);
  await bob.context().close();
});

test('notes created by one person appear for the other', async ({ page, browser }) => {
  await login(page);
  const { project, other } = await setup(page);
  const bob = await secondUser(browser, other.name, other.pw);
  await page.goto(`/projects/${project}/notes`);
  await bob.goto(`/projects/${project}/notes`);
  await page.getByRole('button', { name: 'New note' }).click();
  await page.getByRole('listitem').filter({ hasText: /^New note$/ }).first().click();
  await expect(page.getByPlaceholder('Untitled')).toHaveValue('');
  await page.getByPlaceholder('Untitled').fill('Shared recon');
  await expect(bob.getByRole('treeitem', { name: 'Shared recon' })).toBeVisible();
  await bob.getByRole('treeitem', { name: 'Shared recon' }).click();
  const textA = page.locator('.markdown-field .cm-content').first();
  const textB = bob.locator('.markdown-field .cm-content').first();
  await textA.click();
  await page.keyboard.type('Port 443 open.', { delay: 20 });
  await expect.poll(() => docText(textB)).toBe('Port 443 open.');
  await bob.context().close();
});
