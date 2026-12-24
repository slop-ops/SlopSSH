// Key strokes, bindings, chords and persisted overrides. Framework and DOM free.
//
// A stroke is "Ctrl+Shift+T"; a binding is one stroke or a two-step chord
// "Ctrl+K Ctrl+T". Default bindings may use "Mod" (Cmd on macOS, Ctrl elsewhere).

export const CHORD_TIMEOUT_MS = 1500

export const IS_MAC = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform ?? '')

export interface KeyLike {
  key: string
  code: string
  ctrlKey: boolean
  altKey: boolean
  shiftKey: boolean
  metaKey: boolean
  isComposing?: boolean
  keyCode?: number
  getModifierState?: (key: string) => boolean
}

const NOT_STROKES = new Set([
  'Control', 'Shift', 'Alt', 'Meta', 'AltGraph', 'CapsLock', 'NumLock', 'ScrollLock',
  'OS', 'Super', 'Hyper', 'Fn', 'FnLock', 'Dead', 'Process', 'Compose',
])

// US layout [unshifted, shifted] for punctuation keys.
const US_PUNCTUATION: Record<string, [string, string]> = {
  Backquote: ['`', '~'], Minus: ['-', '_'], Equal: ['=', '+'], BracketLeft: ['[', '{'],
  BracketRight: [']', '}'], Backslash: ['\\', '|'], Semicolon: [';', ':'], Quote: ["'", '"'],
  Comma: [',', '<'], Period: ['.', '>'], Slash: ['/', '?'],
}

const NON_LATIN = /[\p{Script=Cyrillic}\p{Script=Greek}\p{Script=Hebrew}\p{Script=Arabic}]/u

/** True when Ctrl+Alt produced a character, which is how Windows reports AltGr. */
function typedWithAltGr(e: KeyLike): boolean {
  if (!e.ctrlKey || !e.altKey || e.metaKey || e.key.length !== 1) return false
  if (/^[a-z0-9 ]$/i.test(e.key) || NON_LATIN.test(e.key)) return false
  return US_PUNCTUATION[e.code]?.[0] !== e.key
}

/** Logical key name, falling back to the physical key for non-Latin layouts. */
function keyName(e: KeyLike): string | null {
  const { key, code } = e
  if (key === ' ' || code === 'Space') return 'Space'
  const digit = /^Digit([0-9])$/.exec(code)?.[1]
  // The digit row means its digit, even where the layout puts symbols there.
  if (digit && !['-', '=', '+', ','].includes(key)) return digit
  if (key.length > 1 && key !== 'Unidentified') return key
  if (/^[a-z]$/i.test(key)) return key.toUpperCase()
  const punctuation = US_PUNCTUATION[code]
  if (key.length === 1 && key >= '!' && key <= '~') {
    if (e.shiftKey && punctuation?.[1] === key) return punctuation[0]
    return key === '+' ? 'Plus' : key
  }
  const letter = /^Key([A-Z])$/.exec(code)?.[1]
  if (letter) return letter
  if (punctuation) return punctuation[0]
  return key.length === 1 ? key.toUpperCase() : null
}

/**
 * The stroke a keydown represents, or null when the application must never act on
 * it: IME composition, dead keys, bare modifiers and AltGr text.
 */
export function strokeFromEvent(e: KeyLike): string | null {
  if (e.isComposing || e.keyCode === 229 || NOT_STROKES.has(e.key)) return null
  if (e.getModifierState?.('AltGraph') || typedWithAltGr(e)) return null
  const name = keyName(e)
  if (!name) return null
  return joinStroke(e.ctrlKey, e.altKey, e.shiftKey, e.metaKey, name)
}

function joinStroke(ctrl: boolean, alt: boolean, shift: boolean, meta: boolean, key: string): string {
  return [ctrl && 'Ctrl', alt && 'Alt', shift && 'Shift', meta && 'Meta', key].filter(Boolean).join('+')
}

interface Stroke {
  ctrl: boolean
  alt: boolean
  shift: boolean
  meta: boolean
  key: string
}

export function parseStroke(stroke: string): Stroke {
  const parts = stroke.split('+')
  const key = parts.pop() ?? ''
  return {
    ctrl: parts.includes('Ctrl'),
    alt: parts.includes('Alt'),
    shift: parts.includes('Shift'),
    meta: parts.includes('Meta'),
    key,
  }
}

/** Canonical form of a binding, or null when it is not one or two strokes. */
export function normalizeBinding(binding: string, mac = IS_MAC): string | null {
  const strokes = binding.trim().split(/\s+/)
  if (strokes.length < 1 || strokes.length > 2) return null
  const result: string[] = []
  for (const raw of strokes) {
    const stroke = parseStroke(raw.replace(/\bMod\b/g, mac ? 'Meta' : 'Ctrl'))
    if (!stroke.key || ['Ctrl', 'Alt', 'Shift', 'Meta'].includes(stroke.key)) return null
    const key = stroke.key.length === 1 ? stroke.key.toUpperCase() : stroke.key
    result.push(joinStroke(stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, key))
  }
  return result.join(' ')
}

export function formatBinding(binding: string, mac = IS_MAC): string {
  return binding
    .replace(/\bMeta\b/g, mac ? 'Cmd' : 'Super')
    .replace(/Arrow/g, '')
    .replace(/\bPlus\b/g, '+')
}

/** A binding's first stroke must not swallow ordinary typing. */
export function isRecordable(stroke: string): boolean {
  const { ctrl, alt, meta, key } = parseStroke(stroke)
  return ctrl || alt || meta || /^F([1-9]|1[0-9]|2[0-4])$/.test(key)
}

/** True for strokes that shells and full-screen programs rely on. */
export function takesShellKey(binding: string): boolean {
  const { ctrl, alt, shift, meta, key } = parseStroke(binding.split(' ')[0])
  if (shift || meta) return false
  if (/^[A-Z]$/.test(key)) return ctrl !== alt
  if (/^(Escape|Tab|Enter|Backspace)$/.test(key)) return !ctrl && !alt
  return /^Arrow/.test(key) && !alt
}

/** Editing keys that a focused text field keeps. */
export function isTextEditingStroke(stroke: string): boolean {
  const { ctrl, alt, meta, key } = parseStroke(stroke)
  if (!ctrl && !alt && !meta) return !/^F\d+$/.test(key)
  if (alt) return false
  return /^([ACVXYZ]|Backspace|Delete|Insert|Home|End|Arrow(Left|Right|Up|Down))$/.test(key)
}

// ---------------------------------------------------------------- overrides

/** Command id to bindings. An empty list means unbound; absent means default. */
export type Overrides = Record<string, string[]>

/** Action names used by the unversioned array form written before 0.6. */
const LEGACY_ACTIONS: Record<string, string> = {
  'new-tab': 'tab.newLocal',
  'close-tab': 'tab.close',
  'next-tab': 'tab.next',
  'prev-tab': 'tab.prev',
  'toggle-sidebar': 'view.toggleSidebar',
  'open-settings': 'app.settings',
  'new-session': 'app.newSession',
  'toggle-files': 'view.files',
  'toggle-tools': 'view.tools',
  'font-increase': 'terminal.zoomIn',
  'font-decrease': 'terminal.zoomOut',
  'font-reset': 'terminal.zoomReset',
  'toggle-fullscreen': 'app.fullscreen',
}

interface LegacyBinding {
  key?: unknown
  ctrl?: boolean
  alt?: boolean
  shift?: boolean
  meta?: boolean
  action?: unknown
}

function migrateLegacy(entries: LegacyBinding[], mac: boolean): Overrides {
  const result: Overrides = {}
  for (const entry of entries) {
    if (!entry || typeof entry.key !== 'string' || typeof entry.action !== 'string') continue
    const id = LEGACY_ACTIONS[entry.action] ?? (entry.action.includes('.') ? entry.action : null)
    if (!id) continue
    const key = entry.key === '+' ? 'Plus' : entry.key === ' ' ? 'Space' : entry.key === 'Minus' ? '-' : entry.key
    const binding = normalizeBinding(
      joinStroke(!!entry.ctrl, !!entry.alt, !!entry.shift, !!entry.meta, key), mac)
    if (binding) (result[id] ??= []).push(binding)
  }
  return result
}

/** Reads the persisted string. Damaged input yields no overrides. */
export function parseOverrides(json: string | null | undefined, mac = IS_MAC): Overrides {
  if (!json) return {}
  try {
    const data: unknown = JSON.parse(json)
    if (Array.isArray(data)) return migrateLegacy(data, mac)
    const bindings = (data as { bindings?: unknown } | null)?.bindings
    if (!bindings || typeof bindings !== 'object') return {}
    const result: Overrides = {}
    for (const [id, list] of Object.entries(bindings)) {
      if (!Array.isArray(list)) continue
      result[id] = list
        .map((item) => (typeof item === 'string' ? normalizeBinding(item, mac) : null))
        .filter((item): item is string => item !== null)
    }
    return result
  } catch {
    return {}
  }
}

export function serializeOverrides(overrides: Overrides): string {
  return Object.keys(overrides).length ? JSON.stringify({ version: 2, bindings: overrides }) : ''
}

let active: Overrides = {}

export function applyOverrides(json: string | null | undefined) {
  active = parseOverrides(json)
}

export interface Bindable {
  id: string
  defaultBinding?: string | string[] | null
}

export function bindingsFor(command: Bindable, overrides: Overrides = active, mac = IS_MAC): string[] {
  const list = overrides[command.id] ?? [command.defaultBinding ?? []].flat()
  return list
    .map((item) => normalizeBinding(item, mac))
    .filter((item): item is string => item !== null)
}

// --------------------------------------------------------------- collisions

export interface Collidable extends Bindable {
  contexts: string[]
  sharesBindingWith?: string
}

function contextsOverlap(a: string[], b: string[]): boolean {
  return a.includes('global') || b.includes('global') || a.some((context) => b.includes(context))
}

/** Other commands that `binding` on `command` would shadow or be shadowed by. */
export function findCollisions<T extends Collidable>(
  command: T,
  binding: string,
  commands: T[],
  overrides: Overrides = active,
  mac = IS_MAC,
): T[] {
  return commands.filter((other) => {
    if (other.id === command.id || !contextsOverlap(command.contexts, other.contexts)) return false
    const shared = command.sharesBindingWith === other.id || other.sharesBindingWith === command.id
    return bindingsFor(other, overrides, mac).some((theirs) =>
      theirs === binding
        ? !shared
        : theirs.startsWith(`${binding} `) || binding.startsWith(`${theirs} `))
  })
}

// ------------------------------------------------------------------- chords

export type ChordResult<T> =
  | { type: 'match'; value: T }
  | { type: 'pending' }
  | { type: 'cancelled' }
  | { type: 'none' }

export function createChordMatcher<T>(
  onPending: (prefix: string | null) => void = () => {},
  timeoutMs = CHORD_TIMEOUT_MS,
) {
  let prefix: string | null = null
  let timer: ReturnType<typeof setTimeout> | undefined

  function setPrefix(next: string | null) {
    clearTimeout(timer)
    const changed = prefix !== next
    prefix = next
    if (next) timer = setTimeout(() => setPrefix(null), timeoutMs)
    if (changed) onPending(next)
  }

  return {
    get pending() {
      return prefix
    },
    reset: () => setPrefix(null),
    /** `entries` are the bindings usable right now, highest priority first. */
    feed(stroke: string, entries: { binding: string; value: T }[]): ChordResult<T> {
      if (prefix) {
        const full = `${prefix} ${stroke}`
        setPrefix(null)
        const hit = entries.find((entry) => entry.binding === full)
        // An unknown second stroke is swallowed: it was meant for the chord.
        return hit ? { type: 'match', value: hit.value } : { type: 'cancelled' }
      }
      if (entries.some((entry) => entry.binding.startsWith(`${stroke} `))) {
        setPrefix(stroke)
        return { type: 'pending' }
      }
      const hit = entries.find((entry) => entry.binding === stroke)
      return hit ? { type: 'match', value: hit.value } : { type: 'none' }
    },
  }
}
