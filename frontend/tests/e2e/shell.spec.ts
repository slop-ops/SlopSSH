import AxeBuilder from '@axe-core/playwright'
import { test, expect, type Page } from '@playwright/test'

interface Mocks {
  mockHosts: {
    connects: string[]
    disconnects: string[]
    opened: { host: string; channelId: string }[]
    drop(host: string): Promise<void>
  }
  mockShell: {
    opened: string[]
    closed: string[]
    writes: { channelId: string; text: string }[]
    quitAnswers: boolean[]
    quits: number
    output(channelId: string, text: string): Promise<void>
    exit(channelId: string, status: number): Promise<void>
    requestQuit(): Promise<void>
  }
}

test.use({ permissions: ['clipboard-read', 'clipboard-write'] })

async function start(page: Page, query = '?shell=ok') {
  await page.addInitScript(() => {
    window.__filesFixture = { enqueued: [], removed: [] }
  })
  await page.route('**/src/main.ts', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      response,
      body: `import '/tests/e2e/mock-hosts.ts'\n${await response.text()}`,
    })
  })
  await page.goto(`/${query}`)
  await expect(page.getByRole('heading', { name: /^Saved Hosts/ }).or(page.getByRole('heading', { name: 'No open terminals' })).first()).toBeVisible()
}

const hosts = <T>(page: Page, pick: (mocks: Mocks) => T) =>
  page.evaluate(`(${pick.toString()})(window)`) as Promise<Awaited<T>>
const connects = (page: Page) => hosts(page, (w) => w.mockHosts.connects)
const writes = (page: Page) => hosts(page, (w) => w.mockShell.writes.map((item) => `${item.channelId}:${item.text}`))
const panes = (page: Page) => page.locator('.pane:not(.hidden)')
const focusedPane = (page: Page) => page.locator('.pane[data-focused]')
const rail = (page: Page) => page.getByRole('navigation', { name: 'Session list' })
const view = (page: Page, name: 'Terminal' | 'Files' | 'Tools') =>
  page.getByRole('group', { name: 'View' }).getByRole('button', { name, exact: true })
const announcer = (page: Page) => page.getByTestId('announcer')

/** The row of the session rail for a saved host. */
const hostRow = (page: Page, name: string) =>
  rail(page).locator('.row').filter({ has: page.getByText(name, { exact: true }) })

async function hostAction(page: Page, host: string, action: string) {
  await hostRow(page, host).getByRole('button', { name: 'Host actions' }).click()
  await page.getByRole('menuitem', { name: action, exact: true }).click()
}

/** Waits for the focused pane's shell to have the keyboard. */
async function ready(page: Page) {
  await expect(page.locator('.terminal-panel.active .xterm-helper-textarea')).toBeFocused()
}

/** Alpha | Beta over a local shell, with Alpha split downwards: four panes. */
async function fourPanes(page: Page) {
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await hostAction(page, 'Beta', 'Split right')
  await ready(page)
  await rail(page).getByRole('button', { name: 'Local shell actions' }).click()
  await page.getByRole('menuitem', { name: /^Split down/ }).click()
  await ready(page)
  await page.keyboard.press('Control+Shift+ArrowLeft')
  await ready(page)
  await page.keyboard.press('Control+Shift+S')
  await expect(panes(page)).toHaveCount(4)
  await ready(page)
}

/** Types into the focused pane and returns the channel that received it. */
async function channelOfFocus(page: Page, marker: string) {
  await page.keyboard.type(marker)
  await expect.poll(async () => (await writes(page)).some((item) => item.endsWith(`:${marker}`))).toBe(true)
  return (await writes(page)).find((item) => item.endsWith(`:${marker}`))!.split(':')[0]
}

test('drives four panes on two servers and a local shell from the keyboard', async ({ page }) => {
  await start(page)
  await fourPanes(page)
  expect(await connects(page)).toEqual(['alpha', 'beta'])
  expect((await hosts(page, (w) => w.mockHosts.opened)).map((item) => item.host)).toEqual(['alpha', 'beta', 'alpha'])
  expect(await hosts(page, (w) => w.mockShell.opened)).toHaveLength(1)

  // Focus: each pane receives only what is typed while it has focus.
  const lower = await channelOfFocus(page, 'a')
  await page.keyboard.press('Control+Shift+ArrowUp')
  await ready(page)
  const upper = await channelOfFocus(page, 'b')
  await page.keyboard.press('Control+Shift+ArrowRight')
  await ready(page)
  const right = await channelOfFocus(page, 'c')
  expect(new Set([lower, upper, right]).size).toBe(3)

  const widths = page.getByRole('separator', { name: 'Resize panes' })
  const ratios = () => widths.evaluateAll((list) => list.map((item) => item.getAttribute('aria-valuenow')))
  const before = await ratios()
  await page.keyboard.press('Alt+Shift+ArrowLeft')
  await expect.poll(ratios).not.toEqual(before)

  // Moving keeps the same terminal: no shell is opened or closed.
  const box = await focusedPane(page).boundingBox()
  await page.keyboard.press('Control+Alt+Shift+ArrowLeft')
  await expect.poll(async () => (await focusedPane(page).boundingBox())?.x).toBeLessThan(box!.x)
  await ready(page)
  expect(await channelOfFocus(page, 'd')).toBe(right)

  await page.keyboard.press('Control+Shift+Enter')
  await expect(panes(page)).toHaveCount(1)
  await ready(page)
  await page.keyboard.press('Control+Shift+Enter')
  await expect(panes(page)).toHaveCount(4)

  // Restart after a shell exits: same channel, same connection.
  await page.evaluate((id) => (window as unknown as Mocks).mockShell.exit(id, 2), right)
  await page.getByRole('button', { name: /^(Restart|Reopen) shell$/ }).click()
  await expect.poll(async () => (await hosts(page, (w) => w.mockHosts.opened)).filter((item) => item.channelId === right).length).toBe(2)
  expect(await connects(page)).toEqual(['alpha', 'beta'])

  await ready(page)
  await page.keyboard.press('Control+Shift+X')
  await expect(panes(page)).toHaveCount(3)
  await expect.poll(() => hosts(page, (w) => w.mockShell.closed)).toEqual([right])
  expect(await hosts(page, (w) => w.mockHosts.disconnects)).toEqual([])
})

test('loses one server without touching the others and restores it with one click', async ({ page }) => {
  await start(page)
  await fourPanes(page)
  const lower = await channelOfFocus(page, 'a')
  await page.evaluate((id) => (window as unknown as Mocks).mockShell.output(id, 'keep-this-line'), lower)
  // Marks this pane's terminal, to prove it is not replaced.
  await focusedPane(page).locator('.xterm').evaluate((element) => element.setAttribute('data-kept', ''))

  await page.evaluate(() => (window as unknown as Mocks).mockHosts.drop('alpha'))
  await expect(announcer(page)).toHaveText('Connection to Alpha lost')
  const lost = page.getByRole('status').filter({ hasText: 'The connection to Alpha was lost' })
  await expect(lost).toHaveCount(2)
  await expect(page.locator('.pane[aria-label$="Connection lost"]')).toHaveCount(2)
  await expect(page.locator('.pane[aria-label$="Connected"]')).toHaveCount(2)

  // The others still take input.
  await page.getByRole('group', { name: /beta\.invalid/ }).locator('.xterm').click()
  await ready(page)
  await channelOfFocus(page, 'e')

  await lost.first().getByRole('button', { name: 'Reconnect' }).click()
  await expect(lost).toHaveCount(0)
  await expect(page.locator('.pane[aria-label$="Connected"]')).toHaveCount(4)
  expect(await connects(page)).toEqual(['alpha', 'beta', 'alpha'])
  // Nothing typed earlier is sent again.
  expect((await writes(page)).filter((item) => item.endsWith(':a'))).toHaveLength(1)

  // Same terminal, scrollback included.
  await page.locator('.xterm[data-kept]').click()
  await ready(page)
  await page.keyboard.press('Control+Shift+P')
  await page.getByRole('combobox', { name: 'Search commands' }).fill('select all')
  await page.keyboard.press('Enter')
  await page.keyboard.press('Control+Shift+C')
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain('keep-this-line')
})

test('leaves the keyboard where it is while the shells of another host come back', async ({ page }) => {
  await start(page)
  await fourPanes(page)
  await page.evaluate(() => {
    const { mockHosts } = window as unknown as { mockHosts: { openDelay: number } }
    mockHosts.openDelay = 400
  })
  const beta = page.locator('.pane[aria-label*="beta.invalid"]')
  const reconnect = async () => {
    await page.evaluate(() => (window as unknown as Mocks).mockHosts.drop('alpha'))
    await page.getByRole('status').filter({ hasText: 'The connection to Alpha was lost' }).first()
      .getByRole('button', { name: 'Reconnect' }).click()
  }
  const returned = (count: number) => expect
    .poll(async () => (await hosts(page, (w) => w.mockHosts.opened)).filter((item) => item.host === 'alpha').length)
    .toBe(count)

  // Working in another server's pane.
  await reconnect()
  await beta.locator('.xterm').click()
  await returned(4)
  await expect(page.locator('.pane[aria-label$="Connected"]')).toHaveCount(4)
  await expect(beta).toHaveAttribute('data-focused')
  const channel = await channelOfFocus(page, 'z')
  expect((await hosts(page, (w) => w.mockHosts.opened)).find((item) => item.channelId === channel)?.host).toBe('beta')

  // Typing in a field, with a pane of the returning host active.
  await reconnect()
  const search = page.getByPlaceholder('Search hosts...')
  await search.click()
  await returned(6)
  await expect(page.locator('.pane[aria-label$="Connected"]')).toHaveCount(4)
  await expect(search).toBeFocused()

  // Waiting for it: the pane that was asked for gets the keyboard.
  await reconnect()
  await returned(8)
  await ready(page)
})

test('restores remote panes offline after a restart and connects only on request', async ({ page }) => {
  await start(page)
  await fourPanes(page)
  await expect
    .poll(() => page.evaluate(() => (sessionStorage.getItem('mock-workspace') ?? '').match(/"type":"leaf"/g)?.length))
    .toBe(4)
  await page.reload()

  await expect(panes(page)).toHaveCount(4)
  const connect = page.getByRole('main').locator('.placeholder').getByRole('button', { name: 'Connect' })
  await expect(connect).toHaveCount(3)
  await expect.poll(() => hosts(page, (w) => w.mockShell.opened)).toHaveLength(1)
  expect(await connects(page)).toEqual([])
  expect(await writes(page)).toEqual([])

  await connect.first().click()
  await expect(page.locator('.placeholder')).toHaveCount(2)
  expect(await connects(page)).toHaveLength(1)
})

test('asks before disconnecting and keeps the panes', async ({ page }) => {
  await start(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: 'Disconnect' }).click()
  const dialog = page.getByRole('alertdialog', { name: 'Disconnect Alpha?' })
  await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  expect(await hosts(page, (w) => w.mockHosts.disconnects)).toEqual([])

  await page.getByRole('contentinfo').or(page.locator('.statusbar')).getByRole('button', { name: 'Disconnect' }).click()
  await dialog.getByRole('button', { name: 'Disconnect' }).click()
  await expect(page.getByText('The connection to Alpha is closed.')).toBeVisible()
  await expect(page.getByRole('tab', { name: /^Alpha/ })).toBeVisible()
  expect(await hosts(page, (w) => w.mockHosts.disconnects)).toEqual(['alpha'])

  // Closing the last pane leaves a connection up for transfers and forwards.
  await page.locator('.statusbar').getByRole('button', { name: 'Connect' }).click()
  await ready(page)
  await page.keyboard.press('Control+Shift+W')
  await expect(announcer(page)).toContainText('Still connected to Alpha')
  expect(await hosts(page, (w) => w.mockHosts.disconnects)).toEqual(['alpha'])
})

async function dirtyEditor(page: Page) {
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await view(page, 'Files').click()
  await page.getByRole('region', { name: 'Remote server (SFTP)' }).getByRole('row', { name: /report\.txt/ }).press('Enter')
  const text = page.getByRole('textbox', { name: 'File contents' })
  await text.fill('unsaved work\n')
  return text
}

const requestQuit = (page: Page) => page.evaluate(() => (window as unknown as Mocks).mockShell.requestQuit())
const quits = (page: Page) => hosts(page, (w) => w.mockShell.quits)
const quitDialog = (page: Page) => page.getByRole('dialog', { name: 'Quit SlopSSH?' })

test('quits without a question when nothing would be lost', async ({ page }) => {
  await start(page)
  await requestQuit(page)
  await expect.poll(() => quits(page)).toBe(1)
  expect(await hosts(page, (w) => w.mockShell.quitAnswers)).toEqual([false])
  await expect(quitDialog(page)).toBeHidden()
})

test('keeps unsaved files when quitting is declined, and quits when confirmed', async ({ page }) => {
  await start(page)
  const text = await dirtyEditor(page)
  await view(page, 'Terminal').click()

  await requestQuit(page)
  const dialog = quitDialog(page)
  await expect(dialog.getByText('Alpha: /srv/remote/report.txt')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Keep editing' })).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(dialog).toBeHidden()
  await expect(text).toHaveValue('unsaved work\n')
  expect(await quits(page)).toBe(0)
  expect(await hosts(page, (w) => w.mockShell.quitAnswers)).toEqual([true])

  await requestQuit(page)
  await dialog.getByRole('button', { name: 'Quit and discard changes' }).click()
  await expect.poll(() => quits(page)).toBe(1)
})

test('keeps an unsaved file reachable after its tab closes and the host drops', async ({ page }) => {
  await start(page)
  await dirtyEditor(page)
  await view(page, 'Terminal').click()
  await expect(page.getByRole('tab', { name: /unsaved changes/ })).toBeVisible()
  await ready(page)
  await page.keyboard.press('Control+Shift+W')
  await page.evaluate(() => (window as unknown as Mocks).mockHosts.drop('alpha'))

  await rail(page).getByRole('button', { name: 'Unsaved: report.txt' }).click()
  const text = page.getByRole('textbox', { name: 'File contents' })
  await expect(text).toHaveValue('unsaved work\n')
  await page.getByRole('main').getByRole('button', { name: 'Reconnect' }).first().click()
  await expect.poll(() => connects(page)).toEqual(['alpha', 'alpha'])
  await expect(text).toHaveValue('unsaved work\n')
})

test('asks before an unfinished transfer is killed', async ({ page }) => {
  await page.addInitScript(() => {
    window.addEventListener('DOMContentLoaded', () => {
      window.__filesFixture!.transfers = [{
        id: 't1', session_id: 'alpha', direction: 'Upload', dest_path: '/srv/big.iso', status: 'Running',
        bytes_transferred: 1, total_bytes: 10, speed_bps: 1, error: null, seq: 1,
      }]
    })
  })
  await start(page)
  await requestQuit(page)
  await expect(quitDialog(page).getByText('Unfinished transfers that will be interrupted: 1')).toBeVisible()
  await expect(quitDialog(page).getByRole('button', { name: 'Keep SlopSSH open' })).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(quitDialog(page)).toBeHidden()
  expect(await quits(page)).toBe(0)
})

test('opens a terminal in a folder only when asked, with a quoted cd', async ({ page }) => {
  await start(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await view(page, 'Files').click()
  expect(await writes(page)).toEqual([])
  const remote = page.getByRole('region', { name: 'Remote server (SFTP)' })
  await expect(remote.getByRole('row', { name: /report\.txt/ })).toBeVisible()
  await remote.getByRole('button', { name: /Open terminal/i }).click()
  await expect(page.getByRole('tab')).toHaveCount(2)
  await expect.poll(async () => (await writes(page)).map((item) => item.slice(item.indexOf(':') + 1)).join(''))
    .toBe("cd -- '/srv/remote'\r")
})

test('explains Files and Tools for a local pane and keeps hidden tools quiet', async ({ page }) => {
  await start(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await rail(page).getByRole('button', { name: 'Local shell', exact: true }).click()
  await ready(page)
  await view(page, 'Tools').click()
  await expect(page.getByText('Files and tools work on a saved host.')).toBeVisible()
  await page.getByRole('main').getByRole('button', { name: 'Alpha', exact: true }).click()
  await expect(page.getByText('fixture-daemon')).toBeVisible()
  await view(page, 'Terminal').click()
  await expect(page.getByText('fixture-daemon')).toBeHidden()
})

test('takes a search result to the editor and to its folder in Files', async ({ page }) => {
  await start(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await view(page, 'Tools').click()
  await page.getByRole('tab', { name: 'Search', exact: true }).click()
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('report*')
  await page.keyboard.press('Enter')

  await page.getByRole('button', { name: 'Open', exact: true }).click()
  await expect(view(page, 'Files')).toHaveAttribute('aria-pressed', 'true')
  const editor = page.getByRole('region', { name: 'Editor: report.txt' })
  await expect(editor.getByText('/var/log/app/report.txt')).toBeVisible()
  await editor.getByRole('button', { name: 'Close' }).click()

  await view(page, 'Tools').click()
  await page.getByRole('button', { name: 'Show in files' }).click()
  const remote = page.getByRole('region', { name: 'Remote server (SFTP)' })
  await expect(remote.getByRole('button', { name: 'log', exact: true })).toBeVisible()
  await expect(remote.getByRole('button', { name: 'app', exact: true })).toBeVisible()
})

test('closes the narrow sidebar when the showing host is chosen again', async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 400 })
  await start(page)
  await page.getByRole('button', { name: 'Show sidebar' }).click()
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await page.getByRole('button', { name: 'Show sidebar' }).click()
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await expect(rail(page)).toBeHidden()
  await expect(page.getByRole('tab')).toHaveCount(1)
})

test('cancels a pending connection from the pane without calling it an error', async ({ page }) => {
  await start(page)
  await page.evaluate(() => {
    ;(window as unknown as { mockHosts: { hold: boolean } }).mockHosts.hold = true
  })
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  const panel = page.locator('.terminal-panel.active')
  // While connecting there is nothing to disconnect, only something to cancel.
  await expect(hostRow(page, 'Alpha').getByRole('button', { name: 'Cancel' })).toBeVisible()
  await expect(hostRow(page, 'Alpha').getByRole('button', { name: 'Disconnect' })).toHaveCount(0)
  await panel.getByRole('button', { name: 'Cancel' }).click()

  await expect(panel.getByRole('button', { name: 'Connect' })).toBeVisible()
  await expect(panel.getByRole('alert')).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Cancel connection' })).toHaveCount(0)
  expect(await page.evaluate(() => {
    const { cancels, disconnects } = (window as unknown as { mockHosts: { cancels: string[]; disconnects: string[] } }).mockHosts
    return { cancels, disconnects }
  })).toEqual({ cancels: ['alpha'], disconnects: [] })
})

test('asks before disconnecting a host whose forwards are in use, not merely ended', async ({ page }) => {
  await start(page)
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  await ready(page)
  await page.keyboard.press('Control+Shift+X')
  await expect(page.getByRole('tab')).toHaveCount(0)
  const forwards = (state: 'active' | 'ended') =>
    page.evaluate((value) => {
      ;(window as unknown as { mockHosts: { forwards: unknown[] } }).mockHosts.forwards = [{ session_id: 'alpha', state: value }]
    }, state)
  const disconnect = hostRow(page, 'Alpha').getByRole('button', { name: 'Disconnect' })

  await forwards('active')
  await disconnect.click()
  const dialog = page.getByRole('alertdialog', { name: 'Disconnect Alpha?' })
  await expect(dialog).toContainText('Port forwards in use: 1')
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(disconnect).toBeVisible()

  await forwards('ended')
  await disconnect.click()
  await expect(disconnect).toBeHidden()
  await expect(dialog).toHaveCount(0)
})

async function violations(page: Page) {
  const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).analyze()
  return result.violations.map((item) => `${item.id}: ${item.nodes.map((node) => node.target.join(' ')).join(', ')}`)
}

for (const theme of ['jetbrains-dark', 'github-light']) {
  test(`has no accessibility violations in the main views (${theme})`, async ({ page }) => {
    await page.addInitScript((id) => localStorage.setItem('slopssh-theme', id), theme)
    await start(page)
    expect(await violations(page), 'empty state').toEqual([])
    await fourPanes(page)
    await page.evaluate(() => (window as unknown as Mocks).mockHosts.drop('beta'))
    await page.getByRole('button', { name: 'Snippets', exact: true }).click()
    expect(await violations(page), 'terminal, lost host and snippets').toEqual([])
    await view(page, 'Files').click()
    await expect(page.getByRole('row', { name: /report\.txt/ }).first()).toBeVisible()
    expect(await violations(page), 'files').toEqual([])
    await view(page, 'Tools').click()
    await expect(page.getByText('fixture-daemon')).toBeVisible()
    expect(await violations(page), 'tools').toEqual([])
    await view(page, 'Terminal').click()
    await page.getByRole('button', { name: 'More actions' }).click()
    expect(await violations(page), 'menu').toEqual([])
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: 'Open settings' }).click()
    await expect(page.getByRole('dialog', { name: 'Settings' })).toBeVisible()
    expect(await violations(page), 'settings').toEqual([])
  })
}

/** Nothing is pushed off the window where it cannot be scrolled to. */
async function fits(page: Page) {
  return page.evaluate(() => {
    const outside = [...document.querySelectorAll<HTMLElement>('.tabstrip button, .statusbar button, .foot button')]
      .filter((element) => {
        const box = element.getBoundingClientRect()
        if (element.closest('[role="tablist"]')) return false
        return box.right > innerWidth + 1 || box.bottom > innerHeight + 1 || box.left < -1 || box.top < -1
      })
      .map((element) => element.getAttribute('aria-label') ?? element.textContent)
    return { outside, overflow: document.documentElement.scrollWidth - innerWidth }
  })
}

test('keeps every control reachable at 640×400', async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 400 })
  await start(page)
  await page.getByRole('main').getByRole('button', { name: 'Connect' }).click()
  await expect(rail(page).getByRole('searchbox')).toBeFocused()
  await hostRow(page, 'Alpha').getByRole('button', { name: /^Alpha/ }).click()
  // Choosing a host closes the overlay.
  await expect(rail(page)).toBeHidden()
  await ready(page)
  await page.keyboard.press('Control+Shift+D')
  await ready(page)
  expect(await fits(page)).toEqual({ outside: [], overflow: 0 })

  await page.getByRole('button', { name: 'Show sidebar' }).click()
  for (const name of ['Add session', 'Open settings']) {
    await expect(page.getByRole('button', { name })).toBeInViewport({ ratio: 1 })
  }
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'More actions' }).click()
  const last = page.getByRole('menuitem', { name: /Check for updates/ })
  await last.scrollIntoViewIfNeeded()
  await expect(last).toBeInViewport({ ratio: 1 })
  await page.keyboard.press('Escape')

  await page.keyboard.press('Control+,')
  const settings = page.getByRole('dialog', { name: 'Settings' })
  const save = settings.getByRole('button', { name: 'Save', exact: true })
  await save.scrollIntoViewIfNeeded()
  await expect(save).toBeInViewport({ ratio: 1 })
})

test('fits long translated text at 1024×768', async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 768 })
  await start(page, '?shell=ok&long')
  expect(await fits(page)).toEqual({ outside: [], overflow: 0 })
  await rail(page).getByRole('button', { name: /^Alpha/ }).first().click()
  await ready(page)
  await page.keyboard.press('Control+Shift+D')
  await ready(page)
  expect(await fits(page)).toEqual({ outside: [], overflow: 0 })
})
