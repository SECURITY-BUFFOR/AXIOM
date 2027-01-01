import { expect, test } from '@playwright/test';
import { api, login, newProject, unique, username } from './helpers';

test('login rejects a wrong password and accepts the right one', async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Username').fill(username || 'nobody');
  await page.getByLabel('Password').fill('definitely-wrong');
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByRole('alert')).toBeVisible();
  await login(page);
  await expect(page.getByText('Projects').first()).toBeVisible();
});

test('create a project, add a finding and edit its title', async ({ page }) => {
  await login(page);
  const name = `E2E project ${Date.now()}`;
  await page.goto('/projects/new');
  await page.getByLabel('Name').fill(name);
  await page.getByLabel('Design').click();
  await page.getByRole('option').first().click();
  await page.getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/projects\/[0-9a-f-]{36}/);
  await page.getByRole('navigation', { name: 'Project' }).getByRole('link', { name: 'Reporting' }).click();
  await page.getByRole('button', { name: 'Add finding' }).click();
  await page.getByLabel('Title (blank finding)').fill('E2E finding');
  await page.getByRole('dialog').getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(/\/findings\/[0-9a-f-]{36}/);
  const title = page.getByLabel('Title', { exact: true });
  await expect(title).toHaveValue('E2E finding');
  await title.fill('E2E finding renamed');
  // Saved through the live collaboration: survives a reload.
  await page.waitForTimeout(1500);
  await page.reload();
  await expect(page.getByLabel('Title', { exact: true })).toHaveValue('E2E finding renamed');
});

test('project notes: create a note and offer export and import', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, `E2E notes ${Date.now()}`);
  await page.goto(`/projects/${pid}/notes`);
  await page.getByRole('button', { name: 'New note' }).click();
  await page.getByRole('listitem').filter({ hasText: 'New note' }).first().click();
  await page.getByPlaceholder('Untitled').fill('Recon results');
  await expect(page.getByText('Recon results').first()).toBeVisible();
  await page.getByRole('button', { name: 'Export and import' }).click();
  await expect(page.getByText('Export all notes')).toBeVisible();
  await expect(page.getByText('Import notes…')).toBeVisible();
});

test('notes: nest with the keyboard and by dragging, order survives a reload', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, `E2E note tree ${Date.now()}`);
  await page.goto(`/projects/${pid}/notes`);
  for (const title of ['Alpha', 'Beta']) {
    await page.getByRole('button', { name: 'New note' }).click();
    await page.getByRole('listitem').filter({ hasText: /^New note$/ }).first().click();
    await expect(page.getByPlaceholder('Untitled')).toHaveValue(''); // the new note is open
    await page.getByPlaceholder('Untitled').fill(title);
    await expect(page.getByRole('treeitem', { name: title })).toBeVisible();
  }
  const beta = page.getByRole('treeitem', { name: 'Beta' });
  // Alt+→ makes Beta a child of the note above it.
  await beta.focus();
  await page.keyboard.press('Alt+ArrowRight');
  await expect(beta).toHaveAttribute('aria-level', '2');
  // Drag it back out: drop below Alpha's subtree at the far left (top level).
  const alpha = page.getByRole('treeitem', { name: 'Alpha' });
  const box = (await beta.boundingBox())!;
  await beta.dragTo(page.locator('.note-tree'), { targetPosition: { x: 4, y: box.y - (await page.locator('.note-tree').boundingBox())!.y + box.height - 2 } });
  await expect(beta).toHaveAttribute('aria-level', '1');
  await expect(alpha).toHaveAttribute('aria-level', '1');
  await page.waitForTimeout(800);
  await page.reload();
  await expect(page.getByRole('treeitem', { name: 'Beta' })).toHaveAttribute('aria-level', '1');
});

test('pictures and files written as HTML are found in the preview', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, unique('Pictures'));
  const base = `/api/v1/pentestprojects/${pid}`;
  const csrf = (await page.context().cookies()).find((c) => c.name === 'csrftoken')?.value || '';
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';
  const file = { name: 'shot.png', mimeType: 'image/png', buffer: Buffer.from(png, 'base64') };
  const res = await page.request.post(`${base}/images/`, { headers: { 'X-CSRFToken': csrf }, multipart: { file } });
  expect(res.ok(), await res.text()).toBeTruthy();
  const { name } = await res.json();
  const text = `![markdown](/images/name/${name})\n\n<img alt="html" src="/images/name/${name}"> <a href="/files/name/scan.txt">scan</a>`;
  const note = await api(page, 'POST', `${base}/notes/`, { title: 'Pictures', text });
  await page.goto(`/projects/${pid}/notes/${note.id}`);
  const preview = page.locator('.markdown-preview');
  for (const alt of ['markdown', 'html']) {
    const width = preview.getByAltText(alt, { exact: true }).evaluate((img: HTMLImageElement) => img.decode().then(() => img.naturalWidth));
    await expect(width, alt).resolves.toBe(1);
  }
  await expect(preview.getByText('scan')).toHaveAttribute('href', `${base}/files/name/scan.txt`);
});
