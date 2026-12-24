// Mounted terminals, so commands can reach the focused pane.

export interface TerminalHandle {
  channelId: string
  /** The focused pane of the visible workspace. */
  isActive(): boolean
  copy(): void
  paste(): void
  selectAll(): void
  search(): void
  clear(): void
  zoom(step: 1 | -1 | 0): void
  sendSnippet(command: string): void
}

const terminals = new Set<TerminalHandle>()

export function registerTerminal(handle: TerminalHandle): () => void {
  terminals.add(handle)
  return () => terminals.delete(handle)
}

export function activeTerminal(): TerminalHandle | undefined {
  return [...terminals].find((handle) => handle.isActive())
}

export function getTerminal(channelId: string): TerminalHandle | undefined {
  return [...terminals].find((handle) => handle.channelId === channelId)
}
