// Keeps Tab inside a dialog and gives focus back to whatever opened it.

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

/** The latest focused element outside any dialog or menu. */
let lastOutside: Element | null = null
if (typeof document !== 'undefined') {
  document.addEventListener('focusin', (event) => {
    const target = event.target as Element
    if (!target.closest('[aria-modal="true"], dialog, [role="menu"]')) lastOutside = target
  })
}

/** Open dialogs, the topmost last. */
const open: HTMLElement[] = []

export function trapFocus(node: HTMLElement) {
  // A dialog may have focused one of its own fields before this runs.
  const active = document.activeElement
  const opener = active && active !== document.body && !node.contains(active) ? active : lastOutside

  const focusable = () =>
    [...node.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((element) => element.getClientRects().length > 0)

  function onKeyDown(event: KeyboardEvent) {
    // A button that disappears when pressed takes the focus out of the dialog,
    // which would then never see Escape. A native dialog above handles its own.
    if (
      event.key === 'Escape' && event.target === document.body &&
      open.at(-1) === node && !document.querySelector('dialog[open]')
    ) {
      event.stopPropagation()
      node.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
      return
    }
    if (event.key !== 'Tab') return
    // A dialog stacked above this one (host key, paste preview) owns Tab.
    const current = document.activeElement
    if (current && current !== document.body && !node.contains(current) && current.closest('[aria-modal="true"], dialog')) return
    const items = focusable()
    const first = items[0]
    const last = items.at(-1)
    if (!first || !last) return
    const inside = node.contains(current)
    if (event.shiftKey && (current === first || !inside)) {
      event.preventDefault()
      last.focus()
    } else if (!event.shiftKey && (current === last || !inside)) {
      event.preventDefault()
      first.focus()
    }
  }

  const preferred = node.querySelector<HTMLElement>('[data-autofocus]')
  if (preferred) preferred.focus()
  else if (!node.contains(document.activeElement)) focusable()[0]?.focus()
  document.addEventListener('keydown', onKeyDown, true)
  open.push(node)

  return {
    destroy() {
      document.removeEventListener('keydown', onKeyDown, true)
      open.splice(open.indexOf(node), 1)
      // After the DOM settles: the opener may only now be focusable again.
      queueMicrotask(() => {
        if (opener instanceof HTMLElement && opener.isConnected) opener.focus()
      })
    },
  }
}
