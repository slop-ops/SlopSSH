import { test, expect, type Page } from '@playwright/test'
import type { WorkspaceStore } from '../../src/lib/workspace/store.svelte'

declare global {
  interface Window {
    workspace: WorkspaceStore
    paneLog: string[]
  }
}

// The harness replaces the app entry point on the dev server only.
test.beforeEach(async ({ page }) => {
  await page.route('**/src/main.ts', (route) =>
    route.fulfill({ contentType: 'text/javascript', body: `import '/tests/e2e/split-harness.ts'` }),
  )
  await page.goto('/')
  await expect(page.locator('.pane')).toHaveCount(1)
})

const spec = { kind: 'local', profileId: null, title: 'more' } as const
const log = (page: Page) => page.evaluate(() => window.paneLog)

test('keeps surviving panes mounted through split, move, zoom and close', async ({ page }) => {
  const first = await page.locator('.pane').getAttribute('data-leaf-id')
  const firstBody = page.getByRole('textbox', { name: `scrollback ${first}` })
  await firstBody.fill('kept output')

  const [second, third] = await page.evaluate((s) => {
    const right = window.workspace.split('right', s)!
    return [right, window.workspace.split('bottom', s)!]
  }, spec)
  await expect(page.locator('.pane')).toHaveCount(3)

  await page.evaluate(([a, b]) => {
    const store = window.workspace
    store.move(a, b, 'bottom')
    store.toggleZoom(a)
    store.toggleZoom(a)
    store.equalize()
    store.moveToTab(a, null)
    store.previousTab()
    store.nextTab()
    store.move(a, b, 'left')
  }, [first!, third])
  await page.evaluate((leafId) => window.workspace.closeLeaf(leafId), second)
  await expect(page.locator('.pane')).toHaveCount(2)

  await expect(firstBody).toHaveValue('kept output')
  // Panes created in one tick mount in id order, so only the set of mounts is fixed.
  const events = await log(page)
  expect(events.slice(0, 3).sort()).toEqual([first, second, third].map((id) => `mount ${id}`).sort())
  expect(events.slice(3)).toEqual([`unmount ${second}`])
})

test('resizes with the keyboard and the pointer without remounting', async ({ page }) => {
  await page.evaluate((s) => window.workspace.split('right', s), spec)
  const divider = page.getByRole('separator', { name: 'Resize panes' })
  await expect(divider).toHaveAttribute('aria-valuenow', '50')
  await divider.focus()
  await page.keyboard.press('ArrowRight')
  await expect(divider).toHaveAttribute('aria-valuenow', '52')
  await page.keyboard.press('Shift+ArrowLeft')
  await expect(divider).toHaveAttribute('aria-valuenow', '42')
  await page.keyboard.press('Home')
  await expect(divider).toHaveAttribute('aria-valuenow', (await divider.getAttribute('aria-valuemin'))!)
  await expect(divider).toBeFocused()

  const box = (await divider.boundingBox())!
  await page.mouse.move(box.x + box.width / 2, box.y + 100)
  await page.mouse.down()
  await page.mouse.move(630, box.y + 100, { steps: 4 })
  await page.mouse.up()
  await expect(divider).toHaveAttribute('aria-valuenow', '70')
  expect((await log(page)).filter((entry) => entry.startsWith('unmount'))).toEqual([])
})

test('labels panes only when split, and closes from the header', async ({ page }) => {
  await expect(page.getByRole('button', { name: /Close pane/ })).toHaveCount(0)
  await page.evaluate(() => window.workspace.split('right', { kind: 'ssh', profileId: 'p', title: 'prod' }))
  await expect(page.getByRole('group', { name: 'prod, Offline' })).toBeVisible()
  await expect(page.getByRole('group', { name: 'Local shell, Connecting…' })).toBeVisible()
  await page.getByRole('button', { name: 'Zoom pane: prod' }).click()
  await expect(page.getByRole('group', { name: 'Local shell, Connecting…' })).toBeHidden()
  await expect(page.getByRole('separator')).toHaveCount(0)
  await page.getByRole('button', { name: 'Restore panes: prod' }).click()
  await page.getByRole('button', { name: 'Close pane: prod' }).click()
  await expect(page.locator('.pane')).toHaveCount(1)
  await expect(page.getByRole('button', { name: /Close pane/ })).toHaveCount(0)
})
