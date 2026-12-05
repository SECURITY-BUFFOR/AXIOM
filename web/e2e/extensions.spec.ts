import { expect, test } from '@playwright/test';
import { login, newProject } from './helpers';

// Needs ENABLED_PLUGINS including demoplugin and AI_AGENT_MODELS with a reachable model
// (e2e/README.md has a mock).

test('demo plugin page loads in its frame and calls its API', async ({ page }) => {
  await login(page);
  await page.getByRole('link', { name: 'Demo Plugin' }).click();
  const frame = page.frameLocator('iframe.plugin-iframe');
  await expect(frame.locator('#greeting')).toContainText(/, .+!/);
  await frame.locator('#note-text').fill('written in the browser test');
  await frame.getByRole('button', { name: 'Add' }).click();
  await expect(frame.locator('#notes')).toContainText('written in the browser test');
});

test('AI chat answers in Ask mode with streamed text', async ({ page }) => {
  await login(page);
  const pid = await newProject(page, `E2E chat ${Date.now()}`);
  await page.goto(`/projects/${pid}`);
  await page.getByRole('button', { name: 'Assistant' }).click();
  const panel = page.locator('.chat-panel');
  await panel.getByPlaceholder('Ask about this project…').fill('What is in this project?');
  await panel.getByTitle('Send (Enter)').click();
  await expect(panel.locator('.msg-user')).toContainText('What is in this project?');
  await expect(panel.getByText('Read the outline')).toBeVisible();
  await expect(panel.locator('.markdown-preview').last()).toContainText(/This project has \d+ report sections, \d+ findings and \d+ notes\./);
  // The thread is listed afterwards.
  await panel.getByTitle('All chats').click();
  await expect(panel.getByText('What is in this project?')).toBeVisible();
});
