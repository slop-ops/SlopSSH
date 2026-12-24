// Ties the layout store to SSH connections: which pane waits for which host,
// what happens when one drops, and where tool requests go. Nothing here
// connects or sends input unless the user asked for it.

import { SvelteSet } from 'svelte/reactivity'
import { getBuffer } from '$lib/stores/editors.svelte'
import { getTerminal } from '$lib/terminal/active'
import type { View } from '$lib/commands/app'
import type { SessionInfo } from '$lib/types'
import { getNextTerminalTitle } from '$lib/utils/tabs'
import { t } from '$lib/utils/i18n'
import {
  createConnections,
  type ConnectionApi,
  type HostStatus,
} from './connections.svelte'
import { cdCommand, hostAddress, profileName, uniqueTitle } from './labels'
import type { TerminalExit, WorkspaceStore } from './store.svelte'
import { findLeaf, leaves, MAX_LEAVES, type Leaf, type Side } from './tree'

export type Placement = 'tab' | Side

/** Something the tools asked the files view to show. */
export interface FileRequest {
  kind: 'open' | 'reveal'
  path: string
  id: number
}

export interface WorkspaceOptions {
  store: WorkspaceStore
  api: ConnectionApi & {
    isConnected(id: string): Promise<boolean>
    openSftp(id: string): Promise<void>
  }
  profile(id: string): SessionInfo | undefined
  /** Read out by screen readers. */
  announce?: (message: string) => void
  warn?: (message: string) => void
  /** Something to tell that is not a problem. */
  notify?: (message: string) => void
  /** A connection ended: drop anything cached for it. */
  hostGone?: (id: string) => void
  /** Types a command into a running terminal. */
  send?: (channelId: string, command: string) => void
}

export function createWorkspace(options: WorkspaceOptions) {
  const { store, api, profile } = options
  const announce = options.announce ?? (() => {})
  const warn = options.warn ?? (() => {})
  const send = options.send ?? ((channelId, command) => getTerminal(channelId)?.sendSnippet(command))

  /** Panes to start as soon as their host is connected. */
  const wanted = new SvelteSet<string>()
  /** A `cd` the user asked for, typed once when that pane's shell is up. */
  const pendingCd = new Map<string, string>()

  let view = $state<View>('terminal')
  /** A host chosen for Files and Tools, and the pane that had focus then. */
  let shown = $state.raw<{ host: string; leafId: string | null | undefined } | null>(null)
  /** Hosts whose Files or Tools view has been opened and stays mounted. */
  const openedFiles = new SvelteSet<string>()
  const openedTools = new SvelteSet<string>()
  let fileRequests = $state.raw<Record<string, FileRequest>>({})
  let requestSequence = 0

  const allLeaves = () => store.tabs.flatMap((tab) => leaves(tab.root))
  const leafById = (leafId: string) => allLeaves().find((leaf) => leaf.id === leafId)
  const leavesOf = (profileId: string) => allLeaves().filter((leaf) => leaf.profileId === profileId)

  function focusedLeaf(): Leaf | null {
    const tab = store.activeTab
    return (tab && findLeaf(tab.root, tab.focusedLeafId)) ?? null
  }

  const nameOf = (profileId: string) => profileName(profile(profileId), profileId)

  /** Where input to a pane goes. */
  function hostLabel(leaf: Leaf): string {
    if (leaf.kind === 'local') return t('workspace.localShell')
    const info = leaf.profileId ? profile(leaf.profileId) : undefined
    return info ? hostAddress(info) : leaf.title
  }

  const connections = createConnections(api, {
    connecting: (id) => announce(t('shell.announce.connecting', { host: nameOf(id) })),
    connected(id) {
      announce(t('shell.announce.connected', { host: nameOf(id) }))
      // A files view that survived a lost connection needs a new SFTP channel.
      if (openedFiles.has(id)) void api.openSftp(id).catch(() => {})
      startWanted(id)
    },
    gone(id, reason) {
      forget(leavesOf(id))
      if (reason === 'lost') store.connectionLost(id)
      else store.disconnected(id)
      options.hostGone?.(id)
      announce(t(`shell.announce.${reason}`, { host: nameOf(id) }))
    },
    failed(id) {
      forget(leavesOf(id))
      announce(t('shell.announce.failed', { host: nameOf(id) }))
    },
    cancelled(id, reason) {
      forget(leavesOf(id))
      announce(t('shell.announce.cancelled', { host: nameOf(id) }))
      if (reason) options.notify?.(reason)
    },
  })

  const statusOf = (profileId: string): HostStatus => connections.get(profileId).status

  function forget(removed: Leaf[]) {
    for (const leaf of removed) {
      wanted.delete(leaf.id)
      pendingCd.delete(leaf.id)
    }
  }

  function startWanted(profileId: string) {
    for (const leaf of leavesOf(profileId)) {
      if (!wanted.has(leaf.id)) continue
      wanted.delete(leaf.id)
      store.start(leaf.id, profileId)
    }
  }

  /**
   * Connects a host, or reuses its connection, and starts the asked-for pane
   * together with every pane that lost its connection. Restored panes the user
   * never asked for stay offline.
   */
  function connectHost(profileId: string, leafId?: string): Promise<boolean> {
    for (const leaf of leavesOf(profileId)) {
      if (leaf.id === leafId || store.runtimeOf(leaf.id).state === 'lost') wanted.add(leaf.id)
    }
    if (statusOf(profileId) === 'connected') {
      startWanted(profileId)
      return Promise.resolve(true)
    }
    return connections.connect(profileId)
  }

  /** Starts, reconnects or reopens a remote pane. */
  function requestLeaf(leafId: string) {
    const leaf = leafById(leafId)
    if (leaf?.profileId) void connectHost(leaf.profileId, leafId)
  }

  // ------------------------------------------------------------ opening

  function place(spec: Parameters<WorkspaceStore['newTab']>[0], placement: Placement): string | null {
    const leafId =
      placement === 'tab' || !store.activeTab ? store.newTab(spec) : store.split(placement, spec)
    if (!leafId) {
      const tab = store.activeTab
      const full = placement !== 'tab' && tab && leaves(tab.root).length >= MAX_LEAVES
      warn(t(full || placement !== 'tab' ? 'shell.limit.panes' : 'shell.limit.tabs'))
    } else {
      view = 'terminal'
    }
    return leafId
  }

  function openLocal(placement: Placement = 'tab'): string | null {
    const locals = allLeaves().filter((leaf) => leaf.kind === 'local')
    const title = getNextTerminalTitle(locals, t('app.localTerminal'))
    return place({ kind: 'local', profileId: null, title }, placement)
  }

  function openHost(profileId: string, placement: Placement = 'tab', directory?: string): string | null {
    const cd = directory === undefined ? undefined : cdCommand(directory)
    if (cd === null) {
      warn(t('shell.unsafePath'))
      return null
    }
    const title = uniqueTitle(nameOf(profileId), leavesOf(profileId).map((leaf) => leaf.title))
    const leafId = place({ kind: 'ssh', profileId, title }, placement)
    if (!leafId) return null
    if (cd) pendingCd.set(leafId, cd)
    requestLeaf(leafId)
    return leafId
  }

  /** Goes to a host's terminal, opening one when it has none. */
  function showHost(profileId: string) {
    const existing = leavesOf(profileId)
    const focused = focusedLeaf()
    const tab = store.activeTab
    const leaf =
      existing.find((item) => item.id === focused?.id) ??
      existing.find((item) => tab && findLeaf(tab.root, item.id)) ??
      existing[0]
    if (!leaf) return void openHost(profileId)
    view = 'terminal'
    store.focus(leaf.id)
    const state = store.runtimeOf(leaf.id).state
    if (state === 'offline' || state === 'lost') requestLeaf(leaf.id)
  }

  /** Another pane for the same target as the focused one. */
  function split(side: Side, leafId?: string) {
    if (leafId) store.focus(leafId)
    const leaf = focusedLeaf()
    if (leaf?.profileId) openHost(leaf.profileId, side)
    else openLocal(side)
  }

  // ------------------------------------------------------------ closing

  function afterClose(removed: Leaf[]) {
    const waiting = new Set(removed.filter((leaf) => wanted.has(leaf.id)).map((leaf) => leaf.profileId!))
    forget(removed)
    for (const profileId of new Set(removed.flatMap((leaf) => (leaf.profileId ? [leaf.profileId] : [])))) {
      const rest = leavesOf(profileId)
      // Closing the pane that asked for a connection abandons the attempt.
      if (waiting.has(profileId) && statusOf(profileId) === 'connecting' && !rest.some((leaf) => wanted.has(leaf.id))) {
        void connections.cancel(profileId)
      } else if (!rest.length && statusOf(profileId) === 'connected') {
        // Transfers, SFTP and forwards may still use it, so it stays up until disconnected.
        announce(t('shell.announce.stillConnected', { host: nameOf(profileId) }))
      }
    }
  }

  function closeLeaf(leafId: string | undefined = focusedLeaf()?.id) {
    const leaf = leafId ? leafById(leafId) : undefined
    if (!leaf) return
    store.closeLeaf(leaf.id)
    afterClose([leaf])
  }

  function closeTab(tabId: string | null = store.activeTabId) {
    const tab = store.tabs.find((item) => item.id === tabId)
    if (!tab) return
    store.closeTab(tab.id)
    afterClose(leaves(tab.root))
  }

  /** Panes of hosts that are already connected start; nothing new connects. */
  function startConnected(tabId: string | null) {
    const tab = store.tabs.find((item) => item.id === tabId)
    for (const leaf of tab ? leaves(tab.root) : []) {
      if (leaf.profileId && statusOf(leaf.profileId) === 'connected') store.start(leaf.id, leaf.profileId)
    }
  }

  // ------------------------------------------------------------ terminals

  function terminalRunning(leafId: string) {
    store.markLive(leafId)
    const command = pendingCd.get(leafId)
    const channelId = store.runtimeOf(leafId).channelId
    if (command && channelId) {
      pendingCd.delete(leafId)
      send(channelId, command)
    }
  }

  function terminalExited(leafId: string, exit: TerminalExit) {
    pendingCd.delete(leafId)
    store.markExited(leafId, exit)
  }

  function terminalFailed(leafId: string) {
    pendingCd.delete(leafId)
    store.markFailed(leafId)
    const profileId = leafById(leafId)?.profileId
    if (!profileId) return
    // The event may have been missed: ask before claiming the connection is fine.
    void api
      .isConnected(profileId)
      .then((alive) => {
        if (!alive) connections.markLost(profileId)
      })
      .catch(() => {})
  }

  /** Snippets reach the focused pane and no other. */
  function sendSnippet(command: string) {
    const leaf = focusedLeaf()
    const channelId = leaf && store.runtimeOf(leaf.id).channelId
    if (channelId) send(channelId, command)
    else warn(t('shell.snippets.noTerminal'))
  }

  // ------------------------------------------------------------ files and tools

  /**
   * The host Files and Tools show: one just asked for while focus has not moved,
   * else the focused pane's, else (for a local pane) the last one asked for.
   */
  function viewHost(): string | null {
    const leaf = focusedLeaf()
    // A chosen host stays through a lost connection, with its view and banner.
    const available =
      shown &&
      (statusOf(shown.host) === 'connected' ||
        openedFiles.has(shown.host) ||
        openedTools.has(shown.host) ||
        !!getBuffer(shown.host))
    if (shown && available && shown.leafId === (leaf?.id ?? null)) return shown.host
    return leaf?.profileId ?? (shown && available ? shown.host : null)
  }

  function choose(host: string) {
    shown = { host, leafId: focusedLeaf()?.id ?? null }
  }

  function setView(next: View) {
    view = next
    // Back in the terminals, the focused pane decides again.
    if (next === 'terminal' && shown) shown = { host: shown.host, leafId: undefined }
  }

  /** Mounts the view for the shown host once it is connected. */
  function keepMounted() {
    const host = viewHost()
    if (!host) return
    const status = statusOf(host)
    if (view === 'files' && status === 'connected') openedFiles.add(host)
    // Tools also open after a loss: forwards that ended are listed there.
    else if (view === 'tools' && (status === 'connected' || status === 'lost')) openedTools.add(host)
  }

  function requestFiles(profileId: string, kind: FileRequest['kind'], path: string) {
    choose(profileId)
    fileRequests = { ...fileRequests, [profileId]: { kind, path, id: ++requestSequence } }
    view = 'files'
  }

  function clearFileRequest(profileId: string) {
    const rest = { ...fileRequests }
    delete rest[profileId]
    fileRequests = rest
  }

  return {
    store,
    connections,
    get view() {
      return view
    },
    set view(next: View) {
      setView(next)
    },
    focusedLeaf,
    hostLabel,
    nameOf,
    statusOf,
    hostLeaves: leavesOf,
    isWanted: (leafId: string) => wanted.has(leafId),
    connectHost,
    requestLeaf,
    disconnect: (profileId: string) => connections.disconnect(profileId),
    cancelConnect: (profileId: string) => connections.cancel(profileId),
    openLocal,
    openHost,
    showHost,
    split,
    closeLeaf,
    closeTab,
    reopenTab() {
      startConnected(store.reopenTab())
    },
    duplicateTab() {
      startConnected(store.duplicateTab())
    },
    terminalRunning,
    terminalExited,
    terminalFailed,
    sendSnippet,
    viewHost,
    keepMounted,
    pickHost: choose,
    /** Shows the Files view of a host, e.g. to get back to unsaved work. */
    showFiles(profileId: string) {
      choose(profileId)
      view = 'files'
    },
    openedFiles,
    openedTools,
    fileRequest: (profileId: string) => fileRequests[profileId] ?? null,
    clearFileRequest,
    // Where the tool panels' actions lead.
    openFile: (profileId: string, path: string) => requestFiles(profileId, 'open', path),
    revealInFiles: (profileId: string, directory: string) => requestFiles(profileId, 'reveal', directory),
    openTerminalAt(profileId: string, directory: string) {
      openHost(profileId, 'tab', directory)
    },
    dispose: () => connections.dispose(),
  }
}

export type Workspace = ReturnType<typeof createWorkspace>
