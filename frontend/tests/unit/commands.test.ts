import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import en from '../../src/i18n/en.json'
import { dispatch, listCommands, registerCommand, registerCommands } from '$lib/commands/registry'
import { appCommands, type AppHost } from '$lib/commands/app'
import { terminalCommands } from '$lib/commands/terminal'
import { createKeyRouter, type KeyScope } from '$lib/commands/keyboard'
import { MENU_COMMANDS, handleMenuEvent } from '$lib/commands/menu'
import { createClosedTabs, cycleTab, focusedTabId, selectTab, type PaneState } from '$lib/commands/tabs'
import { filterCommands } from '$lib/commands/palette'
import { registerTerminal } from '$lib/terminal/active'
import { applyOverrides, bindingsFor, findCollisions } from '$lib/utils/shortcuts'

let stops: (() => void)[] = []
beforeEach(() => applyOverrides(''))
afterEach(() => {
  stops.splice(0).forEach((stop) => stop())
  applyOverrides('')
})

function fakeHost(overrides: Partial<Record<keyof AppHost, unknown>> = {}) {
  const values: Record<string, unknown> = {
    hasRemoteWorkspace: false, tabCount: 3, workspaceCount: 2, splitMode: 'none',
    focusedPane: 'primary', view: 'terminal', canReopenTab: false,
  }
  const calls: unknown[][] = []
  const spies = new Map<string, unknown>()
  const host = new Proxy({}, {
    get: (_, name: string) => {
      if (!spies.has(name)) {
        spies.set(name, (...args: unknown[]) => {
          if (name in overrides) return overrides[name as keyof AppHost]
          if (name in values) return values[name]
          calls.push([name, ...args])
        })
      }
      return spies.get(name)
    },
  }) as AppHost
  return { host, calls }
}

function registerAll(host: AppHost, terminal = true) {
  stops.push(registerCommands([...appCommands(host), ...terminalCommands()]))
  const handle = {
    channelId: 'c', isActive: () => true, copy: vi.fn(), paste: vi.fn(), selectAll: vi.fn(),
    search: vi.fn(), clear: vi.fn(), zoom: vi.fn(), sendSnippet: vi.fn(),
  }
  if (terminal) stops.push(registerTerminal(handle))
  return handle
}

const inTerminal: KeyScope = { modal: false, textField: false, inTerminal: true, context: 'terminal' }

function press(router: ReturnType<typeof createKeyRouter>, combo: string, scope = inTerminal, repeat = false) {
  const parts = combo.split('+')
  const name = parts.pop()!
  const shift = parts.includes('Shift')
  const letter = /^[A-Z]$/.test(name)
  const event = {
    key: letter ? (shift ? name : name.toLowerCase()) : name,
    code: letter ? `Key${name}` : /^\d$/.test(name) ? `Digit${name}` : name,
    ctrlKey: parts.includes('Ctrl'),
    altKey: parts.includes('Alt'),
    shiftKey: shift,
    metaKey: parts.includes('Meta'),
    repeat,
    preventDefault: vi.fn(),
    stopPropagation: vi.fn(),
  }
  const claimed = router.handle(event, scope)
  return { claimed, event }
}

describe('default bindings', () => {
  it('leave shell editing and control keys to the shell', () => {
    const { host, calls } = fakeHost({ hasRemoteWorkspace: true, splitMode: 'vertical' })
    const terminal = registerAll(host)
    const router = createKeyRouter()
    for (const letter of 'ABCDEFGHIJKLMNOPQRSTUVWXYZ') {
      const { claimed, event } = press(router, `Ctrl+${letter}`)
      expect(claimed, `Ctrl+${letter}`).toBe(false)
      expect(event.preventDefault).not.toHaveBeenCalled()
    }
    for (const combo of ['Escape', 'Tab', 'Shift+Tab', 'ArrowUp', 'Ctrl+ArrowLeft', 'Alt+B', 'Alt+F', 'Ctrl+Backspace']) {
      expect(press(router, combo).claimed, combo).toBe(false)
    }
    expect(calls).toEqual([])
    expect(terminal.copy).not.toHaveBeenCalled()
  })

  it('use explicit keys for copy, paste, close and new tab', () => {
    const { host, calls } = fakeHost()
    const terminal = registerAll(host)
    const router = createKeyRouter()
    for (const combo of ['Ctrl+Shift+C', 'Ctrl+Shift+V', 'Ctrl+Shift+W', 'Ctrl+Shift+T']) {
      expect(press(router, combo).claimed, combo).toBe(true)
    }
    expect(terminal.copy).toHaveBeenCalledTimes(1)
    expect(terminal.paste).toHaveBeenCalledTimes(1)
    expect(calls).toEqual([['closeActiveTab'], ['newLocalTab']])
  })

  it('open the new tab on the current host when there is one', () => {
    const { host, calls } = fakeHost({ hasRemoteWorkspace: true })
    registerAll(host)
    press(createKeyRouter(), 'Ctrl+Shift+T')
    expect(calls).toEqual([['newSshTab']])
  })

  it('cycle tabs both ways only when there is somewhere to go', () => {
    const { host, calls } = fakeHost()
    registerAll(host)
    const router = createKeyRouter()
    press(router, 'Ctrl+Tab')
    press(router, 'Ctrl+Shift+Tab')
    expect(calls).toEqual([['cycleTab', 1], ['cycleTab', -1]])
    stops.splice(0).forEach((stop) => stop())
    registerAll(fakeHost({ tabCount: 1 }).host)
    expect(press(router, 'Ctrl+Tab').claimed).toBe(false)
  })

  it('do not collide with each other and all have translations', () => {
    registerAll(fakeHost().host)
    const commands = listCommands()
    for (const command of commands) {
      for (const binding of bindingsFor(command)) {
        const others = findCollisions(command, binding, commands).map((other) => other.id)
        expect(others, `${command.id} ${binding}`).toEqual([])
      }
      const key = command.titleKey.replace('keys.commands.', '')
      expect((en.keys.commands as Record<string, string>)[key], command.titleKey).toBeTruthy()
    }
  })
})

describe('pane and view commands', () => {
  const names = ['pane.focusLeft', 'pane.focusRight', 'pane.focusUp', 'pane.resizeLeft', 'pane.resizeUp']

  it('are enabled only for the split they apply to', () => {
    const { host, calls } = fakeHost({ hasRemoteWorkspace: true, splitMode: 'vertical', focusedPane: 'secondary' })
    registerAll(host)
    expect(names.map((id) => dispatch(id, 'palette'))).toEqual([true, false, false, true, false])
    expect(calls).toEqual([['focusPane', 'primary'], ['resizeSplit', -5]])
  })

  it('leave the keys to the shell without a split', () => {
    const { host, calls } = fakeHost({ hasRemoteWorkspace: true })
    registerAll(host)
    const router = createKeyRouter()
    expect(press(router, 'Ctrl+Shift+ArrowLeft').claimed).toBe(false)
    expect(press(router, 'Alt+Shift+ArrowLeft').claimed).toBe(false)
    expect(calls).toEqual([])
  })

  it('toggle back to the terminal from the key but not from a menu', () => {
    const { host, calls } = fakeHost({ hasRemoteWorkspace: true, view: 'files' })
    registerAll(host)
    dispatch('view.files', 'menu')
    dispatch('view.files', 'key')
    expect(calls).toEqual([['showView', 'files'], ['showView', 'terminal']])
  })
})

describe('scope order', () => {
  function command(id: string, contexts: ('global' | 'terminal' | 'files')[], binding: string, enabled = true) {
    const run = vi.fn()
    stops.push(registerCommand({ id, titleKey: id, contexts, defaultBinding: binding, enabled: () => enabled, run }))
    return run
  }

  it('gives a modal dialog every key', () => {
    const run = command('a', ['global'], 'Ctrl+Shift+T')
    const { claimed } = press(createKeyRouter(), 'Ctrl+Shift+T', { ...inTerminal, modal: true })
    expect(claimed).toBe(false)
    expect(run).not.toHaveBeenCalled()
  })

  it('leaves editing keys to a focused text field but not app shortcuts', () => {
    const paste = command('paste', ['global'], 'Ctrl+V')
    const palette = command('palette', ['global'], 'Ctrl+Shift+P')
    const inPane = command('pane', ['terminal'], 'Ctrl+Shift+Q')
    const field: KeyScope = { modal: false, textField: true, inTerminal: false, context: 'terminal' }
    const router = createKeyRouter()
    expect(press(router, 'Ctrl+V', field).claimed).toBe(false)
    expect(press(router, 'Ctrl+Shift+Q', field).claimed).toBe(false)
    expect(press(router, 'Ctrl+Shift+P', field).claimed).toBe(true)
    expect([paste.mock.calls.length, palette.mock.calls.length, inPane.mock.calls.length]).toEqual([0, 1, 0])
  })

  it('prefers the active pane over a global command on the same key', () => {
    const global = command('global', ['global'], 'Ctrl+Shift+Y')
    const terminal = command('terminal', ['terminal'], 'Ctrl+Shift+Y')
    const files = command('files', ['files'], 'Ctrl+Shift+Y')
    const router = createKeyRouter()
    press(router, 'Ctrl+Shift+Y')
    press(router, 'Ctrl+Shift+Y', { modal: false, textField: false, inTerminal: false, context: 'files' })
    press(router, 'Ctrl+Shift+Y', { modal: false, textField: false, inTerminal: false, context: 'tools' })
    expect([global, terminal, files].map((run) => run.mock.calls.length)).toEqual([1, 1, 1])
  })

  it('lets a disabled command fall through to the shell', () => {
    command('off', ['terminal'], 'Ctrl+Shift+Y', false)
    expect(press(createKeyRouter(), 'Ctrl+Shift+Y').claimed).toBe(false)
    expect(dispatch('off', 'palette')).toBe(false)
    expect(dispatch('missing', 'menu')).toBe(false)
  })

  it('honours overrides, unbinding and chords', () => {
    const run = command('close', ['global'], 'Ctrl+Shift+W')
    const router = createKeyRouter()
    applyOverrides(JSON.stringify({ version: 2, bindings: { close: ['Ctrl+K W'] } }))
    expect(press(router, 'Ctrl+Shift+W').claimed).toBe(false)
    expect(press(router, 'Ctrl+K').claimed).toBe(true)
    expect(press(router, 'Ctrl+K', inTerminal, true).claimed).toBe(true)
    expect(press(router, 'W').claimed).toBe(true)
    expect(run).toHaveBeenCalledTimes(1)
    applyOverrides(JSON.stringify({ version: 2, bindings: { close: [] } }))
    expect(press(router, 'Ctrl+Shift+W').claimed).toBe(false)
  })

  it('stops reload keys outside the terminal and passes them inside', () => {
    const router = createKeyRouter()
    const outside: KeyScope = { modal: false, textField: false, inTerminal: false, context: 'files' }
    expect(press(router, 'F5', outside).event.preventDefault).toHaveBeenCalled()
    expect(press(router, 'Ctrl+R', outside).event.preventDefault).toHaveBeenCalled()
    expect(press(router, 'F5').event.preventDefault).not.toHaveBeenCalled()
  })
})

describe('menu', () => {
  const actions = (field: Element | null = null, modal = false) => ({
    field: () => field,
    modalOpen: () => modal,
    edit: vi.fn(),
  })

  it('routes through commands', () => {
    const { host, calls } = fakeHost()
    registerAll(host)
    handleMenuEvent('close_tab', actions())
    handleMenuEvent('local_terminal', actions())
    handleMenuEvent('unknown', actions())
    expect(calls).toEqual([['closeActiveTab'], ['newLocalTab']])
  })

  it('pastes into a focused field instead of a terminal', () => {
    const terminal = registerAll(fakeHost().host)
    const field = {} as Element
    const focused = actions(field)
    handleMenuEvent('paste', focused)
    expect(focused.edit).toHaveBeenCalledWith('paste', field)
    expect(terminal.paste).not.toHaveBeenCalled()
    handleMenuEvent('paste', actions())
    expect(terminal.paste).toHaveBeenCalledTimes(1)
  })

  it('does nothing behind a dialog', () => {
    const { host, calls } = fakeHost()
    const terminal = registerAll(host)
    handleMenuEvent('close_tab', actions(null, true))
    handleMenuEvent('paste', actions(null, true))
    expect(calls).toEqual([])
    expect(terminal.paste).not.toHaveBeenCalled()
  })

  it('covers every native menu item, none of which has an accelerator', () => {
    const source = readFileSync(resolve(__dirname, '../../../crates/slopssh-tauri/src/menu.rs'), 'utf8')
    const menu = source.slice(0, source.indexOf('fn create_tray'))
    const ids = [...menu.matchAll(/with_id\(\s*app,\s*"([a-z_]+)"/g)].map((match) => match[1])
    expect(ids.sort()).toEqual(Object.keys(MENU_COMMANDS).sort())
    expect(menu).not.toMatch(/Some\(/)
    registerAll(fakeHost().host)
    const known = listCommands().map((command) => command.id)
    for (const id of Object.values(MENU_COMMANDS)) expect(known).toContain(id)
  })
})

describe('tab cycling', () => {
  const state = (split: PaneState['splitMode'] = 'none'): PaneState => ({
    tabs: [{ id: 'a' }, { id: 'b' }, { id: 'c' }],
    activeTabId: 'a',
    splitMode: split,
    splitActivePane: 'primary',
    splitActiveTabId: split === 'none' ? '' : 'b',
  })

  it('wraps in both directions', () => {
    const tabs = state()
    cycleTab(tabs, -1)
    expect(tabs.activeTabId).toBe('c')
    cycleTab(tabs, 1)
    expect(tabs.activeTabId).toBe('a')
  })

  it('moves focus between split panes instead of showing a tab twice', () => {
    const tabs = state('vertical')
    cycleTab(tabs, 1)
    expect([tabs.activeTabId, tabs.splitActiveTabId, focusedTabId(tabs)]).toEqual(['a', 'b', 'b'])
    cycleTab(tabs, 1)
    expect([tabs.activeTabId, tabs.splitActiveTabId, focusedTabId(tabs)]).toEqual(['a', 'c', 'c'])
    selectTab(tabs, 'a')
    expect(focusedTabId(tabs)).toBe('a')
  })

  it('reopens the newest closed tab whose workspace still exists', () => {
    const closed = createClosedTabs(2)
    closed.push({ sessionId: 'x', title: '1' })
    closed.push({ sessionId: '__local__', title: '2' })
    closed.push({ sessionId: 'gone', title: '3' })
    const exists = (id: string) => id !== 'gone'
    expect(closed.pop(exists)?.title).toBe('2')
    // The first entry fell off the two-entry limit.
    expect(closed.has(exists)).toBe(false)
    expect(closed.pop(exists)).toBeUndefined()
  })
})

describe('palette', () => {
  it('matches every word against title, id and binding', () => {
    const items = [
      { id: 'tab.close', title: 'Close tab', binding: 'Ctrl+Shift+W' },
      { id: 'pane.close', title: 'Close split', binding: '' },
    ]
    expect(filterCommands(items, 'close shift').map((i) => i.id)).toEqual(['tab.close'])
    expect(filterCommands(items, '')).toHaveLength(2)
    expect(filterCommands(items, 'nothing')).toEqual([])
  })
})
