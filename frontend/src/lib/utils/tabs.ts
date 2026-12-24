/**
 * Tab utility functions for SlopSSH
 */

export interface TitledTab {
  title: string
}

/**
 * Computes the next sequential terminal title based on existing tabs.
 * Searches for titles matching `prefix N` and returns `${prefix} ${max + 1}`.
 * If no numbered tabs exist, returns `${prefix} 1`.
 */
export function getNextTerminalTitle(tabs: TitledTab[], prefix = 'Terminal'): string {
  const escaped = prefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const regex = new RegExp(`^${escaped}\\s*(\\d+)$`, 'i')
  let max = 0
  for (const tab of tabs) {
    const m = tab.title.match(regex)
    if (m) {
      const num = parseInt(m[1], 10)
      if (num > max) max = num
    }
  }
  return `${prefix} ${max + 1}`
}
