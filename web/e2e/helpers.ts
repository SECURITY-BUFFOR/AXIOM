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

/** A request with the session of the page. */
export async function api(page: Page, method: string, path: string, data?: unknown) {
  const res = await page.request.fetch(path, { method, data, headers: { 'Content-Type': 'application/json' } });
  expect(res.ok(), `${method} ${path}: ${res.status()} ${await res.text()}`).toBeTruthy();
  return res.status() === 204 ? null : res.json();
}

/** Signs in a second time, which confirms who somebody is. */
export const confirm = (page: Page) => api(page, 'POST', '/api/v1/auth/login/', { username, password });

export async function loginAsAdmin(page: Page) {
  await login(page);
  await confirm(page);
  await api(page, 'POST', '/api/v1/pentestusers/self/admin/enable/', {});
}

export const unique = (what: string) => `${what}-${Date.now()}-${Math.floor(Math.random() * 1000)}`;

export async function newUser(page: Page): Promise<{ id: string; username: string }> {
  const name = unique('person');
  const { id } = await api(page, 'POST', '/api/v1/pentestusers/', { username: name, password: `Pass-${unique('x')}` });
  return { id, username: name };
}

/** Something that waits: `arrived` when somebody comes, who goes on after `open`. */
export function gate() {
  let arrive = () => {};
  let open = () => {};
  const arrived = new Promise<void>((done) => (arrive = done));
  const opened = new Promise<void>((done) => (open = done));
  return { arrived, open: () => open(), pass: async () => (arrive(), opened) };
}
