// Tab selection for one workspace, including the current two-pane split.

export interface PaneState {
  tabs: { id: string }[]
  activeTabId: string
  splitMode: 'none' | 'horizontal' | 'vertical'
  splitActivePane: 'primary' | 'secondary'
  splitActiveTabId: string
}

export function focusedTabId(state: PaneState): string {
  return state.splitMode !== 'none' && state.splitActivePane === 'secondary'
    ? state.splitActiveTabId
    : state.activeTabId
}

/** Shows `tabId` in the focused pane, or moves focus to the pane already showing it. */
export function selectTab(state: PaneState, tabId: string) {
  if (state.splitMode === 'none') state.activeTabId = tabId
  else if (tabId === state.activeTabId) state.splitActivePane = 'primary'
  else if (tabId === state.splitActiveTabId) state.splitActivePane = 'secondary'
  else if (state.splitActivePane === 'secondary') state.splitActiveTabId = tabId
  else state.activeTabId = tabId
}

/** Selects the neighbouring tab, wrapping at both ends. */
export function cycleTab(state: PaneState, step: 1 | -1) {
  const count = state.tabs.length
  if (count < 2) return
  const index = state.tabs.findIndex((tab) => tab.id === focusedTabId(state))
  if (index < 0) return
  selectTab(state, state.tabs[(index + step + count) % count].id)
}

export interface ClosedTab {
  sessionId: string
  title: string
}

/** Recently closed terminals, newest last. Reopening starts a new shell. */
export function createClosedTabs(limit = 20) {
  const items: ClosedTab[] = []
  return {
    push(tab: ClosedTab) {
      items.push(tab)
      if (items.length > limit) items.shift()
    },
    /** Takes the newest entry whose workspace still exists. */
    pop(exists: (sessionId: string) => boolean): ClosedTab | undefined {
      while (items.length) {
        const tab = items.pop()
        if (tab && exists(tab.sessionId)) return tab
      }
      return undefined
    },
    has: (exists: (sessionId: string) => boolean) => items.some((tab) => exists(tab.sessionId)),
  }
}
