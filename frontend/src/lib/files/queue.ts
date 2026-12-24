/** Pure transfer queue logic. */
import type { TransferProgress, TransferStatus } from '$lib/types'

export function isFinal(status: TransferStatus): boolean {
  return status === 'Committed' || status === 'Failed' || status === 'Cancelled'
}

/** Applies one update; events can arrive late, so an older `seq` is ignored. */
export function applyUpdate(list: TransferProgress[], update: TransferProgress): TransferProgress[] {
  const index = list.findIndex((item) => item.id === update.id)
  if (index < 0) return [...list, update]
  if ((update.seq ?? 0) <= (list[index].seq ?? 0)) return list
  return list.map((item, at) => (at === index ? update : item))
}

/** Replaces the list with the backend's, keeping anything newer already received. */
export function reconcile(current: TransferProgress[], snapshot: TransferProgress[]): TransferProgress[] {
  return snapshot.map((item) => {
    const known = current.find((other) => other.id === item.id)
    return known && (known.seq ?? 0) > (item.seq ?? 0) ? known : item
  })
}

export interface Totals {
  total: number
  active: number
  committed: number
  failed: number
  cancelled: number
  percent: number
}

/** Every transfer is counted in exactly one of active, committed, failed or cancelled. */
export function totals(list: TransferProgress[]): Totals {
  const result: Totals = { total: list.length, active: 0, committed: 0, failed: 0, cancelled: 0, percent: 0 }
  let done = 0
  let size = 0
  for (const item of list) {
    if (item.status === 'Committed') result.committed++
    else if (item.status === 'Failed') result.failed++
    else if (item.status === 'Cancelled') result.cancelled++
    else {
      result.active++
      done += item.bytes_transferred
      size += item.total_bytes
    }
  }
  result.percent = size > 0 ? Math.min(100, Math.round((done / size) * 100)) : 0
  return result
}

export function percent(item: TransferProgress): number {
  if (item.status === 'Committed') return 100
  if (item.total_bytes === 0) return 0
  return Math.min(100, Math.round((item.bytes_transferred / item.total_bytes) * 100))
}
