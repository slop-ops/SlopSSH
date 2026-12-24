import { describe, it, expect, vi, afterEach } from 'vitest'
import {
  CHORD_TIMEOUT_MS,
  bindingsFor,
  createChordMatcher,
  findCollisions,
  isRecordable,
  normalizeBinding,
  parseOverrides,
  serializeOverrides,
  strokeFromEvent,
  takesShellKey,
  type KeyLike,
} from '$lib/utils/shortcuts'

function press(key: string, code: string, mods = '', extra: Partial<KeyLike> = {}): KeyLike {
  return {
    key,
    code,
    ctrlKey: mods.includes('c'),
    altKey: mods.includes('a'),
    shiftKey: mods.includes('s'),
    metaKey: mods.includes('m'),
    ...extra,
  }
}

describe('strokeFromEvent', () => {
  it('names shifted letters, digits and punctuation by their key', () => {
    expect(strokeFromEvent(press('T', 'KeyT', 'cs'))).toBe('Ctrl+Shift+T')
    expect(strokeFromEvent(press('!', 'Digit1', 'cs'))).toBe('Ctrl+Shift+1')
    expect(strokeFromEvent(press('+', 'Equal', 'cs'))).toBe('Ctrl+Shift+=')
    expect(strokeFromEvent(press('+', 'BracketRight', 'c'))).toBe('Ctrl+Plus')
    expect(strokeFromEvent(press('<', 'Comma', 'cs'))).toBe('Ctrl+Shift+,')
    expect(strokeFromEvent(press('Tab', 'Tab', 'cs'))).toBe('Ctrl+Shift+Tab')
    expect(strokeFromEvent(press(' ', 'Space', 'c'))).toBe('Ctrl+Space')
  })

  it('follows the layout for Latin letters and the physical key otherwise', () => {
    expect(strokeFromEvent(press('j', 'KeyC', 'c'))).toBe('Ctrl+J') // Dvorak
    expect(strokeFromEvent(press('С', 'KeyC', 'cs'))).toBe('Ctrl+Shift+C') // Cyrillic es
    expect(strokeFromEvent(press('ц', 'KeyW', 'c'))).toBe('Ctrl+W')
    expect(strokeFromEvent(press('б', 'Comma', 'c'))).toBe('Ctrl+,')
    expect(strokeFromEvent(press('&', 'Digit1', 'a'))).toBe('Alt+1') // AZERTY
    expect(strokeFromEvent(press(',', 'KeyM', 'c'))).toBe('Ctrl+,') // AZERTY comma
  })

  it('keeps macOS meta distinct from control', () => {
    expect(strokeFromEvent(press('c', 'KeyC', 'm'))).toBe('Meta+C')
  })

  it('never acts on AltGr', () => {
    const altGr = { getModifierState: (key: string) => key === 'AltGraph' }
    expect(strokeFromEvent(press('@', 'KeyQ', 'ca', altGr))).toBeNull()
    expect(strokeFromEvent(press('q', 'KeyQ', 'ca', altGr))).toBeNull()
    // Windows without the AltGraph state: Ctrl+Alt that typed a character.
    expect(strokeFromEvent(press('@', 'KeyQ', 'ca'))).toBeNull()
    expect(strokeFromEvent(press('ą', 'KeyA', 'ca'))).toBeNull()
    expect(strokeFromEvent(press('{', 'Digit7', 'ca'))).toBeNull()
    expect(strokeFromEvent(press('AltGraph', 'AltRight', 'ca'))).toBeNull()
    expect(strokeFromEvent(press('t', 'KeyT', 'ca'))).toBe('Ctrl+Alt+T')
    expect(strokeFromEvent(press('-', 'Minus', 'ca'))).toBe('Ctrl+Alt+-')
  })

  it('never intercepts IME composition, dead keys or bare modifiers', () => {
    expect(strokeFromEvent(press('a', 'KeyA', 'c', { isComposing: true }))).toBeNull()
    expect(strokeFromEvent(press('Enter', 'Enter', '', { keyCode: 229 }))).toBeNull()
    expect(strokeFromEvent(press('Process', 'KeyA', 'c'))).toBeNull()
    expect(strokeFromEvent(press('Dead', 'Quote'))).toBeNull()
    expect(strokeFromEvent(press('Control', 'ControlLeft', 'c'))).toBeNull()
  })
})

describe('bindings', () => {
  it('normalises order and resolves Mod per platform', () => {
    expect(normalizeBinding('Shift+Mod+t', false)).toBe('Ctrl+Shift+T')
    expect(normalizeBinding('Mod+Shift+T', true)).toBe('Shift+Meta+T')
    expect(normalizeBinding('Mod+K Mod+T', false)).toBe('Ctrl+K Ctrl+T')
    expect(normalizeBinding('a b c', false)).toBeNull()
    expect(normalizeBinding('Ctrl+Shift', false)).toBeNull()
  })

  it('refuses bindings that would swallow typing and flags shell keys', () => {
    expect(isRecordable('A')).toBe(false)
    expect(isRecordable('Shift+A')).toBe(false)
    expect(isRecordable('F5')).toBe(true)
    expect(isRecordable('Ctrl+A')).toBe(true)
    expect(takesShellKey('Ctrl+C')).toBe(true)
    expect(takesShellKey('Ctrl+Shift+C')).toBe(false)
    expect(takesShellKey('Escape')).toBe(true)
  })
})

describe('persisted overrides', () => {
  const command = { id: 'tab.close', defaultBinding: 'Mod+Shift+W' }

  it('round trips replacements and unbinding', () => {
    const stored = serializeOverrides({ 'tab.close': ['Ctrl+Q'], 'tab.next': [] })
    const loaded = parseOverrides(stored, false)
    expect(bindingsFor(command, loaded, false)).toEqual(['Ctrl+Q'])
    expect(bindingsFor({ id: 'tab.next', defaultBinding: 'Ctrl+Tab' }, loaded, false)).toEqual([])
    expect(bindingsFor(command, {}, false)).toEqual(['Ctrl+Shift+W'])
    expect(serializeOverrides({})).toBe('')
  })

  it('migrates the unversioned array form', () => {
    const legacy = JSON.stringify([
      { key: 'q', ctrl: true, action: 'close-tab', description: '' },
      { key: 'Tab', ctrl: true, shift: true, action: 'prev-tab' },
      { key: 'Plus', ctrl: true, action: 'font-increase' },
      { key: 'Escape', action: 'escape' },
      { key: 'x', action: 'something-gone' },
    ])
    expect(parseOverrides(legacy, false)).toEqual({
      'tab.close': ['Ctrl+Q'],
      'tab.prev': ['Ctrl+Shift+Tab'],
      'terminal.zoomIn': ['Ctrl+Plus'],
    })
  })

  it('ignores damaged data and keeps commands it does not know yet', () => {
    expect(parseOverrides('not json')).toEqual({})
    expect(parseOverrides('{"bindings":5}')).toEqual({})
    expect(parseOverrides('null')).toEqual({})
    expect(parseOverrides('{"version":2,"bindings":{"pane.zoom":["Ctrl+Shift+M",7,""]}}', false))
      .toEqual({ 'pane.zoom': ['Ctrl+Shift+M'] })
  })
})

describe('collisions', () => {
  const commands = [
    { id: 'a', contexts: ['terminal'], defaultBinding: 'Ctrl+K' },
    { id: 'b', contexts: ['global'], defaultBinding: 'Ctrl+K Ctrl+T' },
    { id: 'c', contexts: ['files'], defaultBinding: 'Ctrl+K' },
    { id: 'd', contexts: ['terminal'], defaultBinding: 'Ctrl+J', sharesBindingWith: 'e' },
    { id: 'e', contexts: ['global'], defaultBinding: 'Ctrl+J' },
  ]

  it('finds equal and prefix bindings in overlapping contexts only', () => {
    expect(findCollisions(commands[0], 'Ctrl+K', commands, {}, false).map((c) => c.id)).toEqual(['b'])
    expect(findCollisions(commands[1], 'Ctrl+K Ctrl+T', commands, {}, false).map((c) => c.id)).toEqual(['a', 'c'])
    expect(findCollisions(commands[3], 'Ctrl+J', commands, {}, false)).toEqual([])
  })
})

describe('chords', () => {
  afterEach(() => vi.useRealTimers())
  const entries = [
    { binding: 'Ctrl+K Ctrl+T', value: 'chord' },
    { binding: 'Ctrl+J', value: 'single' },
  ]

  it('completes, cancels on a wrong second key and times out', () => {
    vi.useFakeTimers()
    const hints: (string | null)[] = []
    const matcher = createChordMatcher<string>((prefix) => hints.push(prefix))
    expect(matcher.feed('Ctrl+K', entries)).toEqual({ type: 'pending' })
    expect(matcher.feed('Ctrl+T', entries)).toEqual({ type: 'match', value: 'chord' })
    matcher.feed('Ctrl+K', entries)
    expect(matcher.feed('Ctrl+J', entries)).toEqual({ type: 'cancelled' })
    expect(matcher.feed('Ctrl+J', entries)).toEqual({ type: 'match', value: 'single' })
    matcher.feed('Ctrl+K', entries)
    vi.advanceTimersByTime(CHORD_TIMEOUT_MS)
    expect(matcher.pending).toBeNull()
    expect(matcher.feed('Ctrl+T', entries)).toEqual({ type: 'none' })
    expect(hints).toEqual(['Ctrl+K', null, 'Ctrl+K', null, 'Ctrl+K', null])
  })
})
