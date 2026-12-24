import { test, expect, type Page } from '@playwright/test'

interface MockShell {
  opened: string[]
  closed: string[]
  writes: { channelId: string; text: string }[]
  acked: number
  output(channelId: string, text: string): Promise<void>
  exit(channelId: string, status: number): Promise<void>
}
declare global {
  interface Window { mockShell: MockShell }
}

test.use({ permissions: ['clipboard-read', 'clipboard-write'] })

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-desktop.ts'\n${await response.text()}`,
    })
  })
  await page.goto('/?shell=ok')
  await expect(page.getByRole('button', { name: 'Open settings' })).toBeVisible()
})

const tab = (page: Page, name: string) => page.getByRole('tab', { name: new RegExp(`^${name}\\b`) })
const opened = (page: Page) => page.evaluate(() => window.mockShell.opened)
const typed = (page: Page, channelId?: string) =>
  page.evaluate((id) => window.mockShell.writes.filter((w) => !id || w.channelId === id).map((w) => w.text).join(''), channelId)

/** Opens a terminal with the keyboard and waits until its shell has focus. */
async function newTab(page: Page, number: number, keys = 'Control+Shift+T') {
  await page.keyboard.press(keys)
  await expect.poll(async () => (await opened(page)).length).toBe(number)
  await expect(page.locator('.terminal-panel.active .xterm-helper-textarea')).toBeFocused()
}

test('opens three local tabs and cycles both ways from the keyboard', async ({ page }) => {
  for (const number of [1, 2, 3]) await newTab(page, number)
  await expect(tab(page, 'Local 3')).toHaveAttribute('aria-selected', 'true')
  const channels = await opened(page)

  await page.keyboard.press('Control+Tab')
  await expect(tab(page, 'Local 1')).toHaveAttribute('aria-selected', 'true')
  await expect(page.locator('.terminal-panel.active .xterm-helper-textarea')).toBeFocused()
  await page.keyboard.type('a')
  await expect.poll(() => typed(page, channels[0])).toBe('a')

  await page.keyboard.press('Control+Shift+Tab')
  await expect(tab(page, 'Local 3')).toHaveAttribute('aria-selected', 'true')
  await page.keyboard.press('Control+Shift+Tab')
  await expect(tab(page, 'Local 2')).toHaveAttribute('aria-selected', 'true')
  await expect(page.locator('.terminal-panel.active .xterm-helper-textarea')).toBeFocused()
  await page.keyboard.type('b')
  await expect.poll(() => typed(page, channels[1])).toBe('b')
  expect(await typed(page)).toBe('ab')

  await page.keyboard.press('Control+Shift+W')
  await expect(tab(page, 'Local 2')).toBeHidden()
  await expect.poll(() => page.evaluate(() => window.mockShell.closed)).toEqual([channels[1]])
  await page.keyboard.press('Control+Shift+Z')
  await expect.poll(async () => (await opened(page)).length).toBe(4)
})

test('gives the next key to the pane a shortcut moved to, without waiting for a frame', async ({ page }) => {
  await newTab(page, 1)
  await page.keyboard.press('Control+Shift+D')
  await expect.poll(async () => (await opened(page)).length).toBe(2)
  const channels = await opened(page)
  await expect(page.locator('.pane[data-focused] .xterm-helper-textarea')).toBeFocused()
  // No frame is drawn from here on, as when the webview is busy with output.
  await page.evaluate(() => {
    window.requestAnimationFrame = () => 0
  })

  await page.keyboard.press('Control+Shift+ArrowLeft')
  await page.keyboard.type('a')
  await page.keyboard.press('Control+Shift+ArrowRight')
  await page.keyboard.type('b')

  await expect.poll(() => typed(page, channels[0])).toBe('a')
  expect(await typed(page, channels[1])).toBe('b')
})

test('focuses the terminal of a clicked tab when motion is reduced', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' })
  await newTab(page, 1)
  await newTab(page, 2)
  const channels = await opened(page)

  await tab(page, 'Local 1').click()

  await expect(page.locator('.pane:not(.hidden) .xterm-helper-textarea')).toBeFocused()
  await page.keyboard.type('a')
  await expect.poll(() => typed(page, channels[0])).toBe('a')
})

test('sends shell editing keys to the shell without closing anything', async ({ page }) => {
  await newTab(page, 1)
  const keys = ['Control+W', 'Control+C', 'Control+D', 'Control+R', 'Control+L', 'Control+S', 'Escape', 'Tab']
  for (const key of keys) await page.keyboard.press(key)
  await page.keyboard.press('Control+Backspace')
  await page.keyboard.press('Control+Delete')
  await expect.poll(() => typed(page)).toBe('\x17\x03\x04\x12\x0c\x13\x1b\t\x17\x1b[3;5~')
  await expect(tab(page, 'Local 1')).toBeVisible()
  expect(await page.evaluate(() => window.mockShell.closed)).toEqual([])
  await expect(page.getByRole('navigation', { name: 'Session list' })).toBeVisible()
})

test('keeps a rebound shortcut after a reload', async ({ page }) => {
  await page.keyboard.press('Control+,')
  const dialog = page.getByRole('dialog', { name: 'Settings' })
  await dialog.getByRole('tab', { name: 'Shortcuts' }).click()
  // The last tab of a build without the plugin preview.
  await expect(dialog.getByRole('tab', { name: 'Connection' })).toBeInViewport({ ratio: 1 })
  await dialog.getByRole('searchbox', { name: 'Search shortcuts' }).fill('new local')
  const row = dialog.locator('[data-command="tab.newLocal"]')
  const record = row.getByRole('button', { name: 'Record shortcut for New local terminal' })

  // Escape cancels the recording and must not close the dialog.
  await record.click()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeVisible()
  await expect(row.locator('kbd')).toHaveText('Ctrl+Shift+T')

  await record.click()
  await page.keyboard.press('Control+Shift+P')
  await expect(row.locator('kbd')).toHaveText('Ctrl+Shift+P')
  await expect(row.getByText('Also used by: Command palette')).toBeVisible()

  // A two-step chord.
  await record.click()
  await page.keyboard.press('Control+Shift+Y')
  await page.keyboard.press('N')
  await expect(row.locator('kbd')).toHaveText('Ctrl+Shift+Y N')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog.getByText('Settings saved')).toBeVisible()

  await page.reload()
  await expect(page.getByRole('button', { name: 'Open settings' })).toBeVisible()
  await page.keyboard.press('Control+Shift+T')
  await page.keyboard.press('Control+Shift+Y')
  await expect(page.getByText('Waiting for the second key')).toBeVisible()
  await page.keyboard.press('N')
  await expect.poll(async () => (await opened(page)).length).toBe(1)
  await expect(tab(page, 'Local 1')).toBeVisible()
  await expect(tab(page, 'Local 2')).toBeHidden()
})

test('asks before a multiline paste and sends nothing when cancelled', async ({ page }) => {
  await newTab(page, 1)
  const [channel] = await opened(page)
  await page.evaluate(() => navigator.clipboard.writeText('echo one\necho two'))

  await page.keyboard.press('Control+Shift+V')
  const dialog = page.getByRole('dialog', { name: 'Send multiple lines?' })
  await expect(dialog.getByText('Destination: Local 1 — Local shell')).toBeVisible()
  await expect(dialog.locator('pre')).toHaveText('echo one\necho two')
  await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused()
  // Shortcuts are inert behind the dialog.
  await page.keyboard.press('Control+Shift+W')
  await page.keyboard.press('Enter')
  await expect(dialog).toBeHidden()
  await expect(tab(page, 'Local 1')).toBeVisible()
  expect(await typed(page)).toBe('')
  await expect(page.locator('.terminal-panel.active .xterm-helper-textarea')).toBeFocused()

  // Native paste (Shift+Insert, middle click) and right click use the same path.
  await page.keyboard.press('Shift+Insert')
  await expect(dialog).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  expect(await typed(page)).toBe('')

  await page.evaluate((id) => window.mockShell.output(id, '\x1b[?2004h$ '), channel)
  await expect.poll(() => page.evaluate(() => window.mockShell.acked)).toBeGreaterThan(0)
  await page.locator('.terminal-panel.active .xterm').click({ button: 'right' })
  await dialog.getByRole('button', { name: 'Send' }).click()
  await expect.poll(() => typed(page)).toBe('\x1b[200~echo one\recho two\x1b[201~')
})

test('reports a denied clipboard instead of failing silently', async ({ page }) => {
  await newTab(page, 1)
  await page.evaluate(() => {
    navigator.clipboard.readText = () => Promise.reject(new DOMException('denied', 'NotAllowedError'))
  })
  await page.keyboard.press('Control+Shift+V')
  await expect(page.getByText('Clipboard access was denied. Nothing was pasted.')).toBeVisible()
  expect(await typed(page)).toBe('')

  const [channel] = await opened(page)
  await page.evaluate(() => {
    navigator.clipboard.writeText = () => Promise.reject(new DOMException('denied', 'NotAllowedError'))
  })
  await page.evaluate((id) => window.mockShell.output(id, 'select me'), channel)
  await expect.poll(() => page.evaluate(() => window.mockShell.acked)).toBeGreaterThan(0)
  await page.keyboard.press('Control+Shift+P')
  await page.getByRole('combobox', { name: 'Search commands' }).fill('select all')
  await page.keyboard.press('Enter')
  await expect(page.getByText('Clipboard access was denied. Nothing was copied.')).toBeVisible()
})

test('previews a multiline snippet and runs it in the focused pane only', async ({ page }) => {
  await newTab(page, 1)
  await newTab(page, 2)
  const channels = await opened(page)
  await page.getByRole('button', { name: 'Snippets', exact: true }).click()
  const snippet = page.getByRole('button', { name: /Two lines/ })
  // The list keeps the line break, and the panel names where it will go.
  expect(await snippet.locator('.snippet-cmd').innerText()).toBe('echo a\necho b')
  await expect(page.getByRole('region', { name: 'Snippets' }).getByRole('status')).toContainText('Local 2')
  await snippet.click()

  const dialog = page.getByRole('dialog', { name: 'Send multiple lines?' })
  await expect(dialog.getByText('Destination: Local 2 — Local shell')).toBeVisible()
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  expect(await typed(page)).toBe('')

  await snippet.click()
  await dialog.getByRole('button', { name: 'Send' }).click()
  await expect.poll(() => typed(page, channels[1])).toBe('echo a\recho b\r')
  expect(await typed(page, channels[0])).toBe('')
})

test('runs commands from the palette and gives focus back', async ({ page }) => {
  await newTab(page, 1)
  const textarea = page.locator('.terminal-panel.active .xterm-helper-textarea')
  await page.keyboard.press('Control+Shift+P')
  const palette = page.getByRole('dialog', { name: 'Command palette' })
  await expect(palette.getByRole('option', { name: 'Close tab Ctrl+Shift+W' })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(palette).toBeHidden()
  await expect(textarea).toBeFocused()

  await page.keyboard.press('Control+Shift+P')
  await palette.getByRole('combobox').fill('new local')
  await page.keyboard.press('Enter')
  await expect(palette).toBeHidden()
  await expect.poll(async () => (await opened(page)).length).toBe(2)
})

test('keeps scrollback after the shell exits and restarts only when asked', async ({ page }) => {
  await newTab(page, 1)
  const [channel] = await opened(page)
  await page.evaluate((id) => window.mockShell.output(id, 'goodbye'), channel)
  await page.evaluate((id) => window.mockShell.exit(id, 3), channel)
  const notice = page.getByRole('status').filter({ hasText: 'Shell exited with status 3' })
  await expect(notice).toBeInViewport({ ratio: 1 })
  await page.keyboard.type('lost')
  expect(await typed(page)).toBe('')
  expect((await opened(page)).length).toBe(1)

  // Tab leaves the dead terminal and reaches the restart button.
  const restart = page.getByRole('button', { name: 'Restart shell' })
  for (let i = 0; i < 8 && !(await restart.evaluate((el) => el === document.activeElement)); i++) {
    await page.keyboard.press('Tab')
  }
  await expect(restart).toBeFocused()
  await page.keyboard.press('Enter')
  await expect.poll(() => opened(page)).toEqual([channel, channel])
  await expect(restart).toBeHidden()
})
