import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

export interface Capabilities {
  exec: boolean
  sftp: boolean
  utilities: string[]
  system: string
  user: string
  host: string
}

export interface Snapshot {
  stdout: string
  stderr: string
  exitCode: number
  truncated: boolean
  timedOut: boolean
}

export type SnapshotKind = 'processes' | 'ports' | 'partitions' | 'load' | 'sysinfo'
export type PageMode = 'tail' | 'before' | 'after' | 'around'

export interface LogLine {
  offset: number
  text: string
  truncated: boolean
  continued: boolean
  partial: boolean
}

export interface LogPage {
  device: string
  inode: string
  size: number
  start: number
  end: number
  lines: LogLine[]
  transferred: number
}

export interface LogMatch {
  offset: number
  text: string
  truncated: boolean
}

export interface LogMatches {
  size: number
  matches: LogMatch[]
  nextOffset: number | null
  timedOut: boolean
  transferred: number
}

export interface FoundEntry {
  path: string
  isDir: boolean
}

export interface SearchResults {
  entries: FoundEntry[]
  truncated: boolean
  timedOut: boolean
  denied: boolean
}

export interface DirectoryScan {
  stdout: string
  truncated: boolean
  timedOut: boolean
  denied: boolean
}

export interface SessionStateEvent {
  state: 'connected' | 'lost' | 'closed'
  generation: number
}

export function toolCancel(requestId: string): Promise<void> {
  return invoke('tool_cancel', { requestId })
}

export function toolCapabilities(sessionId: string, requestId: string): Promise<Capabilities> {
  return invoke('tool_capabilities', { sessionId, requestId })
}

export function toolSnapshot(sessionId: string, requestId: string, kind: SnapshotKind): Promise<Snapshot> {
  return invoke('tool_snapshot', { sessionId, requestId, kind })
}

export function toolLogPage(
  sessionId: string,
  requestId: string,
  path: string,
  mode: PageMode,
  offset: number,
): Promise<LogPage> {
  return invoke('tool_log_page', { sessionId, requestId, path, mode, offset })
}

export function toolLogSearch(
  sessionId: string,
  requestId: string,
  path: string,
  query: string,
  from: number,
): Promise<LogMatches> {
  return invoke('tool_log_search', { sessionId, requestId, path, query, from })
}

export function searchRemoteFiles(
  sessionId: string,
  requestId: string,
  directory: string,
  pattern: string,
  content: string,
  limit: number,
): Promise<SearchResults> {
  return invoke('search_remote_files', { sessionId, requestId, directory, pattern, content, limit })
}

export function analyzeRemoteDirectory(sessionId: string, requestId: string, path: string): Promise<DirectoryScan> {
  return invoke('analyze_remote_directory', { sessionId, requestId, path })
}

export function signalRemoteProcess(
  sessionId: string,
  pid: number,
  signal: number,
  startTime: string | null,
): Promise<void> {
  return invoke('signal_remote_process', { sessionId, pid, signal, startTime })
}

export function onSessionState(sessionId: string, handler: (event: SessionStateEvent) => void): Promise<UnlistenFn> {
  return listen<SessionStateEvent>(`session-state-${sessionId}`, (event) => handler(event.payload))
}
