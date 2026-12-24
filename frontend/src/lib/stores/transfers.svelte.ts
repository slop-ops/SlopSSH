/** One view of the transfer queue, shared by every component that shows it. */
import { listen } from '@tauri-apps/api/event'
import * as files from '$lib/api/files'
import { applyUpdate, reconcile } from '$lib/files/queue'
import type { TransferProgress } from '$lib/types'

let transfers = $state<TransferProgress[]>([])
let partials = $state<files.Partial[]>([])
let started = false
const committedListeners = new Set<(transfer: TransferProgress) => void>()

export function getTransfers(): TransferProgress[] {
  return transfers
}

export function getPartials(): files.Partial[] {
  return partials
}

export async function refreshPartials() {
  try {
    const list = await files.transferPartials()
    partials = Array.isArray(list) ? list : []
  } catch (error) {
    console.warn('Could not list partial files', error)
  }
}

export async function refreshTransfers() {
  try {
    const list = await files.transferList()
    transfers = reconcile(transfers, Array.isArray(list) ? list : [])
  } catch (error) {
    console.warn('Could not list transfers', error)
  }
}

function received(update: TransferProgress) {
  const before = transfers.find((item) => item.id === update.id)?.status
  transfers = applyUpdate(transfers, update)
  if (before === update.status) return
  if (update.status === 'Committed') committedListeners.forEach((listener) => listener(update))
  if (update.status === 'Failed') refreshPartials()
}

/** Subscribes once for the lifetime of the application. */
export function startTransferStore() {
  if (started) return
  started = true
  listen<TransferProgress>('transfer-update', ({ payload }) => received(payload))
    .then(() => listen('transfers-changed', () => refreshTransfers()))
    .then(() => refreshTransfers())
    .catch((error) => console.warn('Transfer events are unavailable', error))
  refreshPartials()
}

/** Called once for each transfer that reaches its destination. */
export function onCommitted(listener: (transfer: TransferProgress) => void): () => void {
  committedListeners.add(listener)
  return () => committedListeners.delete(listener)
}
