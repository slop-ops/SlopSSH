import { test, expect, type Page } from '@playwright/test'

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    window.__filesFixture = { enqueued: [], removed: [] }
  })
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-desktop.ts'\n${await response.text()}`,
    })
  })
})

async function openFiles(page: Page) {
  await page.goto('/')
  await page.getByRole('button', { name: /Test host/ }).click()
  await page.getByRole('button', { name: 'Files', exact: true }).click()
  const remote = page.getByRole('region', { name: 'Remote server (SFTP)' })
  const local = page.getByRole('region', { name: 'Local filesystem' })
  await expect(remote.getByRole('row', { name: /report\.txt/ })).toBeVisible()
  await expect(local.getByRole('row', { name: /report\.txt/ })).toBeVisible()
  return { remote, local }
}

const enqueued = (page: Page) => page.evaluate(() => window.__filesFixture!.enqueued)

test('asks before overwriting and transfers nothing when dismissed', async ({ page }) => {
  const { local } = await openFiles(page)
  await local.getByRole('row', { name: /report\.txt/ }).click()
  const upload = page.getByRole('button', { name: 'Upload', exact: true })
  await upload.click()

  const dialog = page.getByRole('dialog', { name: 'Destination already exists' })
  await expect(dialog.getByText('report.txt already exists at the destination.')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Keep both' })).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  expect(await enqueued(page)).toEqual([])

  await upload.click()
  await dialog.getByRole('button', { name: 'Overwrite' }).click()
  await expect(page.getByRole('region', { name: 'Transfers' }).getByText('Done', { exact: true })).toBeVisible()
  await expect(page.getByText('0 active · 1 done · 0 failed · 0 cancelled')).toBeVisible()
  expect(await enqueued(page)).toMatchObject([
    {
      direction: 'upload',
      sourcePath: '/home/me/report.txt',
      destDir: '/srv/remote',
      name: 'report.txt',
      policy: 'overwrite',
      expected: { size: 12, modified_ms: 1000 },
    },
  ])
})

test('selects files by keyboard and confirms a delete with count and location', async ({ page }) => {
  const { remote } = await openFiles(page)
  await remote.getByRole('row', { name: /report\.txt/ }).click()
  await page.keyboard.press('Shift+ArrowDown')
  await page.keyboard.press('Delete')
  const dialog = page.getByRole('dialog', { name: 'Delete permanently' })
  await expect(dialog.getByText('Delete 2 item(s) from the server: /srv/remote?')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused()
  await dialog.getByRole('button', { name: 'Delete' }).click()
  await expect
    .poll(() => page.evaluate(() => window.__filesFixture!.removed))
    .toEqual(['/srv/remote/report.txt', '/srv/remote/second.txt'])
})

test('keeps unsaved editor changes through a conflict and asks before closing', async ({ page }) => {
  const { remote } = await openFiles(page)
  await remote.getByRole('row', { name: /report\.txt/ }).press('Enter')
  const editor = page.getByRole('region', { name: 'Editor: report.txt' })
  const text = editor.getByRole('textbox', { name: 'File contents' })
  await text.fill('my changes\n')
  await text.press('Control+s')
  await expect(editor.getByText('The file changed on the server since it was opened.')).toBeVisible()
  await expect(editor.getByRole('button', { name: 'Save as copy' })).toBeVisible()

  await editor.getByRole('button', { name: 'Close' }).click()
  const discard = page.getByRole('dialog', { name: 'Discard unsaved changes?' })
  await discard.getByRole('button', { name: 'Keep editing' }).click()
  await expect(text).toHaveValue('my changes\n')
})

test('offers a snapshot only for a download whose source changed', async ({ page }) => {
  await page.addInitScript(() => {
    const failed = (id: string, direction: string, kind: string) => ({
      id,
      direction,
      session_id: 'test-host',
      dest_path: `/home/me/${id}.log`,
      status: 'Failed',
      error: 'changed while it was being copied',
      error_kind: kind,
      bytes_transferred: 0,
      total_bytes: 10,
      speed_bps: 0,
      seq: 1,
    })
    window.__filesFixture!.transfers = [
      failed('app', 'Download', 'sourceChanged'),
      failed('other', 'Upload', 'sourceChanged'),
      failed('gone', 'Download', 'lost'),
    ]
  })
  await openFiles(page)
  const snapshot = page.getByRole('button', { name: 'Download a snapshot anyway' })
  await expect(snapshot).toHaveCount(1)
  await snapshot.click()
  await expect.poll(() => page.evaluate(() => window.__filesFixture!.snapshots)).toEqual(['app'])
})
