import AxeBuilder from '@axe-core/playwright'
import { test, expect, type Page } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-desktop.ts'\n${await response.text()}`,
    })
  })
})

async function openSettings(page: Page) {
  await page.goto('/')
  await page.getByRole('button', { name: 'Open settings' }).click()
  const dialog = page.getByRole('dialog', { name: 'Settings' })
  await expect(dialog.getByRole('tab', { name: 'Terminal', exact: true })).toBeVisible()
  return dialog
}

test('has no plugin settings in a build without the feature', async ({ page }) => {
  const dialog = await openSettings(page)
  await expect(dialog.getByRole('tab', { name: /Plugins/ })).toHaveCount(0)
})

test('runs a plugin only between consent and revocation', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('fixture-plugins', 'on'))
  const dialog = await openSettings(page)
  await dialog.getByRole('tab', { name: 'Plugins (preview)' }).click()
  const plugin = dialog.getByRole('listitem', { name: 'Hello' })
  await expect(plugin.getByText('Show notifications in the app')).toBeVisible()
  await expect(plugin.getByText('Not allowed', { exact: true })).toBeVisible()
  const command = plugin.getByRole('button', { name: 'Say hello' })
  await expect(command).toHaveCount(0)

  const allow = plugin.getByRole('button', { name: 'Allow and enable' })
  await allow.focus()
  await page.keyboard.press('Enter')
  await expect(plugin.getByText('Enabled', { exact: true })).toBeVisible()
  await command.click()
  await expect(page.getByText('Hello · Greeting: from the fixture')).toBeVisible()

  const accessibility = await new AxeBuilder({ page })
    .include('section.plugins')
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    .analyze()
  expect(accessibility.violations).toEqual([])

  await plugin.getByRole('button', { name: 'Disable' }).click()
  await expect(command).toHaveCount(0)
  await plugin.getByRole('button', { name: 'Revoke access' }).click()
  await expect(allow).toBeVisible()

  // Deleting files takes a second, explicit step.
  await plugin.getByRole('button', { name: 'Uninstall' }).click()
  await plugin.getByRole('button', { name: 'Keep plugin' }).click()
  await expect(plugin.getByRole('button', { name: 'Delete plugin files' })).toHaveCount(0)
})
