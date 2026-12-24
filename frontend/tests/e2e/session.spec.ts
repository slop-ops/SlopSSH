import AxeBuilder from '@axe-core/playwright'
import { test, expect, type Page } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({ response, body: `import '/tests/e2e/mock-routes.ts'\n${await response.text()}` })
  })
})

const calls = (page: Page, command: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as { mockRoutes: { calls: { command: string; args: Record<string, any> }[] } })
        .mockRoutes.calls.filter((call) => call.command === name)
        .map((call) => call.args),
    command,
  )

async function edit(page: Page) {
  await page.goto('/')
  await page.getByRole('button', { name: /Test host/ }).first().click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Edit…' }).click()
  return page.getByRole('dialog', { name: 'Edit session' })
}

test('edits jump hosts and keeps what the form does not show', async ({ page }) => {
  const dialog = await edit(page)
  // Nothing secret is shown, and the folder is where the host is now.
  await expect(dialog.getByLabel('Password', { exact: true }).first()).toHaveValue('')
  await expect(dialog.getByLabel('Folder')).toHaveValue('prod')
  const first = dialog.getByRole('group', { name: 'Jump host 1' })
  await expect(first.getByLabel('Host', { exact: true })).toHaveValue('bastion.invalid')
  expect((await new AxeBuilder({ page }).include('[role="dialog"]').analyze()).violations).toEqual([])

  await dialog.getByRole('button', { name: 'Move jump host 1 down' }).click()
  await expect(dialog.getByRole('button', { name: 'Move jump host 2 up' })).toBeFocused()
  const moved = dialog.getByRole('group', { name: 'Jump host 2' })
  await moved.getByLabel('Password', { exact: true }).fill('jump secret')
  await dialog.getByRole('button', { name: 'Remove jump host 1' }).click()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()

  const [{ session }] = await calls(page, 'update_session')
  expect(session).toMatchObject({ id: 'test-host', folder_id: 'prod', start_directory: '/srv' })
  expect(session.jump_hosts.map((jump: string) => JSON.parse(jump).host)).toEqual(['bastion.invalid'])
  expect(JSON.stringify(session)).not.toContain('secret')
  // Blank keeps the saved session password; only the typed one is written.
  expect(await calls(page, 'credential_save')).toEqual([{ sessionId: 'jump-a', field: 'password', value: 'jump secret' }])
})

test('says that a new address drops the saved password, and can remove it outright', async ({ page }) => {
  const dialog = await edit(page)
  const host = dialog.getByLabel('Host', { exact: true }).first()
  await expect(dialog.getByRole('checkbox', { name: 'Remove the saved password' }).first()).toBeVisible()
  await host.fill('elsewhere.invalid')
  await expect(dialog.getByText('The saved password was entered for deploy@target.invalid:2222.', { exact: false })).toBeVisible()
  await host.fill('target.invalid')
  await expect(dialog.getByText('The saved password was entered for', { exact: false })).toHaveCount(0)

  await dialog.getByRole('checkbox', { name: 'Remove the saved password' }).first().check()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  expect(await calls(page, 'credential_save')).toEqual([{ sessionId: 'test-host', field: 'password', value: '' }])
})

test('refuses a proxy together with jump hosts in the form', async ({ page }) => {
  const dialog = await edit(page)
  await dialog.getByLabel('Proxy type').selectOption('socks5')
  await expect(dialog.getByRole('alert')).toContainText('A proxy cannot be combined with jump hosts.')
  await expect(dialog.getByRole('button', { name: 'Save' })).toBeDisabled()
  await dialog.getByRole('button', { name: 'Remove jump host 2' }).click()
  await dialog.getByRole('button', { name: 'Remove jump host 1' }).click()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByRole('alert')).toHaveText("Enter the proxy's host and port.")
  expect(await calls(page, 'update_session')).toEqual([])

  await dialog.getByLabel('Proxy host').fill('proxy.invalid')
  await dialog.getByLabel('Proxy port').fill('1080')
  await dialog.getByLabel('Proxy user (optional)').fill('relay')
  await dialog.getByLabel('Proxy password', { exact: true }).fill('relay secret')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  const [{ session }] = await calls(page, 'update_session')
  expect(session).toMatchObject({ proxy_type: 'socks5', proxy_host: 'proxy.invalid', proxy_port: 1080, proxy_user: 'relay', jump_hosts: [] })
  expect(JSON.stringify(session)).not.toContain('secret')
  expect(await calls(page, 'credential_save')).toEqual([{ sessionId: 'test-host', field: 'proxy_password', value: 'relay secret' }])
})

test('limits a new session to eight jump hosts and Escape discards it', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: 'Add session', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'New Session' })
  const add = dialog.getByRole('button', { name: 'Add jump host' })
  for (let count = 0; count < 8; count++) await add.click()
  await expect(add).toBeDisabled()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  expect(await calls(page, 'create_session')).toEqual([])
})

test('asks for a proxy password that is not saved', async ({ page }) => {
  await page.goto('/?connect=proxy')
  await page.getByRole('button', { name: /Test host/ }).first().click()
  const dialog = page.getByRole('dialog', { name: 'Proxy password required' })
  await expect(dialog).toContainText('relay@proxy.invalid · port 1080 · proxy server')
  await dialog.getByLabel('Password', { exact: true }).fill('secret')
  await dialog.getByRole('checkbox', { name: 'Save password' }).check()
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(dialog).toBeHidden()
  expect(await calls(page, 'answer_auth_challenge')).toEqual([{ id: 'proxy', answers: ['secret'], save: true }])
})

test('says which backup replaced a damaged file, until dismissed', async ({ page }) => {
  await page.goto('/?damaged')
  const notice = page.getByRole('status').filter({ hasText: 'sessions.json was damaged' })
  await expect(notice).toContainText('/cfg/sessions.json.bak.1')
  await expect(notice).toContainText('/cfg/sessions.json.damaged-1')
  await notice.getByRole('button', { name: 'Dismiss' }).click()
  await expect(notice).toHaveCount(0)
})
