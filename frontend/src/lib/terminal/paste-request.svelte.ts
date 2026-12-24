// The one pending multiline paste confirmation, shown by PasteDialog.

interface PasteRequest {
  text: string
  label: string
  resolve: (confirmed: boolean) => void
}

let pending = $state.raw<PasteRequest | null>(null)

export function pendingPaste(): PasteRequest | null {
  return pending
}

export function requestPasteConfirmation(request: { text: string; label: string }): Promise<boolean> {
  // A second paste cannot replace what the dialog is already showing.
  if (pending) return Promise.resolve(false)
  return new Promise((resolve) => {
    pending = { ...request, resolve }
  })
}

export function answerPaste(confirmed: boolean) {
  const request = pending
  pending = null
  request?.resolve(confirmed)
}
