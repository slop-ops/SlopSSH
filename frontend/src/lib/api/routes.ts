import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { addAuthPrompt, clearAuthPrompts, type AuthPromptEvent } from '$lib/stores/auth-challenge.svelte'
import type { ForwardDirection, SessionInfo, Snippet } from '$lib/types'

/** Shows the sign-in questions of one connection attempt. Returns the cleanup. */
export async function listenAuthPrompts(attemptId: string): Promise<() => void> {
  let active = true
  const unlisten = await listen<AuthPromptEvent>(`ssh-auth-${attemptId}`, ({ payload }) => {
    if (!active) return
    addAuthPrompt({
      ...payload,
      attemptId,
      answer: (answers, save) => invoke('answer_auth_challenge', { id: payload.id, answers, save }),
    })
  })
  return () => {
    active = false
    unlisten()
    clearAuthPrompts(attemptId)
  }
}

export function sshCancelConnect(sessionId: string): Promise<void> {
  return invoke('ssh_cancel_connect', { sessionId })
}

export function x11Available(): Promise<boolean> {
  return invoke('x11_available')
}

export interface ForwardRequest {
  sessionId: string
  direction: ForwardDirection
  bindHost: string
  bindPort: number
  targetHost: string
  targetPort: number
  /** The user confirmed listening beyond this machine. */
  allowRemoteAccess: boolean
}

export interface ForwardInfo {
  id: string
  session_id: string
  direction: ForwardDirection
  bind_host: string
  bind_port: number
  target_host: string
  target_port: number
  state: 'active' | 'stop_failed' | 'ended'
  error: string | null
}

export function portForwardStart(request: ForwardRequest): Promise<ForwardInfo> {
  return invoke('port_forward_start', { ...request })
}

export function portForwardStop(forwardId: string): Promise<void> {
  return invoke('port_forward_stop', { forwardId })
}

export function portForwardList(sessionId: string): Promise<ForwardInfo[]> {
  return invoke('port_forward_list', { sessionId })
}

export type ImportSource = 'ssh_config' | 'export'

export interface ImportEntry {
  key: string
  folder: string[]
  session: SessionInfo
  jumps: string[]
  unsupported: string[]
  warnings: string[]
  duplicate: boolean
  incomplete: boolean
}

export interface ImportPreview {
  digest: string
  folders: string[][]
  entries: ImportEntry[]
  snippets: Snippet[]
  warnings: string[]
}

export function importPreview(source: ImportSource, path: string): Promise<ImportPreview> {
  return invoke('import_preview', { source, path: path || null })
}

export function importApply(
  source: ImportSource,
  path: string,
  digest: string,
  choices: { key: string; name: string }[],
): Promise<number> {
  return invoke('import_apply', { source, path: path || null, digest, choices })
}

export function exportSessions(path: string): Promise<number> {
  return invoke('export_sessions', { path })
}
