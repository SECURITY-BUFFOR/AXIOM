import { expect, test, type Page } from '@playwright/test';
import { login, newProject, password } from './helpers';

const command = (version: string) => `deploy/update.sh --image ghcr.io/security-buffor/axiom:${version}`;

/** From now on the server says that this version is out; without one it says that there is none. */
async function newest(page: Page, version: () => string | null) {
  await page.route('**/api/public/utils/settings/', async (route) => {
    const response = await route.fetch();
    const update = version() && { version: version(), running: '1.0.0', command: command(version()!) };
    await route.fulfill({ response, json: { ...(await response.json()), update } });
  });
}
const alert = (page: Page) => page.getByRole('region', { name: 'New version' });
/** All of the text is inside the bar, also on the narrowest phone. */
async function allOfItShows(page: Page) {
  const size = page.viewportSize()!;
  for (const width of [320, 390, 700, 960, 1280]) {
    await page.setViewportSize({ width, height: 844 });
    const hidden = () => alert(page).evaluate((bar) => {
      const [text, box] = [bar.querySelector('p')!, bar].map((e) => e.getBoundingClientRect());
      return Math.ceil(Math.max(box.top - text.top, text.bottom - box.bottom, text.right - box.right, 0));
    });
    await expect.poll(hidden, { message: `at a width of ${width}` }).toBe(0);
  }
  await page.setViewportSize(size);
}

test('a superuser is told what to run when a new version is out', async ({ page }) => {
  let version: string | null = null;
  await newest(page, () => version);
  await login(page);
  await expect(page.getByRole('link', { name: 'Projects' }).first()).toBeVisible();
  await expect(alert(page)).toHaveCount(0);

  version = '99.0.0';
  await page.reload();
  await expect(alert(page)).toContainText('Version 99.0.0 is available. This server runs 1.0.0. To update, run deploy/update.sh --image ghcr.io/security-buffor/axiom:99.0.0 on the server.');
  const how = alert(page).getByRole('link', { name: 'How to update' });
  await allOfItShows(page);
  await expect(how).toHaveAttribute('href', 'https://axiom.securitybuffor.com/docs/setup/updates/');
  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
  await page.setViewportSize(size);

  await alert(page).getByRole('button', { name: 'Hide until the next version' }).click();
  await expect(alert(page)).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole('link', { name: 'Projects' }).first()).toBeVisible();
  await expect(alert(page)).toHaveCount(0);
  version = '99.0.1';
  await page.reload();
  await expect(alert(page)).toContainText('Version 99.0.1 is available.');
});

test('after Run now the alert appears by itself', async ({ page }) => {
  let version: string | null = null;
  await newest(page, () => version);
  await login(page);
  await page.getByRole('button', { name: /^Account menu/ }).click();
  await page.getByText('Enable superuser mode').click();
  await page.getByLabel('Password').fill(password);
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByTitle('Superuser mode is on')).toBeVisible();
  await page.goto('/admin/tasks');
  const task = page.getByRole('row').filter({ hasText: 'Check updates' });
  await expect(task).toContainText('1 day');
  await expect(alert(page)).toHaveCount(0);
  version = '99.0.0';
  await task.getByRole('button', { name: 'Run now' }).click();
  await expect(alert(page)).toBeVisible();
});

test('a project keeps its place under the alert', async ({ page }) => {
  await newest(page, () => '99.0.0');
  await login(page);
  const pid = await newProject(page, `E2E update ${Date.now()}`);
  await page.goto(`/projects/${pid}/reporting`);
  await expect(page.getByRole('button', { name: 'Add finding' })).toBeVisible();
  await expect(alert(page)).toBeVisible();
  const gap = () => page.locator('.project-shell').evaluate((m) => Math.round(m.getBoundingClientRect().bottom - window.innerHeight));
  await expect.poll(gap).toBe(0);
  await alert(page).getByRole('button', { name: 'Hide until the next version' }).click();
  await expect(alert(page)).toHaveCount(0);
  await expect.poll(gap).toBe(0);
});
