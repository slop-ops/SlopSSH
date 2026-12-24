// Routes keydown events to commands. Scope order: modal, focused widget,
// active pane, global. Anything unclaimed reaches the focused element (the shell).

import {
  bindingsFor,
  createChordMatcher,
  isTextEditingStroke,
  strokeFromEvent,
  type KeyLike,
} from '$lib/utils/shortcuts'
import { dispatch, isEnabled, listCommands, type Command, type CommandContext } from './registry'

export interface KeyScope {
  /** A modal dialog is open and owns the keyboard. */
  modal: boolean
  /** Focus is in a text field other than a terminal. */
  textField: boolean
  /** Focus is inside a terminal. */
  inTerminal: boolean
  context: CommandContext
}

export interface RoutableEvent extends KeyLike {
  repeat?: boolean
  preventDefault(): void
  stopPropagation(): void
}

export function createKeyRouter(onChord: (prefix: string | null) => void = () => {}, timeoutMs?: number) {
  const matcher = createChordMatcher<Command>(onChord, timeoutMs)

  function claim(event: RoutableEvent) {
    event.preventDefault()
    event.stopPropagation()
  }

  /** The webview must not reload underneath live sessions. */
  function guardReload(event: RoutableEvent, stroke: string, scope: KeyScope) {
    if (!scope.inTerminal && /^(F5|(Ctrl|Meta)\+(Shift\+)?R|(Ctrl|Shift)\+F5)$/.test(stroke)) {
      event.preventDefault()
    }
  }

  function candidates(stroke: string, scope: KeyScope) {
    const context = scope.textField ? 'global' : scope.context
    const usable = listCommands().filter(
      (command) =>
        (command.contexts.includes('global') || command.contexts.includes(context)) && isEnabled(command))
    // Commands of the active pane take precedence over global ones.
    const rank = (command: Command) => (context !== 'global' && command.contexts.includes(context) ? 0 : 1)
    usable.sort((a, b) => rank(a) - rank(b))
    const entries = usable.flatMap((command) =>
      bindingsFor(command).map((binding) => ({ binding, value: command })))
    return scope.textField && !matcher.pending && isTextEditingStroke(stroke) ? [] : entries
  }

  return {
    reset: () => matcher.reset(),
    handle(event: RoutableEvent, scope: KeyScope): boolean {
      const stroke = strokeFromEvent(event)
      if (!stroke) return false
      if (scope.modal) {
        matcher.reset()
        guardReload(event, stroke, scope)
        return false
      }
      if (event.repeat && matcher.pending) {
        claim(event)
        return true
      }
      const result = matcher.feed(stroke, candidates(stroke, scope))
      if (result.type === 'none') {
        guardReload(event, stroke, scope)
        return false
      }
      claim(event)
      if (result.type === 'match') dispatch(result.value.id, 'key')
      return true
    },
  }
}

export function isModalOpen(): boolean {
  return [...document.querySelectorAll('dialog[open], [aria-modal="true"]')].some(
    (element) => element.getClientRects().length > 0)
}

export function isTextField(element: Element | null): boolean {
  if (!element || element.closest('.xterm')) return false
  if (element instanceof HTMLInputElement) {
    return !['checkbox', 'radio', 'button', 'range', 'color', 'submit'].includes(element.type)
  }
  return (
    element instanceof HTMLTextAreaElement ||
    element instanceof HTMLSelectElement ||
    (element instanceof HTMLElement && element.isContentEditable)
  )
}

/** Listens in the capture phase so bindings win over widgets such as xterm. */
export function installKeyboard(options: {
  activeContext: () => CommandContext
  onChord?: (prefix: string | null) => void
}): () => void {
  const router = createKeyRouter(options.onChord)
  function onKeyDown(event: KeyboardEvent) {
    const target = event.target instanceof Element ? event.target : null
    const inTerminal = !!target?.closest('.xterm')
    router.handle(event, {
      modal: isModalOpen(),
      textField: isTextField(target),
      inTerminal,
      context: inTerminal ? 'terminal' : options.activeContext(),
    })
  }
  const onBlur = () => router.reset()
  window.addEventListener('keydown', onKeyDown, true)
  window.addEventListener('blur', onBlur)
  return () => {
    router.reset()
    window.removeEventListener('keydown', onKeyDown, true)
    window.removeEventListener('blur', onBlur)
  }
}
