// Native menu editing actions for a focused text field.

import { readClipboard } from '$lib/terminal/clipboard'
import { isModalOpen, isTextField } from './keyboard'
import type { FieldActions } from './menu'

async function editField(action: 'copy' | 'paste' | 'select_all', field: Element) {
  const input = field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement ? field : null
  if (action === 'select_all') {
    if (input) input.select()
    else document.execCommand('selectAll')
    return
  }
  if (action === 'copy') {
    document.execCommand('copy')
    return
  }
  const text = await readClipboard()
  if (!text || !input) return
  input.setRangeText(text, input.selectionStart ?? 0, input.selectionEnd ?? 0, 'end')
  input.dispatchEvent(new Event('input', { bubbles: true }))
}

export const domFieldActions: FieldActions = {
  field: () => (isTextField(document.activeElement) ? document.activeElement : null),
  modalOpen: isModalOpen,
  edit: (action, field) => void editField(action, field),
}
