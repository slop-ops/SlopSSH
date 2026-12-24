import { invoke } from '@tauri-apps/api/core'
import type { TransferErrorKind, TransferProgress } from '$lib/types'

export type Direction = 'upload' | 'download'
export type Policy = 'ask' | 'overwrite' | 'keepBoth'

export interface Stamp {
  size: number
  modified_ms: number
}

export interface TransferSpec {
  id: string
  sessionId: string
  direction: Direction
  /** Local path for uploads, remote path for downloads. */
  sourcePath: string
  destDir: string
  name: string
  policy: Policy
  expected?: Stamp
}

export interface Existing {
  kind: 'file' | 'directory' | 'brokenLink' | 'other'
  size: number
  modifiedMs: number
  linkTarget: string | null
  canReplace: boolean
}

export interface Partial {
  id: string
  local: boolean
  session_id: string
  host: string
  path: string
  destination: string
  created: number
}

export interface Version {
  size: number
  modifiedMs: number
  sha256: string
}

export interface Format {
  encoding: 'utf-8' | 'utf-8-bom' | 'utf-16le' | 'utf-16be'
  lineEnding: 'lf' | 'crlf' | 'cr' | 'mixed'
}

export interface RemoteDocument {
  text: string
  format: Format
  version: Version
  linkTarget: string | null
}

export type SaveMode = 'check' | 'overwrite' | 'copy'

export type SaveOutcome =
  | { status: 'saved'; path: string; version: Version }
  | { status: 'conflict'; current: Version | null }

export type { TransferErrorKind, TransferProgress }

export const transferEnqueue = (spec: TransferSpec): Promise<void> => invoke('transfer_enqueue', { spec })

export const transferUploadDropped = (spec: TransferSpec, data: string): Promise<void> =>
  invoke('transfer_upload_dropped', { spec, data })

export const transferInspect = (
  sessionId: string,
  direction: Direction,
  destDir: string,
  names: string[],
): Promise<(Existing | null)[]> => invoke('transfer_inspect', { sessionId, direction, destDir, names })

export const transferCancel = (transferId: string): Promise<boolean> => invoke('transfer_cancel', { transferId })

export const transferRetry = (transferId: string, policy?: Policy, expected?: Stamp): Promise<void> =>
  invoke('transfer_retry', { transferId, policy: policy ?? null, expected: expected ?? null })

/** Downloads a file that keeps changing, up to the size it has when opened. */
export const transferRetrySnapshot = (transferId: string): Promise<void> =>
  invoke('transfer_retry_snapshot', { transferId })

export const transferList = (): Promise<TransferProgress[]> => invoke('transfer_list')

export const transferClearCompleted = (): Promise<void> => invoke('transfer_clear_completed')

export const transferPartials = (): Promise<Partial[]> => invoke('transfer_partials')

export const transferPartialDelete = (id: string): Promise<void> => invoke('transfer_partial_delete', { id })

export const transferPartialForget = (id: string): Promise<void> => invoke('transfer_partial_forget', { id })

export const editorOpen = (sessionId: string, path: string): Promise<RemoteDocument> =>
  invoke('editor_open', { sessionId, path })

export const editorSave = (
  sessionId: string,
  path: string,
  text: string,
  format: Format,
  baseline: Version,
  mode: SaveMode,
): Promise<SaveOutcome> => invoke('editor_save', { sessionId, path, text, format, baseline, mode })

export const archiveCreate = (sessionId: string, archivePath: string, sources: string[]): Promise<string> =>
  invoke('archive_create', { sessionId, archivePath, sources })

export const archiveExtract = (sessionId: string, archivePath: string): Promise<string> =>
  invoke('archive_extract', { sessionId, archivePath })

export const sftpChmod = (sessionId: string, path: string, mode: number): Promise<void> =>
  invoke('sftp_chmod', { sessionId, path, mode })

export const localChmod = (path: string, mode: number): Promise<void> => invoke('local_chmod', { path, mode })
