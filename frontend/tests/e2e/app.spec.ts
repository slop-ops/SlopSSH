import AxeBuilder from '@axe-core/playwright'
import { test, expect } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-desktop.ts'\n${await response.text()}`,
    })
  })
})

test('shows the saved host navigation on first launch', async ({ page }) => {
  await page.goto('/')
  await expect(page).toHaveTitle('SlopSSH')
  const navigation = page.getByRole('navigation', { name: 'Session list' })
  await expect(navigation.getByRole('heading', { name: 'Saved Hosts' })).toBeVisible()
  await expect(navigation.getByRole('button', { name: 'Add session', exact: true })).toBeEnabled()
  const accessibility = await new AxeBuilder({ page })
    .include('aside.sidebar')
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    .analyze()
  expect(accessibility.violations).toEqual([])
})

test('opens settings with the keyboard and dismisses it with Escape', async ({ page }) => {
  await page.goto('/')
  const settings = page.getByRole('button', { name: 'Open settings' })
  await settings.focus()
  await page.keyboard.press('Enter')
  const dialog = page.getByRole('dialog', { name: 'Settings' })
  await expect(dialog).toBeVisible()
  // A new profile stores the older theme name "dark".
  await expect(dialog.getByLabel('Theme')).toHaveValue('jetbrains-dark')
  await expect(dialog.locator('label', { hasText: 'Theme' })).toHaveCSS('border-top-style', 'none')
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect(settings).toBeFocused()
})

test('shows the SSH fingerprint and rejects the exact pending request on Escape', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: /Test host/ }).click()
  const dialog = page.getByRole('dialog', { name: 'Verify SSH host key' })
  await expect(page.getByText('Waiting for host key approval…', { exact: true })).toBeVisible()
  await expect(dialog.getByText('fixture.invalid · port 22')).toBeVisible()
  await expect(dialog.getByText('SHA256:test-fingerprint')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Reject' })).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect(page.getByText('SSH key approval was cancelled for fixture.invalid:22')).toBeVisible()
})

test('validates and saves a custom local shell profile', async ({ page }) => {
  await page.goto('/')
  const opener = page.getByRole('button', { name: 'Open settings' })
  await opener.click()
  const dialog = page.getByRole('dialog', { name: 'Settings' })
  const terminalTab = dialog.getByRole('tab', { name: 'Terminal', exact: true })
  await terminalTab.click()
  await dialog.getByLabel('Profile').selectOption('custom')
  await dialog.getByLabel('Executable path').fill('/fixture/custom shell')
  await dialog.getByLabel('Working directory (optional)').fill('/fixture/working directory')
  const args = dialog.getByLabel('Arguments (JSON array)')
  await args.fill('invalid')
  await expect(dialog.getByText('Check the JSON syntax of the arguments and environment.')).toBeVisible()
  await args.fill('["--flag","one argument"]')
  await dialog.getByLabel('Environment overrides (JSON object)').fill('{"FIXTURE":"with spaces"}')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog.getByText('Settings saved')).toBeVisible()
  await dialog.getByRole('button', { name: 'Close', exact: true }).click()
  await opener.click()
  await terminalTab.click()
  await expect(dialog.getByLabel('Executable path')).toHaveValue('/fixture/custom shell')
  await expect(args).toHaveValue('["--flag","one argument"]')
  await expect(dialog.getByLabel('Environment overrides (JSON object)')).toHaveValue('{"FIXTURE":"with spaces"}')
})

test('recovers from a missing local shell with the system shell', async ({ page }) => {
  await page.goto('/')
  // The empty state's button; the session list has its own "Local shell" row.
  await page.getByRole('main').getByRole('button', { name: 'Local shell', exact: true }).click()
  const error = page.getByText('The configured shell is unavailable', { exact: true })
  await expect(error).toBeVisible()
  await page.getByRole('button', { name: 'Open system shell', exact: true }).click()
  await expect(error).toBeHidden()
  await expect(page.getByRole('button', { name: 'Open system shell', exact: true })).toBeHidden()
})
