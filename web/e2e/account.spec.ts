import { expect, test } from '@playwright/test';
import { api, confirm, gate, login, password, unique, username } from './helpers';

test('changing the email address asks to confirm the identity and keeps what was typed', async ({ page }) => {
  await login(page);
  await page.goto('/users/self');

  // Personal data saves by itself, without a confirmation.
  const phone = `+48 ${Date.now()}`;
  await page.getByLabel('Phone').fill('');
  await page.getByLabel('Phone').pressSequentially(phone);
  await expect(page.getByText('Saved')).toBeVisible();

  const email = `e2e-${Date.now()}@example.test`;
  await page.getByLabel('Email').fill(email);
  await page.waitForTimeout(1500); // Longer than the autosave delay: nothing happens before Save.
  await expect(page).toHaveURL(/\/users\/self$/);
  await page.getByRole('button', { name: 'Save sign-in details' }).click();

  await expect(page).toHaveURL(/\/login\/reauth/);
  await page.getByLabel('Password').fill(password);
  await page.getByRole('button', { name: 'Continue' }).click();

  await expect(page).toHaveURL(/\/users\/self$/);
  await expect(page.getByLabel('Email')).toHaveValue(email);
  await page.getByRole('button', { name: 'Save sign-in details' }).click();
  await expect(page.getByText('Sign-in details saved')).toBeVisible();

  await page.reload();
  await expect(page.getByLabel('Email')).toHaveValue(email);
  await expect(page.getByLabel('Phone')).toHaveValue(phone);
});

test('a change that is taken back while it is saved is taken back on the server, too', async ({ page }) => {
  await login(page);
  await page.goto('/users/self');
  const phone = page.getByLabel('Phone');
  // The first change counts, too, however it comes.
  await phone.fill('1');
  await expect(page.getByText('Saved', { exact: true })).toBeVisible();
  const save = gate();
  await page.route('**/api/v1/pentestusers/self/', async (route) => {
    if (route.request().method() !== 'PATCH') return route.fallback();
    await save.pass();
    await route.continue();
  });
  await phone.fill('2');
  await save.arrived;
  await phone.fill('1');
  await page.waitForTimeout(1200); // Longer than the autosave delay.
  save.open();
  await expect.poll(async () => (await api(page, 'GET', '/api/v1/pentestusers/self/')).phone).toBe('1');
  await page.waitForTimeout(500);
  expect((await api(page, 'GET', '/api/v1/pentestusers/self/')).phone).toBe('1');
});

test('a new token is shown once, and it says when it was not copied', async ({ page }) => {
  await login(page);
  await confirm(page);
  await page.goto('/users/self/security');
  const open = page.getByRole('button', { name: 'New token' });
  const dialog = page.getByRole('dialog');
  await open.click();
  await dialog.getByLabel('Name').fill(unique('script'));
  await dialog.getByRole('button', { name: 'Create' }).click();
  await expect(dialog).toContainText('It is shown only once.');
  const refuses = (on: boolean) =>
    page.evaluate((on) => Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async () => (on ? Promise.reject(new Error('no')) : undefined) } }), on);
  await refuses(true);
  await dialog.locator('.mdi-content-copy').click();
  await expect(page.getByText('The browser does not allow copying here. Select the token and copy it.')).toBeVisible();
  await expect(page.getByText('Copied', { exact: true })).toHaveCount(0);
  await refuses(false);
  await dialog.locator('.mdi-content-copy').click();
  await expect(page.getByText('Copied', { exact: true })).toBeVisible();

  // However somebody closes it.
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await open.click();
  await expect(dialog.getByLabel('Name')).toHaveValue('');
  await expect(dialog.getByRole('button', { name: 'Create' })).toBeDisabled();
});

test('backup codes have letters, so phones show all keys for them', async ({ page }) => {
  const mfa = [
    { id: 'a', name: 'Phone', method_type: 'totp', is_primary: true },
    { id: 'b', name: 'Backup codes', method_type: 'backup', is_primary: false },
  ];
  await page.route('**/api/v1/auth/login/', (route) => route.fulfill({ json: { status: 'mfa-required', mfa } }));
  await page.goto('/login');
  await page.getByLabel('Username').fill('somebody');
  await page.getByLabel('Password').fill('something');
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByLabel('Code', { exact: true })).toHaveAttribute('inputmode', 'numeric');
  await page.locator('.v-select').click();
  await page.getByRole('option', { name: 'Backup codes' }).click();
  await expect(page.getByLabel('Code', { exact: true })).toHaveAttribute('inputmode', 'text');
});

test('whoever is signed out meanwhile is told so, and goes on where they were', async ({ page, context }) => {
  await login(page);
  await page.goto('/users/self');
  const ended = page.getByRole('dialog', { name: 'You are signed out' });
  const phone = page.getByLabel('Phone');
  await expect(phone).toBeVisible();
  await context.clearCookies();
  await phone.fill('112');
  await expect(ended).toBeVisible();
  await expect(page.getByText('Authentication credentials were not provided.')).toHaveCount(0);

  // In another tab, and nothing that was typed here is lost.
  const [other] = await Promise.all([context.waitForEvent('page'), ended.getByRole('link', { name: 'Sign in in a new tab' }).click()]);
  const back = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  // It stays until somebody is there again.
  await back();
  await page.waitForTimeout(300);
  await expect(ended).toBeVisible();
  await other.getByLabel('Username').fill(username);
  await other.getByLabel('Password').fill(password);
  await other.getByRole('button', { name: 'Continue' }).click();
  await expect(other).toHaveURL(/\/projects$/);
  await other.close();
  await back();
  await expect(ended).toHaveCount(0);
  await expect(phone).toHaveValue('112');
  await phone.fill('113');
  await expect(page.getByText('Saved', { exact: true })).toBeVisible();
  expect((await api(page, 'GET', '/api/v1/pentestusers/self/')).phone).toBe('113');

  // Or here.
  await context.clearCookies();
  await page.getByRole('link', { name: 'Templates' }).first().click();
  await ended.getByRole('link', { name: 'Sign in here' }).click();
  await expect(page).toHaveURL(/\/login\?redirect=(%2F|\/)templates$/);
  await page.getByLabel('Username').fill(username);
  await page.getByLabel('Password').fill(password);
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page).toHaveURL(/\/templates$/);
  await expect(ended).toHaveCount(0);
});

test('superuser mode leads back to the page, however early somebody clicks', async ({ page }) => {
  await login(page);
  // The page itself takes longer than the bar above it.
  const self = gate();
  await page.route('**/assets/Self-*.js', async (route) => {
    await self.pass();
    await route.continue();
  });
  await page.goto('/users/self', { waitUntil: 'commit' });
  const menu = page.getByRole('button', { name: /^Account menu/ });
  const mode = page.getByText('Enable superuser mode');
  const early = await menu.click({ timeout: 2000 }).then(() => mode.click({ timeout: 2000 })).then(() => true, () => false);
  self.open();
  if (!early) {
    if (!(await mode.isVisible())) await menu.click();
    await mode.click();
  }
  await expect(page).toHaveURL(/\/login\/reauth\?redirect=(%2F|\/)users(%2F|\/)self&then=admin$/);
});
