/**
 * Editor buffers live here rather than in a component, so that unsaved work
 * survives a disconnect, a view switch and closing the session's tab.
 */
import * as files from '$lib/api/files'

export interface Buffer {
  path: string
  loading: boolean
  saving: boolean
  error: string
  text: string
  /** The text as last read from or written to the server. */
  saved: string
  document: files.RemoteDocument | null
  /** Set when the server copy differs from what the edits are based on. */
  conflict: { current: files.Version | null } | null
}

const buffers = $state<Record<string, Buffer>>({})

export function getBuffer(sessionId: string): Buffer | undefined {
  return buffers[sessionId]
}

export function isDirty(buffer: Buffer): boolean {
  return buffer.document !== null && buffer.text !== buffer.saved
}

/** Buffers holding work that exists nowhere else. */
export function dirtyBuffers(): { sessionId: string; path: string }[] {
  return Object.entries(buffers)
    .filter(([, buffer]) => isDirty(buffer))
    .map(([sessionId, buffer]) => ({ sessionId, path: buffer.path }))
}

/** Opens a file. Returns `false` if another file has unsaved changes. */
export function openBuffer(sessionId: string, path: string): boolean {
  const existing = buffers[sessionId]
  if (existing && isDirty(existing)) return existing.path === path
  buffers[sessionId] = {
    path,
    loading: true,
    saving: false,
    error: '',
    text: '',
    saved: '',
    document: null,
    conflict: null,
  }
  load(sessionId)
  return true
}

/** Reads the server copy, discarding the buffer's content. */
export async function load(sessionId: string) {
  const buffer = buffers[sessionId]
  if (!buffer) return
  buffer.loading = true
  buffer.error = ''
  try {
    const document = await files.editorOpen(sessionId, buffer.path)
    if (buffers[sessionId] !== buffer) return
    buffer.document = document
    buffer.text = document.text
    buffer.saved = document.text
    buffer.conflict = null
  } catch (error) {
    buffer.error = String(error)
  } finally {
    buffer.loading = false
  }
}

export async function save(sessionId: string, mode: files.SaveMode) {
  const buffer = buffers[sessionId]
  if (!buffer?.document || buffer.saving) return
  buffer.saving = true
  buffer.error = ''
  const text = buffer.text
  try {
    const { format, version } = buffer.document
    const outcome = await files.editorSave(sessionId, buffer.path, text, format, version, mode)
    if (outcome.status === 'conflict') {
      buffer.conflict = { current: outcome.current }
    } else {
      buffer.path = outcome.path
      buffer.document.version = outcome.version
      // Edits made while saving stay unsaved.
      buffer.saved = text
      buffer.conflict = null
    }
  } catch (error) {
    buffer.error = String(error)
  } finally {
    buffer.saving = false
  }
}

export function closeBuffer(sessionId: string) {
  delete buffers[sessionId]
}
