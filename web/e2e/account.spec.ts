import { expect, test } from '@playwright/test';
import { login, password } from './helpers';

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
