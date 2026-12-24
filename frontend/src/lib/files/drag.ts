/**
 * What is being dragged between the panes. Kept here rather than in the drag
 * data, so that text dropped from elsewhere can never name a file to transfer.
 */
import type { FileItem } from '$lib/types'

export interface PaneDrag {
  mode: 'local' | 'remote'
  sessionId: string
  items: FileItem[]
}

let current: PaneDrag | null = null

export function startDrag(drag: PaneDrag) {
  current = drag
}

export function endDrag() {
  current = null
}

export function draggedItems(): PaneDrag | null {
  return current
}

export function toBase64(bytes: Uint8Array): string {
  let binary = ''
  for (let at = 0; at < bytes.length; at += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000))
  }
  return btoa(binary)
}
