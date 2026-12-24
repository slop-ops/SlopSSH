import { test, expect, type Page } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-tools.ts'\n${await response.text()}`,
    })
  })
})

const toolCalls = (page: Page) =>
  page.evaluate(() => (window as unknown as { __toolCalls: string[] }).__toolCalls.length)

test('issues no remote tool command while the tools view is hidden', async ({ page }) => {
  await page.clock.install()
  await page.goto('/')
  await page.getByRole('button', { name: /Test host/ }).click()
  const terminal = page.getByRole('button', { name: 'Terminal', exact: true })
  const tools = page.getByRole('button', { name: 'Tools', exact: true })
  await expect(tools).toBeVisible()
  await page.clock.runFor(30_000)
  expect(await toolCalls(page)).toBe(0)

  await tools.click()
  await expect(page.getByRole('cell', { name: 'fixture-daemon' })).toBeVisible()
  await page.getByTitle('Auto-refresh interval').selectOption('3')
  const opened = await toolCalls(page)
  await page.clock.runFor(9_000)
  await expect.poll(() => toolCalls(page)).toBeGreaterThan(opened)

  await terminal.click()
  const hidden = await toolCalls(page)
  await page.clock.runFor(60_000)
  expect(await toolCalls(page)).toBe(hidden)

  await tools.click()
  await page.clock.runFor(4_000)
  await expect.poll(() => toolCalls(page)).toBeGreaterThan(hidden)

  // A hidden application window pauses polling too.
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true })
    document.dispatchEvent(new Event('visibilitychange'))
  })
  const minimised = await toolCalls(page)
  await page.clock.runFor(60_000)
  expect(await toolCalls(page)).toBe(minimised)
})
