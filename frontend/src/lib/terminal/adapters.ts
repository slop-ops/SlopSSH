import { listen } from '@tauri-apps/api/event'
import * as api from '$lib/api/invoke'
import { terminalAck } from '$lib/api/terminal'
import type { TerminalAdapter, TerminalExit } from './controller'

export function decodeBase64(text: string): Uint8Array {
  const binary = atob(text)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

export function encodeBase64(bytes: Uint8Array): string {
  let binary = ''
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  }
  return btoa(binary)
}

function events(channelId: string) {
  return {
    onOutput: (handler: (bytes: Uint8Array) => void) =>
      listen<string>(`terminal-output-${channelId}`, ({ payload }) => handler(decodeBase64(payload))),
    onExit: (handler: (exit: TerminalExit) => void) =>
      listen<TerminalExit>(`terminal-exit-${channelId}`, ({ payload }) => handler(payload)),
    ack: (bytes: number) => terminalAck(channelId, bytes),
  }
}

export function sshAdapter(sessionId: string, channelId: string): TerminalAdapter {
  return {
    ...events(channelId),
    open: (cols, rows) => api.sshOpenShell(sessionId, channelId, cols, rows),
    write: (bytes) => api.sshWriteShell(sessionId, channelId, encodeBase64(bytes)),
    resize: (cols, rows) => api.sshResizeShell(sessionId, channelId, cols, rows),
    close: () => api.sshCloseShell(sessionId, channelId),
  }
}

export function localAdapter(channelId: string): TerminalAdapter {
  return {
    ...events(channelId),
    open: (cols, rows, options) => api.localTerminalOpen(channelId, cols, rows, options?.useSystemShell),
    write: (bytes) => api.localTerminalWrite(channelId, encodeBase64(bytes)),
    resize: (cols, rows) => api.localTerminalResize(channelId, cols, rows),
    close: () => api.localTerminalClose(channelId),
  }
}
