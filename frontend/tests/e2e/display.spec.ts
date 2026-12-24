import { test, expect, type Page } from '@playwright/test'

/** Visible controls that are cut off by the window or squeezed below their text. */
const unreachable = (page: Page) =>
  page.evaluate(() => {
    const scrolls = (element: Element | null): boolean =>
      !!element && (/(auto|scroll)/.test(getComputedStyle(element).overflow) || scrolls(element.parentElement))
    return [...document.querySelectorAll<HTMLElement>('button, input, select, [role="tab"]')]
      .filter((element) => element.checkVisibility({ opacityProperty: true, visibilityProperty: true }))
      .filter((element) => {
        const box = element.getBoundingClientRect()
        if (!box.width || !box.height || scrolls(element.parentElement)) return false
        return box.left < -1 || box.top < -1 || box.right > innerWidth + 1 || box.bottom > innerHeight + 1
      })
      .map((element) => element.getAttribute('aria-label') || element.innerText || element.outerHTML.slice(0, 80))
  })

// Physical size and system scaling; the page sees the size divided by the scale.
for (const [width, height, scale] of [
  [1024, 768, 1],
  [1920, 1080, 1.25],
  [1920, 1080, 1.5],
  [1920, 1080, 2],
  [2560, 1440, 1.75],
  [3840, 2160, 1],
  [3840, 2160, 1.5],
  [3840, 2160, 2],
]) {
  test.describe(`${width}×${height} at ${scale * 100}%`, () => {
    test.use({
      viewport: { width: Math.floor(width / scale), height: Math.floor(height / scale) },
      deviceScaleFactor: scale,
    })

    test('keeps every control reachable and the terminal filling its pane', async ({ page }) => {
      await page.addInitScript(() => {
        window.__filesFixture = { enqueued: [], removed: [] }
      })
      await page.route('**/src/main.ts', async (route) => {
        const response = await route.fetch()
        await route.fulfill({ response, body: `import '/tests/e2e/mock-hosts.ts'\n${await response.text()}` })
      })
      await page.goto('/?shell=ok')
      const host = page.getByRole('button', { name: /^Alpha/ }).first()
      const show = page.getByRole('button', { name: 'Show sidebar' })
      await expect(host.or(show).first()).toBeVisible()
      if (!(await host.isVisible())) await show.click()
      await host.click()
      const screen = page.locator('.terminal-panel.active .xterm-screen')
      await expect(screen).toBeVisible()
      await expect
        .poll(() =>
          screen.evaluate((element) => {
            const pane = element.closest('.terminal-panel')!.getBoundingClientRect()
            const box = element.getBoundingClientRect()
            // Whole cells only, so up to a cell plus the scrollbar stays free.
            return box.right <= pane.right + 1 && pane.right - box.right < 40 && box.bottom <= pane.bottom + 1
          }),
        )
        .toBe(true)
      expect(await unreachable(page)).toEqual([])
      const save = async (name: string) => {
        if (process.env.SLOP_SCREENSHOTS)
          await page.screenshot({ path: `${process.env.SLOP_SCREENSHOTS}/${width}x${height}-${scale * 100}-${name}.png`, scale: 'device' })
      }
      await save('terminal')

      for (const view of ['Files', 'Tools']) {
        await page.getByRole('button', { name: view, exact: true }).click()
        await expect(page.getByRole('button', { name: view, exact: true })).toHaveAttribute('aria-pressed', 'true')
        expect(await unreachable(page)).toEqual([])
        await save(view.toLowerCase())
      }

      const settings = page.getByRole('button', { name: 'Open settings' })
      if (!(await settings.isVisible())) await show.click()
      await settings.click()
      const dialog = page.getByRole('dialog', { name: 'Settings' })
      for (const tab of await dialog.getByRole('tab').all()) {
        await tab.click()
        expect(await unreachable(page)).toEqual([])
      }
      await expect(dialog.getByRole('button', { name: 'Close settings' })).toBeInViewport({ ratio: 1 })
      await save('settings')
    })
  })
}
