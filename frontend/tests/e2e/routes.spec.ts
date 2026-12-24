import AxeBuilder from '@axe-core/playwright'
import { test, expect, type Page } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-routes.ts'\n${await response.text()}`,
    })
  })
})

const calls = (page: Page, command: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as { mockRoutes: { calls: { command: string; args: Record<string, unknown> }[] } })
        .mockRoutes.calls.filter((call) => call.command === name)
        .map((call) => call.args),
    command,
  )

const axe = async (page: Page, selector: string) =>
  (await new AxeBuilder({ page }).include(selector).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).analyze())
    .violations

test('answers several rounds of challenges with echo as each prompt asks', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: /Test host/ }).first().click()

  let dialog = page.getByRole('dialog', { name: 'Additional sign-in step' })
  await expect(dialog.getByText('deploy@target.invalid')).toBeVisible()
  await expect(dialog).toContainText('port 2222 · jump host 1')
  // Server text is shown as text, never as markup.
  await expect(dialog.getByText('Use your <b>token</b>')).toBeVisible()
  const serial = dialog.getByLabel('Token serial:')
  const pin = dialog.getByLabel('PIN:')
  await expect(serial).toHaveAttribute('type', 'text')
  await expect(pin).toHaveAttribute('type', 'password')
  await expect(serial).toBeFocused()
  await expect(dialog.getByRole('checkbox')).toHaveCount(0)
  expect(await axe(page, 'dialog')).toEqual([])
  await serial.fill('SN-1')
  await pin.fill('0000')
  await page.keyboard.press('Enter')

  await expect(dialog.getByText(/destination server/)).toBeVisible()
  const code = dialog.getByLabel('One-time code:')
  await expect(code).toHaveValue('')
  await expect(code).toHaveAttribute('autocomplete', 'off')
  await expect(dialog.getByRole('checkbox')).toHaveCount(0)
  await code.fill('123456')
  await dialog.getByRole('button', { name: 'Continue' }).click()

  dialog = page.getByRole('dialog', { name: 'Password required' })
  await expect(dialog.getByRole('alert')).toHaveText('The server rejected that password. Try again.')
  await dialog.getByLabel('Password', { exact: true }).fill('secret')
  await dialog.getByRole('checkbox', { name: 'Save password' }).check()
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(dialog).toBeHidden()

  expect(await calls(page, 'answer_auth_challenge')).toEqual([
    { id: 'first', answers: ['SN-1', '0000'], save: false },
    { id: 'second', answers: ['123456'], save: false },
    { id: 'third', answers: ['secret'], save: true },
  ])
})

test('Escape cancels a challenge without sending what was typed', async ({ page }) => {
  await page.goto('/')
  const connect = page.getByRole('button', { name: /Test host/ }).first()
  await connect.click()
  const dialog = page.getByRole('dialog', { name: 'Additional sign-in step' })
  await dialog.getByLabel('PIN:').fill('typed but not sent')
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  // Focus goes back to where the connection was asked for, not to the page.
  await expect(connect).toBeFocused()
  await expect(page.getByText('Sign-in to deploy@target.invalid:2222 was cancelled')).toBeVisible()
  expect(await calls(page, 'answer_auth_challenge')).toEqual([{ id: 'first', answers: null, save: false }])
})

test('a connection that hangs can be cancelled', async ({ page }) => {
  await page.goto('/?connect=hang')
  await page.getByRole('button', { name: /Test host/ }).first().click()
  // The pane and the status bar already offer Cancel, so nothing floats over them.
  await expect(page.locator('.terminal-panel.active').getByRole('button', { name: 'Cancel' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Cancel connection' })).toHaveCount(0)

  // With a local shell in front the attempt has no visible pane.
  await page.getByRole('button', { name: 'Local shell', exact: true }).click()
  await expect(page.getByText('Connecting to Test host…')).toBeVisible()
  await page.getByRole('button', { name: 'Cancel connection' }).click()
  await expect(page.getByText('SSH connection cancelled')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Cancel connection' })).toHaveCount(0)
  expect(await calls(page, 'ssh_cancel_connect')).toEqual([{ sessionId: 'test-host' }])
})

test('previews an import and saves only what was picked', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: 'Import and export' }).click()
  const dialog = page.getByRole('dialog', { name: 'Import and export' })

  await dialog.getByLabel('File path', { exact: true }).fill('/missing')
  await dialog.getByRole('button', { name: 'Preview' }).click()
  await expect(dialog.getByRole('alert')).toContainText('Cannot read /missing')

  await dialog.getByLabel('File path', { exact: true }).fill('')
  await dialog.getByRole('button', { name: 'Preview' }).click()
  await expect(dialog.getByText('Through ops@bastion.invalid:22')).toBeVisible()
  await expect(dialog.getByRole('checkbox', { name: 'Import web' })).toBeChecked()
  // Duplicates and hosts that would not work start unselected.
  await expect(dialog.getByRole('checkbox', { name: 'Import Test host' })).not.toBeChecked()
  await expect(dialog.getByRole('checkbox', { name: 'Import piped' })).not.toBeChecked()
  await expect(dialog.getByRole('textbox', { name: 'Name for Test host' })).toHaveValue('Test host (2)')
  await expect(dialog.getByText('ProxyCommand is never run; this session would connect directly')).toBeVisible()
  await dialog.getByText('Not imported (1)').first().click()
  await expect(dialog.getByText('ForwardAgent yes')).toBeVisible()
  expect(await axe(page, 'dialog')).toEqual([])
  expect(await calls(page, 'import_apply')).toEqual([])

  await dialog.getByRole('checkbox', { name: 'Import Test host' }).check()
  await dialog.getByRole('button', { name: 'Import 2 session(s)' }).click()
  await expect(dialog.getByText('Imported 2 session(s).')).toBeVisible()
  expect(await calls(page, 'import_apply')).toEqual([
    {
      source: 'ssh_config',
      path: null,
      digest: 'digest-1',
      choices: [{ key: 'web', name: 'web' }, { key: 'Test host', name: 'Test host (2)' }],
    },
  ])

  await dialog.getByLabel('New file path').fill('~/backup.json')
  await dialog.getByRole('button', { name: 'Export' }).click()
  await expect(dialog.getByText('Exported 1 session(s).')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
})

test('forwards listen on loopback unless exposure is confirmed, and survive a remount', async ({ page }) => {
  await page.goto('/?connect=ok')
  await page.getByRole('button', { name: /Test host/ }).first().click()
  await page.getByRole('button', { name: 'Tools', exact: true }).click()
  await page.getByRole('tab', { name: 'Forwarding' }).click()

  const address = page.getByLabel('Listen address')
  await expect(address).toHaveValue('127.0.0.1')
  await page.getByLabel('Listen port (0 picks a free one)').fill('0')
  await page.getByRole('button', { name: 'Start forwarding' }).click()
  await expect(page.getByText('Enter the listen address and the target host.')).toBeVisible()
  await page.getByLabel('Target host').fill('db.internal')
  await page.getByRole('button', { name: 'Start forwarding' }).click()
  await expect(page.getByText('Listening on 127.0.0.1:40123')).toBeVisible()

  await address.fill('0.0.0.0')
  await page.getByRole('button', { name: 'Start forwarding' }).click()
  const confirm = page.getByRole('dialog', { name: 'Allow other machines to connect?' })
  await confirm.getByRole('button', { name: 'Cancel' }).click()
  expect(await calls(page, 'port_forward_start')).toHaveLength(1)
  await page.getByRole('button', { name: 'Start forwarding' }).click()
  await confirm.getByRole('button', { name: 'Allow and start' }).click()
  await expect(page.getByRole('listitem').filter({ hasText: '0.0.0.0:40123' })).toBeVisible()
  expect((await calls(page, 'port_forward_start')).map((call) => call.allowRemoteAccess)).toEqual([false, true])

  // Leaving the panel and coming back reads the list again.
  await page.getByRole('tab', { name: 'Processes' }).click()
  await page.getByRole('tab', { name: 'Forwarding' }).click()
  await expect(page.getByText('-L 127.0.0.1:40123 → db.internal:80')).toBeVisible()
  expect(await axe(page, '.port-forward-panel')).toEqual([])
  await page.getByRole('button', { name: 'Stop 127.0.0.1:40123' }).click()
  await expect(page.getByText('-L 127.0.0.1:40123 → db.internal:80')).toBeHidden()
})
