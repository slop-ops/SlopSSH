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
  const tab = dialog.getByRole('tab', { name: 'Plugins (preview)' })
  await expect(tab).toBeInViewport({ ratio: 1 })
  await tab.click()
  const plugin = dialog.getByRole('listitem', { name: 'Hello' })
  await expect(plugin.getByText('Show notifications in the app')).toBeVisible()
  await expect(plugin.getByText('Not allowed', { exact: true })).toBeVisible()
  const command = plugin.getByRole('button', { name: 'Say hello' })
  await expect(command).toHaveCount(0)

  const allow = plugin.getByRole('button', { name: 'Allow and enable' })
  await allow.focus()
  await page.keyboard.press('Enter')
  await expect(plugin.getByText('Enabled', { exact: true })).toBeVisible()
  // The button that had the focus is gone, yet Escape still reaches the dialog.
  await expect(allow).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await page.getByRole('button', { name: 'Open settings' }).click()
  await tab.click()
  await command.click()
  await expect(page.getByText('Hello · Greeting: from the fixture')).toBeVisible()

  const accessibility = await new AxeBuilder({ page })
    .include('section.plugins')
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    .analyze()
  expect(accessibility.violations).toEqual([])

  // An enabled plugin's command is also in the palette.
  await dialog.getByRole('button', { name: 'Close settings' }).click()
  await page.keyboard.press('Control+Shift+P')
  const palette = page.getByRole('dialog', { name: 'Command palette' })
  const entry = palette.getByRole('option', { name: 'Hello: Say hello' })
  await entry.click()
  await expect(page.getByText('Hello · Greeting: from the fixture')).toHaveCount(2)
  await page.getByRole('button', { name: 'Open settings' }).click()
  await dialog.getByRole('tab', { name: 'Plugins (preview)' }).click()

  await plugin.getByRole('button', { name: 'Disable' }).click()
  await expect(command).toHaveCount(0)
  await dialog.getByRole('button', { name: 'Close settings' }).click()
  await page.keyboard.press('Control+Shift+P')
  await expect(palette.getByRole('option').first()).toBeVisible()
  await expect(entry).toHaveCount(0)
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'Open settings' }).click()
  await dialog.getByRole('tab', { name: 'Plugins (preview)' }).click()
  await plugin.getByRole('button', { name: 'Revoke access' }).click()
  await expect(allow).toBeVisible()

  // Deleting files takes a second, explicit step.
  await plugin.getByRole('button', { name: 'Uninstall' }).click()
  await plugin.getByRole('button', { name: 'Keep plugin' }).click()
  await expect(plugin.getByRole('button', { name: 'Delete plugin files' })).toHaveCount(0)
})
