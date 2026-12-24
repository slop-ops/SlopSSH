// Stored files the core recovered or refuses to write, shown with the workspace notices.

import { invoke } from '@tauri-apps/api/core'

export interface StorageNotice {
  kind: 'recovered' | 'lost' | 'unreadable'
  file: string
  backup: string | null
  damaged: string | null
}

const key = (notice: StorageNotice) => JSON.stringify(notice)

let all = $state.raw<StorageNotice[]>([])
let dismissed = $state.raw<ReadonlySet<string>>(new Set())

export const storageNotices = {
  get list() {
    return all.filter((notice) => !dismissed.has(key(notice)))
  },
  async refresh() {
    try {
      const result = await invoke<StorageNotice[]>('storage_notices')
      all = Array.isArray(result) ? result : []
    } catch (error) {
      console.warn('Could not ask about stored files', error)
    }
  },
  dismiss(notice: StorageNotice) {
    dismissed = new Set(dismissed).add(key(notice))
  },
}
