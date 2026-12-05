import { expect, type Page } from '@playwright/test';

export const username = process.env.E2E_USERNAME || '';
export const password = process.env.E2E_PASSWORD || '';

export async function login(page: Page) {
  if (!username || !password) throw new Error('Set E2E_USERNAME and E2E_PASSWORD');
  await page.goto('/login');
  await page.getByLabel('Username').fill(username);
  await page.getByLabel('Password').fill(password);
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page).not.toHaveURL(/\/login/);
}

/** A project to work in, created through the API with the first design. */
export async function newProject(page: Page, name: string): Promise<string> {
  const csrf = (await page.context().cookies()).find((c) => c.name === 'csrftoken')?.value || '';
  const headers = { 'X-CSRFToken': csrf, 'Content-Type': 'application/json' };
  const designs = await (await page.request.get('/api/v1/projecttypes/?scope=global')).json();
  const design = designs.results?.[0]?.id;
  expect(design, 'a global design exists').toBeTruthy();
  const res = await page.request.post('/api/v1/pentestprojects/', { headers, data: { name, project_type: design } });
  expect(res.ok(), await res.text()).toBeTruthy();
  return (await res.json()).id;
}
