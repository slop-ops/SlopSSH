import { workspaceLoad, workspaceSave, type WorkspaceNotice, type WorkspaceState } from '$lib/api/workspace'
import * as tree from './tree'
import type { Direction, IdFactory, Leaf, LeafSpec, Side, Size, Tab } from './tree'

export type LeafState = 'offline' | 'connecting' | 'live' | 'exited' | 'lost' | 'failed'

export interface TerminalExit {
  reason: 'exited' | 'signal' | 'transport_lost' | 'closed'
  status: number | null
  signal: string | null
  message: string | null
}

/** Live state of one pane. Never persisted. */
export interface LeafRuntime {
  state: LeafState
  /** Set once the pane has started; kept after exit so scrollback stays mounted. */
  channelId: string | null
  /** Live connection the channel belongs to; `null` for local shells. */
  sessionId: string | null
  /** Increases on every start, to tell a restart from the original run. */
  attempt: number
  exit: TerminalExit | null
}

export interface Persistence {
  load(): Promise<{ state: WorkspaceState; notice: WorkspaceNotice | null }>
  save(state: WorkspaceState): Promise<void>
}

export interface WorkspaceStoreOptions {
  persistence?: Persistence
  debounceMs?: number
  ids?: IdFactory
}

const MAX_CLOSED_TABS = 20
const OFFLINE: LeafRuntime = { state: 'offline', channelId: null, sessionId: null, attempt: 0, exit: null }

export function createWorkspaceStore(options: WorkspaceStoreOptions = {}) {
  const persistence = options.persistence ?? { load: workspaceLoad, save: workspaceSave }
  const debounceMs = options.debounceMs ?? 300
  const ids = options.ids ?? tree.newId

  let tabs = $state.raw<Tab[]>([])
  let activeTabId = $state.raw<string | null>(null)
  let runtime = $state.raw<Record<string, LeafRuntime>>({})
  let closed = $state.raw<{ tab: Tab; index: number }[]>([])
  let notice = $state.raw<WorkspaceNotice | null>(null)
  let loaded = $state.raw(false)
  let readOnly = $state.raw(false)
  let saveFailed = $state.raw(false)
  let viewport: Size = tree.NOMINAL_SIZE

  let loading: Promise<void> | null = null
  let dirty = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let saving: Promise<void> = Promise.resolve()

  const activeTab = () => tabs.find((tab) => tab.id === activeTabId) ?? null
  const tabOf = (leafId: string) => tabs.find((tab) => tree.findLeaf(tab.root, leafId)) ?? null

  function flush(): Promise<void> {
    clearTimeout(timer)
    // Chained so that an older snapshot can never land after a newer one.
    saving = saving.then(async () => {
      if (!dirty || !loaded || readOnly) return
      dirty = false
      try {
        await persistence.save({ version: 2, tabs, activeTabId })
        saveFailed = false
      } catch {
        dirty = true
        saveFailed = true
      }
    })
    return saving
  }

  function scheduleSave() {
    dirty = true
    if (!loaded || readOnly) return
    clearTimeout(timer)
    timer = setTimeout(() => void flush(), debounceMs)
  }

  function commit(nextTabs: Tab[], nextActive: string | null = activeTabId) {
    if (nextTabs === tabs && nextActive === activeTabId) return
    tabs = nextTabs
    activeTabId = nextActive
    scheduleSave()
  }

  /** Applies a tree operation to one tab. Returns whether anything changed. */
  function update(tabId: string | null, change: (tab: Tab) => Tab): boolean {
    const current = tabs.find((tab) => tab.id === tabId)
    if (!current) return false
    const next = change(current)
    if (next === current) return false
    commit(tabs.map((tab) => (tab === current ? next : tab)))
    return true
  }

  function initialRuntime(leaf: Leaf): LeafRuntime {
    // Local shells start fresh; remote panes wait for an explicit connect.
    return leaf.kind === 'local' ? { ...OFFLINE, state: 'connecting', channelId: ids(), attempt: 1 } : OFFLINE
  }

  function addRuntime(added: Leaf[]) {
    const next = { ...runtime }
    for (const leaf of added) next[leaf.id] = initialRuntime(leaf)
    runtime = next
  }

  function dropRuntime(removed: Leaf[]) {
    const next = { ...runtime }
    for (const leaf of removed) delete next[leaf.id]
    runtime = next
  }

  function patchRuntime(leafId: string, patch: Partial<LeafRuntime>) {
    const current = runtime[leafId]
    if (current) runtime = { ...runtime, [leafId]: { ...current, ...patch } }
  }

  function load(): Promise<void> {
    loading ??= (async () => {
      let restored: Tab[] = []
      let savedActive: string | null = null
      try {
        const result = await persistence.load()
        notice = result.notice
        readOnly = result.notice?.kind === 'newerVersion' || result.notice?.kind === 'unreadable'
        restored = tree.repairTabs(result.state.tabs, ids)
        savedActive = result.state.activeTabId
      } catch {
        // Without knowing what is on disk, writing could destroy it.
        readOnly = true
        notice = { kind: 'unreadable', backupPath: null }
      }
      const opened = tabs
      addRuntime(restored.flatMap((tab) => tree.leaves(tab.root)))
      tabs = [...restored, ...opened].slice(0, tree.MAX_TABS)
      activeTabId ??= tabs.some((tab) => tab.id === savedActive) ? savedActive : (tabs[0]?.id ?? null)
      loaded = true
      if (opened.length > 0 || notice?.kind === 'repaired') scheduleSave()
    })()
    return loading
  }

  function addTab(tab: Tab, index = tabs.length) {
    const next = [...tabs]
    next.splice(Math.min(index, next.length), 0, tab)
    commit(next, tab.id)
  }

  /** Opens a tab with one pane. Returns the new leaf id, or `null` at the tab limit. */
  function newTab(spec: LeafSpec): string | null {
    if (tabs.length >= tree.MAX_TABS) return null
    const leaf = tree.createLeaf(spec, ids)
    addRuntime([leaf])
    addTab(tree.createTab(leaf, leaf.title, ids))
    return leaf.id
  }

  function split(side: Side, spec: LeafSpec, leafId?: string): string | null {
    const tab = leafId ? tabOf(leafId) : activeTab()
    if (!tab) return null
    const leaf = tree.createLeaf(spec, ids)
    const next = tree.splitLeaf(tab, leafId ?? tab.focusedLeafId, side, leaf, ids)
    if (next === tab) return null
    addRuntime([leaf])
    commit(tabs.map((t) => (t === tab ? next : t)), tab.id)
    return leaf.id
  }

  /** Where focus goes when the tab at `index` disappears from `remaining`. */
  function activeAfterRemoval(removedId: string, index: number, remaining: Tab[]): string | null {
    if (activeTabId !== removedId) return activeTabId
    return remaining[Math.min(index, remaining.length - 1)]?.id ?? null
  }

  function closeTab(tabId: string | null = activeTabId) {
    const index = tabs.findIndex((tab) => tab.id === tabId)
    if (index < 0) return
    const tab = tabs[index]
    const remaining = tabs.filter((t) => t !== tab)
    closed = [...closed, { tab, index }].slice(-MAX_CLOSED_TABS)
    commit(remaining, activeAfterRemoval(tab.id, index, remaining))
    dropRuntime(tree.leaves(tab.root))
  }

  function closeLeaf(leafId: string | undefined = activeTab()?.focusedLeafId) {
    const tab = leafId ? tabOf(leafId) : null
    if (!tab || !leafId) return
    const next = tree.closeLeaf(tab, leafId)
    if (!next) return closeTab(tab.id)
    const leaf = tree.findLeaf(tab.root, leafId)!
    commit(tabs.map((t) => (t === tab ? next : t)))
    dropRuntime([leaf])
  }

  /** Reopens the last closed tab: local panes get new shells, remote ones are offline. */
  function reopenTab(): string | null {
    const entry = closed.at(-1)
    if (!entry || tabs.length >= tree.MAX_TABS) return null
    closed = closed.slice(0, -1)
    addRuntime(tree.leaves(entry.tab.root))
    addTab(entry.tab, entry.index)
    return entry.tab.id
  }

  function setActiveTab(tabId: string) {
    if (tabs.some((tab) => tab.id === tabId)) commit(tabs, tabId)
  }

  function cycleTab(delta: 1 | -1) {
    if (tabs.length === 0) return
    const index = tabs.findIndex((tab) => tab.id === activeTabId)
    commit(tabs, tabs[(index + delta + tabs.length) % tabs.length].id)
  }

  function selectTab(index: number) {
    const tab = tabs[index]
    if (tab) commit(tabs, tab.id)
  }

  function reorderTab(tabId: string, toIndex: number) {
    const from = tabs.findIndex((tab) => tab.id === tabId)
    if (from < 0 || from === toIndex) return
    const next = [...tabs]
    const [tab] = next.splice(from, 1)
    next.splice(Math.max(0, Math.min(toIndex, next.length)), 0, tab)
    commit(next)
  }

  function renameTab(tabId: string, title: string) {
    update(tabId, (tab) => (tab.title === title || !title ? tab : { ...tab, title }))
  }

  /** Focuses a pane and activates the tab holding it. */
  function focus(leafId: string) {
    const tab = tabOf(leafId)
    if (!tab) return
    const next = tree.focusLeaf(tab, leafId)
    commit(next === tab ? tabs : tabs.map((t) => (t === tab ? next : t)), tab.id)
  }

  /**
   * Moves a pane into another tab (`null` for a new one), beside `targetLeafId`
   * or that tab's focused pane. The pane keeps its id, so its terminal stays.
   */
  function moveToTab(leafId: string, tabId: string | null, side: Side = 'right', targetLeafId?: string): boolean {
    const source = tabOf(leafId)
    if (!source) return false
    const sourceIndex = tabs.indexOf(source)

    if (tabId === null) {
      const rest = tree.closeLeaf(source, leafId)
      // Already alone in its tab, or no room for another tab.
      if (!rest || tabs.length >= tree.MAX_TABS) return false
      const leaf = tree.findLeaf(source.root, leafId)!
      const created = tree.createTab(leaf, leaf.title, ids)
      const next = tabs.map((t) => (t === source ? rest : t))
      next.splice(sourceIndex + 1, 0, created)
      commit(next, created.id)
      return true
    }

    const target = tabs.find((t) => t.id === tabId)
    if (!target) return false
    const focused = targetLeafId ? tree.focusLeaf(target, targetLeafId) : target
    const moved = tree.moveLeafToTab(source, focused, leafId, side, ids)
    if (!moved) return false
    const next = tabs.flatMap((t) => {
      if (t === source) return moved.source ? [moved.source] : []
      return t === target ? [moved.target] : [t]
    })
    commit(next, moved.target.id)
    return true
  }

  /** Puts a pane on one side of another pane, in this tab or another. */
  function move(leafId: string, targetLeafId: string, side: Side): boolean {
    const source = tabOf(leafId)
    const target = tabOf(targetLeafId)
    if (!source || !target || leafId === targetLeafId) return false
    if (source !== target) return moveToTab(leafId, target.id, side, targetLeafId)
    return update(source.id, (tab) => tree.moveLeaf(tab, leafId, targetLeafId, side, ids))
  }

  /**
   * Starts or restarts a pane. SSH panes need the live connection's id. The
   * channel id is reused so the existing terminal keeps its scrollback.
   */
  function start(leafId: string, sessionId: string | null = null): LeafRuntime | null {
    const tab = tabOf(leafId)
    const leaf = tab && tree.findLeaf(tab.root, leafId)
    const current = runtime[leafId]
    if (!leaf || !current || (leaf.kind === 'ssh' && !sessionId)) return null
    if (current.state === 'connecting' && current.sessionId === sessionId && leaf.kind === 'ssh') return current
    patchRuntime(leafId, {
      state: 'connecting',
      channelId: current.channelId ?? ids(),
      sessionId: leaf.kind === 'ssh' ? sessionId : null,
      attempt: current.attempt + 1,
      exit: null,
    })
    return runtime[leafId]
  }

  /** The pane's shell is running, including one restarted by the terminal itself. */
  function markLive(leafId: string) {
    const state = runtime[leafId]?.state
    if (state === 'connecting' || state === 'exited' || state === 'failed') {
      patchRuntime(leafId, { state: 'live', exit: null })
    }
  }

  /** A channel could not be opened; the terminal shows why and offers a retry. */
  function markFailed(leafId: string) {
    if (runtime[leafId]?.state === 'connecting') patchRuntime(leafId, { state: 'failed' })
  }

  function markExited(leafId: string, exit: TerminalExit) {
    // After an explicit disconnect the channel's exit is no news.
    const offline = runtime[leafId]?.state === 'offline'
    patchRuntime(leafId, {
      state: offline ? 'offline' : exit.reason === 'transport_lost' ? 'lost' : 'exited',
      exit,
    })
  }

  /** A failed connection attempt: the pane goes back to waiting. */
  function markOffline(leafId: string) {
    patchRuntime(leafId, { state: 'offline' })
  }

  /** Marks only the panes on this connection; other hosts are untouched. */
  function connectionLost(sessionId: string) {
    for (const [leafId, current] of Object.entries(runtime)) {
      if (current.sessionId === sessionId && (current.state === 'live' || current.state === 'connecting')) {
        patchRuntime(leafId, { state: 'lost' })
      }
    }
  }

  /** The user closed this connection. Shells that had already ended stay as they are. */
  function disconnected(sessionId: string) {
    for (const [leafId, current] of Object.entries(runtime)) {
      if (current.sessionId !== sessionId) continue
      const ended = current.exit?.reason === 'exited' || current.exit?.reason === 'signal'
      if (!ended) patchRuntime(leafId, { state: 'offline' })
    }
  }

  /** Copies a tab: local panes get new shells, remote ones start offline. */
  function duplicateTab(tabId: string | null = activeTabId): string | null {
    const index = tabs.findIndex((tab) => tab.id === tabId)
    if (index < 0 || tabs.length >= tree.MAX_TABS) return null
    const copy = tree.cloneTab(tabs[index], ids)
    addRuntime(tree.leaves(copy.root))
    addTab(copy, index + 1)
    return copy.id
  }

  /** The pane next to the focused one, or `null`. */
  function neighbor(direction: Direction): string | null {
    const tab = activeTab()
    return tab ? tree.neighborLeaf(tab.root, tab.focusedLeafId, direction, viewport) : null
  }

  return {
    get tabs() { return tabs },
    get activeTabId() { return activeTabId },
    get activeTab() { return activeTab() },
    get notice() { return notice },
    get loaded() { return loaded },
    /** True when the stored file must not be overwritten. */
    get readOnly() { return readOnly },
    get saveFailed() { return saveFailed },
    get canReopen() { return closed.length > 0 },
    runtimeOf: (leafId: string): LeafRuntime => runtime[leafId] ?? OFFLINE,
    load,
    /** Writes pending changes now, e.g. before the window closes. */
    flush,
    dismissNotice: () => { notice = null },
    newTab,
    split,
    closeTab,
    closeLeaf,
    reopenTab,
    setActiveTab,
    nextTab: () => cycleTab(1),
    previousTab: () => cycleTab(-1),
    selectTab,
    reorderTab,
    renameTab,
    focus,
    focusDirection: (direction: Direction) => {
      update(activeTabId, (tab) => tree.focusDirection(tab, direction, viewport))
    },
    resize: (direction: Direction) => {
      update(activeTabId, (tab) => tree.resizeFocused(tab, direction, viewport))
    },
    setRatio: (splitId: string, ratio: number) => {
      update(activeTabId, (tab) => tree.setRatio(tab, splitId, ratio, viewport))
    },
    equalize: () => {
      update(activeTabId, tree.equalize)
    },
    toggleZoom: (leafId?: string) => {
      const tabId = leafId ? (tabOf(leafId)?.id ?? null) : activeTabId
      update(tabId, (tab) => tree.toggleZoom(tab, leafId))
    },
    move,
    moveToTab,
    /** Real size of the pane area, for directional focus and minimum sizes. */
    setViewport: (size: Size) => { viewport = size },
    start,
    markLive,
    markFailed,
    markExited,
    markOffline,
    connectionLost,
    disconnected,
    duplicateTab,
    neighbor,
  }
}

export type WorkspaceStore = ReturnType<typeof createWorkspaceStore>
