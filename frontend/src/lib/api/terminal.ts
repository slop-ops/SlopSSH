import { invoke } from '@tauri-apps/api/core'

/** Tells the backend how many output bytes the terminal has finished parsing. */
export async function terminalAck(channelId: string, bytes: number): Promise<void> {
  return invoke('terminal_ack', { channelId, bytes })
}
