import { expect, test } from '@playwright/test';
import { api, gate, loginAsAdmin, newProject, newUser, unique } from './helpers';

const USERS = '/api/v1/pentestusers';

test('what was changed last about a user is saved, wherever somebody goes', async ({ page }) => {
  await loginAsAdmin(page);
  const { id } = await newUser(page);
  await page.goto(`/users/${id}`);
  await page.getByLabel('Phone').fill('112');
  const saved = page.waitForRequest((r) => r.method() === 'PATCH');
  await page.getByRole('link', { name: 'Users' }).first().click();
  await expect(page).toHaveURL(/\/users$/);
  expect((await saved).url()).toContain(`/pentestusers/${id}/`);
  await expect.poll(async () => (await api(page, 'GET', `${USERS}/${id}/`)).phone).toBe('112');
});

test('a new user can be changed right after they were made', async ({ page }) => {
  await loginAsAdmin(page);
  const [first, second] = [unique('first'), unique('second')];
  await page.goto('/users/new');
  await page.getByLabel('Username').fill(first);
  await page.getByLabel('Initial password').fill('Some-Password-4711!');
  await page.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(page).toHaveURL(/\/users\/[0-9a-f-]{36}$/);
  const id = page.url().split('/').pop();
  await page.getByLabel('Phone').fill('113');
  await expect(page.getByText('Saved', { exact: true })).toBeVisible();
  expect((await api(page, 'GET', `${USERS}/${id}/`)).phone).toBe('113');

  // Nothing of them is left for the next one.
  await page.goBack();
  await expect(page).toHaveURL(/\/users\/new$/);
  await expect(page.getByLabel('Username')).toHaveValue('');
  await expect(page.getByLabel('Initial password')).toHaveValue('');
  await page.getByLabel('Username').fill(second);
  await page.getByRole('button', { name: 'Create', exact: true }).click();
  await expect(page.getByRole('heading', { name: second })).toBeVisible();
});

test('ways to sign in that cannot be read are not taken for none', async ({ page }) => {
  await loginAsAdmin(page);
  const { id } = await newUser(page);
  await page.goto(`/users/${id}`);
  const methods = page.locator('.v-card', { hasText: 'Sign-in methods' });
  await expect(methods.getByText('None', { exact: true })).toHaveCount(3);
  await page.route(`**${USERS}/${id}/apitokens/`, (route) => route.fulfill({ status: 500, json: { detail: 'broken' } }));
  await page.reload();
  await expect(methods.getByText('None', { exact: true })).toHaveCount(2);
  await expect(methods.getByRole('alert')).toHaveText('AXIOM could not read them, so there may be some. Load the page again.');
});

test('the name of a project is typed again for each question', async ({ page }) => {
  await loginAsAdmin(page);
  const name = unique('Project');
  const id = await newProject(page, name);
  await page.goto(`/projects/${id}`);
  const dialog = page.getByRole('dialog');
  const typed = dialog.getByRole('textbox');
  const open = page.getByRole('button', { name: 'Delete', exact: true });
  await open.click();
  await typed.fill(name);
  await expect(dialog.getByRole('button', { name: 'Delete' })).toBeEnabled();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect(dialog).toHaveCount(0);
  await open.click();
  await expect(typed).toHaveValue('');
  await expect(dialog.getByRole('button', { name: 'Delete' })).toBeDisabled();
});

test('the audit log shows what was chosen last, whatever is still on its way', async ({ page }) => {
  await loginAsAdmin(page);
  await newUser(page);
  const all = gate();
  await page.route(/\/api\/v1\/utils\/auditlog\/$/, async (route) => {
    await all.pass();
    await route.continue();
  });
  await page.goto('/admin/auditlog');
  await all.arrived;
  await page.locator('.v-select').click();
  await page.getByRole('option', { name: 'User created', exact: true }).click();
  const kinds = page.locator('tbody .mono');
  await expect(kinds.first()).toHaveText('user.created');
  const late = page.waitForResponse(/\/auditlog\/$/);
  all.open();
  await late;
  await page.waitForTimeout(300);
  expect(new Set(await kinds.allTextContents())).toEqual(new Set(['user.created']));
});
