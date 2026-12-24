<script lang="ts">
  import Sidebar from './Sidebar.svelte'
  import SessionTabBar, { type SessionTabItem } from './SessionTabBar.svelte'
  import TerminalHolder from '../terminal/TerminalHolder.svelte'
  import DualPaneFileBrowser from '../files/DualPaneFileBrowser.svelte'
  import TransferQueue from '../files/TransferQueue.svelte'
  import ToolsPanel from '../tools/ToolsPanel.svelte'
  import StatusBar from './StatusBar.svelte'
  import Icon from '../common/Icon.svelte'
  import NewSessionDialog from '../session/NewSessionDialog.svelte'
  import SettingsDialog from '../settings/SettingsDialog.svelte'
  import Toast from '../common/Toast.svelte'
  import { getTheme, toggleTheme, persistTheme } from '$lib/stores/theme.svelte'
  import { t } from '$lib/utils/i18n'
  import { onDestroy } from 'svelte'
  import { dispatch } from '$lib/commands/registry'
  import { registerAppCommands, type AppHost } from '$lib/commands/app'
  import { registerTerminalCommands } from '$lib/commands/terminal'
  import { installKeyboard } from '$lib/commands/keyboard'
  import { handleMenuEvent } from '$lib/commands/menu'
  import { domFieldActions } from '$lib/commands/menu-fields'
  import { createClosedTabs, cycleTab, focusedTabId, type PaneState } from '$lib/commands/tabs'
  import { commandUi } from '$lib/commands/ui.svelte'
  import { loadInputSettings } from '$lib/commands/boot'
  import { listen } from '@tauri-apps/api/event'
  import * as api from '$lib/api/invoke'
  import { clearSessionCache } from '$lib/utils/toolCache'
  import { getNextTerminalTitle, placeAdjacent } from '$lib/utils/tabs'
  import type { ConnectionPhase, TabState, SavedTab, SessionInfo, SessionFolder } from '$lib/types'

  interface Tab {
    id: string
    sessionId: string
    channelId: string
    title: string
    isLocal?: boolean
  }

  interface SessionWorkspace {
    sessionId: string
    name?: string
    host?: string
    username?: string
    port?: number
    tabs: Tab[]
    activeTabId: string
    activeView: 'terminal' | 'files' | 'tools'
    splitMode: 'none' | 'horizontal' | 'vertical'
    splitActivePane: 'primary' | 'secondary'
    splitActiveTabId: string
    splitRatio: number
    status?: 'connected' | 'reconnecting' | 'disconnected'
  }

class Workspace implements SessionWorkspace {
    sessionId: string
    name = $state<string | undefined>()
    host = $state<string | undefined>()
    username = $state<string | undefined>()
    port = $state<number | undefined>()
    tabs = $state<Tab[]>([])
    activeTabId = $state<string>('')
    activeView = $state<'terminal' | 'files' | 'tools'>('terminal')
    splitMode = $state<'none' | 'horizontal' | 'vertical'>('none')
    splitActivePane = $state<'primary' | 'secondary'>('primary')
    splitActiveTabId = $state<string>('')
    splitRatio = $state<number>(50)
    status = $state<'connected' | 'reconnecting' | 'disconnected'>('connected')

    constructor(sessionId: string, info?: Partial<SessionInfo>) {
      this.sessionId = sessionId
      this.name = info?.name
      this.host = info?.host
      this.username = info?.username
      this.port = info?.port
    }
  }

  /** Where input to this workspace goes, shown before a multiline paste. */
  function workspaceLabel(w: SessionWorkspace): string {
    const where = w.username && w.host ? `${w.username}@${w.host}` : w.host
    return [w.name, where].filter((part, i, all) => part && all.indexOf(part) === i).join(' — ') || t('toolbar.terminal')
  }

  function createWorkspace(sessionId: string, info?: Partial<SessionInfo>): SessionWorkspace {
    return new Workspace(sessionId, info)
  }

  let showSidebar = $state(true)
  let sidebarCollapsed = $state(false)
  let showNewSession = $state(false)
  let targetFolderIdForNewSession = $state<string | null>(null)
  let terminalSnippetsOpen = $state(false)
  let showSettings = $state(false)
  let activeSessionId = $state('')
  let theme = $state(getTheme())
  let restoring = $state(true)
  let showAbout = $state(false)
  let showImport = $state(false)
  let updateStatus = $state('')
  let appVersion = $state('')
  let selectedSessionId = $state('')
  let sidebarSessions = $state<SessionFolder | null>(null)
  let isDragging = $state(false)
  let disconnectedSessionIds = $state<Set<string>>(new Set())
  let reconnectingSessionId = $state<string | null>(null)
  let reconnectError = $state<{ sessionId: string; message: string } | null>(null)
  let reconnectPhase = $state<ConnectionPhase>('resolving')
  let localTabs: Tab[] = $state([])
  let localActiveTabId = $state('')
  let workspaces: Map<string, SessionWorkspace> = $state(new Map())

  $effect(() => {
    if (localTabs.length > 0) {
      if (!localActiveTabId || !localTabs.some((t) => t.id === localActiveTabId)) {
        localActiveTabId = localTabs[localTabs.length - 1].id
      }
    } else {
      localActiveTabId = ''
    }
  })

  let ws = $derived(workspaces.get(activeSessionId) ?? null)

  let tabs = $derived(ws ? ws.tabs : localTabs)
  let activeTabId = $derived(ws ? ws.activeTabId : localActiveTabId)
  let activeView = $derived(ws ? ws.activeView : 'terminal')
  let splitMode = $derived(ws ? ws.splitMode : 'none')
  let splitActivePane = $derived(ws ? ws.splitActivePane : 'primary')
  let splitActiveTabId = $derived(ws ? ws.splitActiveTabId : '')
  let splitRatio = $derived(ws ? ws.splitRatio : 50)

  let connectedSessionIds = $derived(
    [...workspaces.keys()].filter((id) => id !== '__local__' && !disconnectedSessionIds.has(id))
  )

  let sessionTabItems = $derived<SessionTabItem[]>([
    ...Array.from(workspaces.values()).map((w) => {
      const isDisconnected = disconnectedSessionIds.has(w.sessionId)
      const isReconnecting = reconnectingSessionId === w.sessionId
      return {
        id: w.sessionId,
        title: w.name || w.host || `Session`,
        subtitle: w.username && w.host ? `${w.username}@${w.host}` : (w.host ? `${w.host}:${w.port ?? 22}` : undefined),
        status: isReconnecting ? ('reconnecting' as const) : (isDisconnected ? ('disconnected' as const) : ('connected' as const)),
        isLocal: false,
      }
    }),
    ...(localTabs.length > 0 ? [{
      id: '__local__',
      title: t('app.localTerminal'),
      status: 'connected' as const,
      isLocal: true,
    }] : [])
  ])

  function updateWorkspace(sessionId: string, updater: (ws: SessionWorkspace) => void) {
    const existing = workspaces.get(sessionId)
    if (existing) {
      updater(existing)
      workspaces = new Map(workspaces)
    }
  }

  function setActiveView(view: 'terminal' | 'files' | 'tools') {
    if (ws) {
      updateWorkspace(activeSessionId, (w) => { w.activeView = view })
    }
  }

  function setActiveTabId(tabId: string) {
    if (ws) {
      updateWorkspace(activeSessionId, (w) => { w.activeTabId = tabId })
    }
  }

  function setSplitMode(mode: 'none' | 'horizontal' | 'vertical') {
    if (!activeSessionId || activeSessionId === '__local__') return
    updateWorkspace(activeSessionId, (w) => {
      if (mode === 'none' && w.splitMode !== 'none') {
        if (w.activeTabId && w.splitActiveTabId && w.activeTabId !== w.splitActiveTabId) {
          w.tabs = placeAdjacent(w.tabs, w.activeTabId, w.splitActiveTabId)
        }
        if (w.splitActivePane === 'secondary' && w.splitActiveTabId) {
          w.activeTabId = w.splitActiveTabId
        }
      }
      w.splitMode = mode
    })
  }

  function setSplitActivePane(pane: 'primary' | 'secondary') {
    if (ws) {
      updateWorkspace(activeSessionId, (w) => { w.splitActivePane = pane })
    }
  }

  function setSplitRatio(ratio: number) {
    if (ws) {
      updateWorkspace(activeSessionId, (w) => { w.splitRatio = ratio })
    }
  }

  async function restoreTabState() {
    try {
      const state = await api.loadTabState()
      if (state?.tabs?.length) {
        for (const st of state.tabs) {
          if (st.is_local) {
            localTabs.push({
              id: crypto.randomUUID(),
              sessionId: st.session_id,
              channelId: st.channel_id,
              title: st.title,
              isLocal: true,
            })
          } else if (st.session_id) {
            try {
              const connected = await api.sshIsConnected(st.session_id)
              if (connected) {
                let workspace = workspaces.get(st.session_id)
                if (!workspace) {
                  workspace = createWorkspace(st.session_id)
                  workspaces.set(st.session_id, workspace)
                }
                workspace.tabs.push({
                  id: crypto.randomUUID(),
                  sessionId: st.session_id,
                  channelId: crypto.randomUUID(),
                  title: st.title,
                })
                if (!workspace.activeTabId) {
                  workspace.activeTabId = workspace.tabs[workspace.tabs.length - 1].id
                }
              }
            } catch {
              // session not connected, skip
            }
          }
        }
        workspaces = new Map(workspaces)
        localTabs = [...localTabs]
        if (state.active_tab_id) {
          for (const [sid, workspace] of workspaces) {
            if (workspace.tabs.some((t) => t.sessionId === state.active_tab_id)) {
              activeSessionId = sid
              break
            }
          }
        }
        if (!activeSessionId && workspaces.size > 0) {
          activeSessionId = workspaces.keys().next().value ?? ''
        }
      }
    } catch {
      // ignore restore errors
    }
    restoring = false
  }

  restoreTabState()

  async function persistTabState() {
    if (restoring) return
    try {
      const allTabs: SavedTab[] = [
        ...localTabs.map((tab) => ({
          session_id: tab.sessionId,
          channel_id: tab.channelId,
          title: tab.title,
          is_local: true,
        })),
        ...[...workspaces.values()].flatMap((w) =>
          w.tabs.map((tab) => ({
            session_id: tab.sessionId,
            channel_id: tab.channelId,
            title: tab.title,
            is_local: false,
          }))
        ),
      ]
      await api.saveTabState({ tabs: allTabs, active_tab_id: activeSessionId || null })
    } catch {
      // ignore save errors
    }
  }

  function handleConnect(sessionId: string, name: string) {
    disconnectedSessionIds.delete(sessionId)
    disconnectedSessionIds = new Set(disconnectedSessionIds)
    let workspace = workspaces.get(sessionId)
    if (!workspace) {
      let info: SessionInfo | null = null
      if (sidebarSessions) {
        info = findSessionInTree(sidebarSessions, sessionId)
      }
      workspace = createWorkspace(sessionId, info ?? { name })
      if (!workspace.name) workspace.name = name
      workspaces.set(sessionId, workspace)
    } else {
      workspace.status = 'connected'
    }
    if (workspace.tabs.length === 0) {
      const channelId = crypto.randomUUID()
      const tabId = crypto.randomUUID()
      workspace.tabs = [{ id: tabId, sessionId, channelId, title: workspace.name || 'Terminal 1' }]
      workspace.activeTabId = tabId
    }
    workspace.activeView = 'terminal'
    activeSessionId = sessionId
    workspaces = new Map(workspaces)
    api.updateTrayTooltip()
  }

  function handleSessionSelect(sessionId: string) {
    if (workspaces.has(sessionId)) {
      activeSessionId = sessionId
      selectedSessionId = sessionId
    }
  }

  async function handleDisconnectSession(sessionId: string) {
    try {
      await api.sshDisconnect(sessionId)
    } catch {
      // session may already be disconnected
    }
    clearSessionCache(sessionId)
    disconnectedSessionIds.delete(sessionId)
    disconnectedSessionIds = new Set(disconnectedSessionIds)
    workspaces.delete(sessionId)
    workspaces = new Map(workspaces)
    if (activeSessionId === sessionId) {
      activeSessionId = workspaces.size > 0 ? workspaces.keys().next().value ?? '' : (localTabs.length > 0 ? '__local__' : '')
    }
    api.updateTrayTooltip()
  }

  function handleSessionDisconnect(sessionId: string) {
    clearSessionCache(sessionId)
    disconnectedSessionIds.add(sessionId)
    disconnectedSessionIds = new Set(disconnectedSessionIds)
    const targetWs = workspaces.get(sessionId)
    if (targetWs) {
      targetWs.status = 'disconnected'
      workspaces = new Map(workspaces)
    }
  }

  function handleCloseSessionTab(sessionId: string) {
    if (sessionId === '__local__') {
      localTabs = []
      if (activeSessionId === '__local__') {
        activeSessionId = workspaces.size > 0 ? workspaces.keys().next().value ?? '' : ''
      }
    } else {
      handleDisconnectSession(sessionId)
    }
  }

  async function handleReconnectSession(sessionId: string) {
    if (reconnectingSessionId) return
    reconnectingSessionId = sessionId
    reconnectError = null
    reconnectPhase = 'resolving'
    try {
      await api.sshConnect(sessionId, undefined, undefined, (phase) => { reconnectPhase = phase })
      clearSessionCache(sessionId)
      disconnectedSessionIds.delete(sessionId)
      disconnectedSessionIds = new Set(disconnectedSessionIds)
      const targetWs = workspaces.get(sessionId)
      if (targetWs) {
        targetWs.status = 'connected'
        workspaces = new Map(workspaces)
      }
    } catch (e) {
      reconnectError = { sessionId, message: String(e) }
    } finally {
      reconnectingSessionId = null
    }
  }

  function toggleSidebar() {
    showSidebar = !showSidebar
  }

  function handleToggleTheme() {
    toggleTheme()
    theme = getTheme()
    persistTheme(theme)
  }

  function openLocalTerminal() {
    const channelId = crypto.randomUUID()
    const tabId = crypto.randomUUID()
    const title = getNextTerminalTitle(localTabs, t('app.localTerminal') || 'Local Terminal')
    localTabs = [...localTabs, { id: tabId, sessionId: '', channelId, title, isLocal: true }]
    localActiveTabId = tabId
    activeSessionId = '__local__'
  }

  function openNewTerminal() {
    if (!activeSessionId || activeSessionId === '__local__') {
      openLocalTerminal()
      return
    }
    const targetWs = workspaces.get(activeSessionId)
    if (!targetWs) return
    const channelId = crypto.randomUUID()
    const tabId = crypto.randomUUID()
    const title = getNextTerminalTitle(targetWs.tabs, 'Terminal')
    const newTab: Tab = { id: tabId, sessionId: activeSessionId, channelId, title }

    updateWorkspace(activeSessionId, (w) => {
      w.tabs = [...w.tabs, newTab]
      if (w.splitMode !== 'none' && w.splitActivePane === 'secondary') {
        w.splitActiveTabId = tabId
      } else {
        w.activeTabId = tabId
      }
      w.activeView = 'terminal'
    })
  }

  function activateSplitMode(mode: 'vertical' | 'horizontal') {
    if (!activeSessionId || activeSessionId === '__local__') return
    const targetWs = workspaces.get(activeSessionId)
    if (!targetWs) return

    updateWorkspace(activeSessionId, (w) => {
      w.splitMode = mode

      if (w.tabs.length === 0) {
        const tab1Id = crypto.randomUUID()
        const tab2Id = crypto.randomUUID()
        const tab1: Tab = { id: tab1Id, sessionId: activeSessionId, channelId: crypto.randomUUID(), title: getNextTerminalTitle([]) }
        const tab2: Tab = { id: tab2Id, sessionId: activeSessionId, channelId: crypto.randomUUID(), title: getNextTerminalTitle([tab1]) }
        w.tabs = [tab1, tab2]
        w.activeTabId = tab1Id
        w.splitActiveTabId = tab2Id
        w.splitActivePane = 'secondary'
        return
      }

      if (w.tabs.length === 1) {
        const tab2Id = crypto.randomUUID()
        const tab2: Tab = { id: tab2Id, sessionId: activeSessionId, channelId: crypto.randomUUID(), title: getNextTerminalTitle(w.tabs) }
        w.tabs = [...w.tabs, tab2]
        w.splitActiveTabId = tab2Id
        w.splitActivePane = 'secondary'
        return
      }

      const validSecondary = w.tabs.find((t) => t.id === w.splitActiveTabId && t.id !== w.activeTabId)
      if (!validSecondary) {
        const other = w.tabs.find((t) => t.id !== w.activeTabId)
        if (other) {
          w.splitActiveTabId = other.id
        }
      }
      w.splitActivePane = 'secondary'
    })
  }

  const closedTabs = createClosedTabs()
  const workspaceExists = (id: string) => id === '__local__' || workspaces.has(id)

  function closeTerminalTab(sessionId: string, tabId: string) {
    const closing = (sessionId === '__local__' ? localTabs : workspaces.get(sessionId)?.tabs)
      ?.find((tab) => tab.id === tabId)
    if (closing) closedTabs.push({ sessionId, title: closing.title })

    if (sessionId === '__local__') {
      localTabs = localTabs.filter((t) => t.id !== tabId)
      if (localActiveTabId === tabId) {
        localActiveTabId = localTabs.length > 0 ? localTabs[localTabs.length - 1].id : ''
      }
      if (localTabs.length === 0 && activeSessionId === '__local__') {
        activeSessionId = workspaces.keys().next().value ?? ''
      }
      return
    }

    updateWorkspace(sessionId, (w) => {
      const isPrimary = w.activeTabId === tabId
      const isSecondary = w.splitActiveTabId === tabId
      w.tabs = w.tabs.filter((t) => t.id !== tabId)

      if (w.splitMode !== 'none') {
        if (w.tabs.length < 2) {
          w.splitMode = 'none'
          w.activeTabId = w.tabs[0]?.id ?? ''
          w.splitActiveTabId = ''
        } else {
          if (isPrimary) {
            const next = w.tabs.find((t) => t.id !== w.splitActiveTabId)
            w.activeTabId = next?.id ?? ''
          }
          if (isSecondary) {
            const next = w.tabs.find((t) => t.id !== w.activeTabId)
            w.splitActiveTabId = next?.id ?? ''
          }
        }
      } else {
        if (isPrimary) {
          w.activeTabId = w.tabs.length > 0 ? w.tabs[w.tabs.length - 1].id : ''
        }
      }
    })
  }

  function findSessionInTree(folder: SessionFolder, id: string): SessionInfo | null {
    for (const item of folder.items) {
      if (item.id === id) return item
    }
    for (const sub of folder.folders) {
      const found = findSessionInTree(sub, id)
      if (found) return found
    }
    return null
  }

  // The local workspace has no split, so it only needs the selection fields.
  const localPane: PaneState = {
    get tabs() { return localTabs },
    get activeTabId() { return localActiveTabId },
    set activeTabId(id) { localActiveTabId = id },
    splitMode: 'none',
    splitActivePane: 'primary',
    splitActiveTabId: '',
  }

  function activePane(): PaneState | null {
    return activeSessionId === '__local__' ? localPane : ws
  }

  function reopenTab() {
    const closed = closedTabs.pop(workspaceExists)
    if (!closed) return
    if (closed.sessionId === '__local__') {
      openLocalTerminal()
      return
    }
    activeSessionId = closed.sessionId
    openNewTerminal()
  }

  function selectWorkspace(id: string) {
    activeSessionId = id
    if (id !== '__local__') selectedSessionId = id
  }

  async function openAbout() {
    try {
      appVersion = await api.getAppVersion()
    } catch {
      appVersion = 'unknown'
    }
    showAbout = true
  }

  async function checkForUpdates() {
    updateStatus = t('about.checking')
    try {
      const result = await api.checkForUpdates()
      if (result?.has_update) {
        updateStatus = t('about.updateAvailable', { version: result.version ?? '' })
      } else {
        updateStatus = t('about.upToDate')
      }
    } catch {
      updateStatus = t('about.updateFailed')
    }
  }

  const host: AppHost = {
    hasRemoteWorkspace: () => !!ws,
    newLocalTab: openLocalTerminal,
    newSshTab: openNewTerminal,
    tabCount: () => activePane()?.tabs.length ?? 0,
    cycleTab: (step) => {
      const pane = activePane()
      if (!pane) return
      cycleTab(pane, step)
      workspaces = new Map(workspaces)
    },
    closeActiveTab: () => {
      const pane = activePane()
      if (pane) closeTerminalTab(activeSessionId, focusedTabId(pane))
    },
    canReopenTab: () => closedTabs.has(workspaceExists),
    reopenTab,
    workspaceCount: () => sessionTabItems.length,
    selectWorkspace: (index) => selectWorkspace(sessionTabItems[index].id),
    splitMode: () => ws?.splitMode ?? 'none',
    split: (mode) => {
      if (mode === 'none') setSplitMode('none')
      else {
        setActiveView('terminal')
        activateSplitMode(mode)
      }
    },
    focusedPane: () => ws?.splitActivePane ?? 'primary',
    focusPane: setSplitActivePane,
    resizeSplit: (delta) =>
      setSplitRatio(delta === 'equal' ? 50 : Math.max(20, Math.min(80, (ws?.splitRatio ?? 50) + delta))),
    view: () => ws?.activeView ?? 'terminal',
    showView: setActiveView,
    toggleSidebar,
    toggleSnippets: () => (terminalSnippetsOpen = !terminalSnippetsOpen),
    toggleTheme: handleToggleTheme,
    openPalette: () => (commandUi.paletteOpen = true),
    toggleSettings: () => (showSettings = !showSettings),
    newSession: () => {
      targetFolderIdForNewSession = null
      showNewSession = true
    },
    importSessions: () => {
      // The import dialog lives in the sidebar.
      showSidebar = true
      showImport = true
    },
    toggleFullscreen: () => {
      if (document.fullscreenElement) document.exitFullscreen()
      else document.documentElement.requestFullscreen()
    },
    quit: () => window.close(),
    showAbout: openAbout,
    checkUpdates: checkForUpdates,
  }

  const unregisterCommands = [registerAppCommands(host), registerTerminalCommands()]
  onDestroy(() => unregisterCommands.forEach((unregister) => unregister()))
  loadInputSettings()

  $effect(() => {
    void activeSessionId
    void workspaces
    persistTabState()
  })

  $effect(() =>
    installKeyboard({
      activeContext: () => ws?.activeView ?? 'terminal',
      onChord: (prefix) => (commandUi.chord = prefix),
    }),
  )

  $effect(() => {
    const unlisten = listen<string>('menu-event', (event) => handleMenuEvent(event.payload, domFieldActions))
    return () => {
      unlisten.then((fn) => fn())
    }
  })
</script>

  <div class="app-shell" role="application" aria-label={t('app.title')}>
  {#if showSidebar}
    <aside class="sidebar" class:collapsed={sidebarCollapsed} role="navigation" aria-label={t('sidebar.sessionList')}>
      <Sidebar
        onConnect={handleConnect}
        onDisconnect={handleDisconnectSession}
        onNewSession={(folderId) => { targetFolderIdForNewSession = folderId ?? null; showNewSession = true }}
        onSessionSelect={handleSessionSelect}
        bind:showImport
        bind:selectedSessionId
        bind:sessions={sidebarSessions}
        tabs={[...localTabs, ...[...workspaces.values()].flatMap((w) => w.tabs)]}
        {connectedSessionIds}
        {disconnectedSessionIds}
        collapsed={sidebarCollapsed}
      />
    </aside>
  {/if}
  <main class="content" role="main">
    <SessionTabBar
      sessions={sessionTabItems}
      {activeSessionId}
      onSelectSession={selectWorkspace}
      onCloseSession={handleCloseSessionTab}
      onNewSession={() => dispatch('app.newSession', 'toolbar')}
      onOpenLocalTerminal={() => dispatch('tab.newLocal', 'toolbar')}
    />
    <div class="toolbar" role="toolbar" aria-label={t('toolbar.mainToolbar')}>
      <button
        class="toolbar-btn"
        onclick={() => { sidebarCollapsed = !sidebarCollapsed }}
        aria-label={sidebarCollapsed ? t('toolbar.expandSidebar') : t('toolbar.collapseSidebar')}
        title={sidebarCollapsed ? t('toolbar.expandSidebar') : t('toolbar.collapseSidebar')}
      >
        <Icon name={sidebarCollapsed ? 'chevron-right' : 'chevron-left'} size={13} />
      </button>
      <button class="toolbar-btn" onclick={() => dispatch('app.newSession', 'toolbar')} aria-label={t('toolbar.newSession')}>{t('toolbar.newSession')}</button>
      {#if activeSessionId && activeSessionId !== '__local__'}
        <div class="toolbar-separator" role="separator"></div>
        <button class="toolbar-btn" class:active={activeView === 'terminal'} onclick={() => dispatch('view.terminal', 'toolbar')} aria-pressed={activeView === 'terminal'}>{t('toolbar.terminal')}</button>
        <button class="toolbar-btn" class:active={activeView === 'files'} onclick={() => dispatch('view.files', 'toolbar')} aria-pressed={activeView === 'files'}>{t('toolbar.files')}</button>
        <button class="toolbar-btn" class:active={activeView === 'tools'} onclick={() => dispatch('view.tools', 'toolbar')} aria-pressed={activeView === 'tools'}>{t('toolbar.tools')}</button>
      {/if}
      <div class="toolbar-spacer"></div>
      {#if updateStatus}
        <span class="update-status">{updateStatus}</span>
      {/if}
      <button class="toolbar-btn theme-toggle" onclick={() => dispatch('app.toggleTheme', 'toolbar')} title={t('toolbar.toggleTheme')} aria-label={theme === 'dark' ? t('toolbar.switchToLight') : t('toolbar.switchToDark')}>
        {theme === 'dark' ? '\u2600' : '\u263E'}
      </button>
      <button class="toolbar-btn" onclick={() => dispatch('app.settings', 'toolbar')} aria-label={t('toolbar.openSettings')}>{t('toolbar.settings')}</button>
    </div>

    {#if workspaces.size === 0 && localTabs.length === 0}
      <div class="empty-state" role="status">
        <p>{t('app.noActiveSession')}</p>
        <p class="hint">{t('app.connectHint')}</p>
      </div>
    {:else}
      {#each Array.from(workspaces.values()) as workspace (workspace.sessionId)}
        <div class="session-workspace" class:hidden={activeSessionId !== workspace.sessionId}>
          {#if disconnectedSessionIds.has(workspace.sessionId)}
            <div class="disconnect-banner" role="alert">
              <div class="disconnect-banner-content">
                <span class="disconnect-icon">&#9888;</span>
                <div class="disconnect-message">
                  <strong>{t('sessionTab.disconnected')}</strong>
                  {#if reconnectError?.sessionId === workspace.sessionId}
                    <span class="disconnect-detail"> — {reconnectError.message}</span>
                  {/if}
                </div>
              </div>
              <div class="disconnect-banner-actions">
                <button
                  class="reconnect-btn"
                  disabled={reconnectingSessionId !== null}
                  onclick={() => handleReconnectSession(workspace.sessionId)}
                >
                  {reconnectingSessionId === workspace.sessionId ? t(`connectionPhase.${reconnectPhase}`) : t('sessionTab.reconnect')}
                </button>
                <button
                  class="disconnect-close-btn"
                  onclick={() => handleDisconnectSession(workspace.sessionId)}
                >
                  {t('sessionTab.closeSession')}
                </button>
              </div>
            </div>
          {/if}

          <div class="main-views">
            <div class="view terminal-view" class:hidden={workspace.activeView !== 'terminal'} role="tabpanel" aria-label={t('toolbar.terminal')}>
              {#if workspace.tabs.length === 0}
                <div class="empty-terminal-state">
                  <div class="empty-terminal-icon">&gt;_</div>
                  <h3>{t('sessionTab.noTerminals')}</h3>
                  <button class="primary-btn" onclick={() => dispatch('tab.newSsh', 'toolbar')}>
                    + {t('sessionTab.openTerminal')}
                  </button>
                </div>
              {:else}
                <div class="terminal-controls">
                  <button class="new-terminal-btn" onclick={() => dispatch('tab.newSsh', 'toolbar')} title={t('terminal.newTerminal')} aria-label="New terminal tab">+</button>
                  <div class="split-group">
                    <button class="split-btn" class:active={workspace.splitMode === 'none'} onclick={() => dispatch('pane.close', 'toolbar')} title={t('terminal.noSplit')} aria-label="No split">
                      <Icon name="split-none" size={13} />
                    </button>
                    <button class="split-btn" class:active={workspace.splitMode === 'vertical'} onclick={() => dispatch('pane.splitRight', 'toolbar')} title={t('terminal.splitVertical')} aria-label="Split vertical">
                      <Icon name="split-v" size={13} />
                    </button>
                    <button class="split-btn" class:active={workspace.splitMode === 'horizontal'} onclick={() => dispatch('pane.splitDown', 'toolbar')} title={t('terminal.splitHorizontal')} aria-label="Split horizontal">
                      <Icon name="split-h" size={13} />
                    </button>
                  </div>
                  <button
                    class="split-btn snippets-btn"
                    class:active={terminalSnippetsOpen}
                    onclick={() => dispatch('view.snippets', 'toolbar')}
                    title={t('terminal.snippets')}
                    aria-label={t('terminal.snippets')}
                  >
                    <Icon name="code" size={13} />
                    <span class="snippets-label">{t('terminal.snippets')}</span>
                  </button>
                </div>
                <TerminalHolder
                  targetLabel={workspaceLabel(workspace)}
                  bind:tabs={workspace.tabs}
                  bind:activeTabId={workspace.activeTabId}
                  splitMode={workspace.splitMode}
                  bind:splitActivePane={workspace.splitActivePane}
                  bind:splitActiveTabId={workspace.splitActiveTabId}
                  bind:splitRatio={workspace.splitRatio}
                  isSessionActive={activeSessionId === workspace.sessionId && workspace.activeView === 'terminal'}
                  bind:showSnippets={terminalSnippetsOpen}
                  onSessionDisconnect={handleSessionDisconnect}
                  onCloseTab={(tabId) => closeTerminalTab(workspace.sessionId, tabId)}
                  onSelectTab={(tabId) => {
                    workspace.activeTabId = tabId
                    updateWorkspace(workspace.sessionId, (w) => { w.activeTabId = tabId })
                  }}
                />
              {/if}
            </div>
            <div class="view" class:hidden={workspace.activeView !== 'files'} role="tabpanel" aria-label={t('toolbar.fileBrowser')}>
              <div class="files-layout">
                <DualPaneFileBrowser sessionId={workspace.sessionId} />
                <TransferQueue />
              </div>
            </div>
            <div class="view" class:hidden={workspace.activeView !== 'tools'} role="tabpanel" aria-label={t('toolbar.tools')}>
              <ToolsPanel
                sessionId={workspace.sessionId}
                hostLabel={workspace.host ? `${workspace.name} · ${workspace.host}` : (workspace.name ?? '')}
                isVisible={activeSessionId === workspace.sessionId && workspace.activeView === 'tools'}
                isConnected={!disconnectedSessionIds.has(workspace.sessionId)}
              />
            </div>
          </div>
        </div>
      {/each}

      {#if localTabs.length > 0}
        <div class="session-workspace" class:hidden={activeSessionId !== '__local__'}>
          <div class="main-views">
            <div class="view terminal-view" role="tabpanel" aria-label={t('toolbar.terminal')}>
              <div class="terminal-controls">
                <button class="new-terminal-btn" onclick={() => dispatch('tab.newLocal', 'toolbar')} title={t('terminal.newTerminal')} aria-label="New terminal tab">+</button>
                <div class="toolbar-spacer"></div>
                <button
                  class="split-btn snippets-btn"
                  class:active={terminalSnippetsOpen}
                  onclick={() => dispatch('view.snippets', 'toolbar')}
                  title={t('terminal.snippets')}
                  aria-label={t('terminal.snippets')}
                >
                  <Icon name="code" size={13} />
                  <span class="snippets-label">{t('terminal.snippets')}</span>
                </button>
              </div>
              <TerminalHolder
                targetLabel={t('keys.terminal.localShell')}
                bind:tabs={localTabs}
                bind:activeTabId={localActiveTabId}
                isSessionActive={activeSessionId === '__local__'}
                bind:showSnippets={terminalSnippetsOpen}
                onSessionDisconnect={handleSessionDisconnect}
                onCloseTab={(tabId) => closeTerminalTab('__local__', tabId)}
                onSelectTab={(tabId) => {
                  localActiveTabId = tabId
                }}
              />
            </div>
          </div>
        </div>
      {/if}
    {/if}
    <StatusBar
      activeSession={workspaces.get(activeSessionId) ? {
        name: workspaces.get(activeSessionId)?.name,
        host: workspaces.get(activeSessionId)?.host,
        user: workspaces.get(activeSessionId)?.username,
        port: workspaces.get(activeSessionId)?.port,
      } : null}
      {activeSessionId}
      {activeView}
    />
  </main>
</div>

{#if showNewSession}
  <NewSessionDialog
    initialFolderId={targetFolderIdForNewSession}
    onclose={() => { showNewSession = false; targetFolderIdForNewSession = null }}
  />
{/if}

<SettingsDialog bind:open={showSettings} />

<Toast />

{#if showAbout}
  <div class="backdrop" onclick={(e) => { if (e.target === e.currentTarget) showAbout = false }} onkeydown={(e) => { if (e.key === 'Escape') showAbout = false }} role="dialog" aria-modal="true" aria-label={t('about.title')} tabindex={-1}>
    <div class="about-dialog" role="document">
      <div class="about-header">
        <h3>{t('about.title')}</h3>
        <button class="close-btn" onclick={() => (showAbout = false)} aria-label={t('common.close')}>x</button>
      </div>
      <div class="about-body">
        <p class="about-name">SlopSSH</p>
        <p class="about-version">{t('about.version')}: {appVersion}</p>
        <p class="about-desc">{t('about.description')}</p>
      </div>
      <div class="about-actions">
        <button class="save-btn" onclick={async () => { updateStatus = t('about.checking'); try { const r = await api.checkForUpdates(); updateStatus = r?.has_update ? t('about.updateAvailable', { version: r.version ?? '' }) : t('about.upToDate') } catch { updateStatus = t('about.updateFailed') } }}>{t('about.checkUpdates')}</button>
        <button class="cancel-btn" onclick={() => (showAbout = false)}>{t('common.close')}</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .app-shell {
    display: flex;
    height: 100vh;
    overflow: hidden;
    background: var(--bg-primary);
    color: var(--text-primary);
  }

  .sidebar {
    width: 260px;
    min-width: 48px;
    border-right: 1px solid var(--border-primary);
    overflow-y: auto;
    overflow-x: hidden;
    background: var(--bg-secondary);
    flex-shrink: 0;
    transition: width 0.2s ease;
  }

  .sidebar.collapsed {
    width: 48px;
  }

  .content {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .toolbar {
    display: flex;
    gap: 4px;
    padding: 4px 8px;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    flex-shrink: 0;
    align-items: center;
  }

  .toolbar-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 4px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
    font-family: inherit;
    transition: background 0.15s, color 0.15s;
  }

  .toolbar-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .toolbar-btn.active {
    background: var(--accent-bg);
    border-color: var(--accent);
    color: var(--accent-text);
  }

  .theme-toggle {
    font-size: 14px;
    padding: 4px 8px;
  }

  .toolbar-separator {
    width: 1px;
    height: 20px;
    background: var(--border-primary);
    margin: 0 4px;
  }

  .toolbar-spacer {
    flex: 1;
  }

  .main-views {
    flex: 1;
    overflow: hidden;
    position: relative;
  }

  .view {
    position: absolute;
    inset: 0;
  }

  /* The holder takes what the controls leave; a percentage height would overflow. */
  .terminal-view {
    display: flex;
    flex-direction: column;
  }

  .view.hidden {
    display: none;
  }

  .terminal-controls {
    display: flex;
    gap: 2px;
    padding: 4px 8px;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    flex-shrink: 0;
    align-items: center;
  }

  .new-terminal-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--success);
    width: 26px;
    height: 26px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 16px;
    font-weight: 600;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    margin-right: 6px;
    transition: background 0.15s, color 0.15s;
  }

  .new-terminal-btn:hover {
    background: var(--success);
    color: var(--text-inverse);
    border-color: var(--success);
  }

  .split-group {
    display: flex;
    gap: 2px;
  }

  .split-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-tertiary);
    width: 26px;
    height: 26px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 14px;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    transition: background 0.15s, color 0.15s;
  }

  .split-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .split-btn.active {
    background: var(--accent-bg);
    border-color: var(--accent);
    color: var(--accent);
  }

  .snippets-btn {
    width: auto;
    padding: 0 8px;
    gap: 4px;
    font-size: 11px;
    font-weight: 500;
    margin-left: 6px;
  }

  .snippets-label {
    display: inline;
    font-size: 11px;
  }

  .session-workspace {
    display: flex;
    flex-direction: column;
    flex: 1;
    overflow: hidden;
    min-height: 0;
  }

  .session-workspace.hidden {
    display: none;
  }

  .files-layout {
    display: flex;
    flex-direction: column;
    height: 100%;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 100%;
    color: var(--text-secondary);
    gap: 8px;
  }

  .empty-state p {
    margin: 0;
    font-size: 14px;
  }

  .hint {
    font-size: 12px !important;
    color: var(--text-tertiary);
  }

  .update-status {
    font-size: 11px;
    color: var(--text-tertiary);
    padding: 2px 8px;
    background: var(--bg-hover);
    border-radius: 4px;
  }

  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1000;
  }

  .about-dialog {
    background: var(--bg-tertiary);
    border: 1px solid var(--border-primary);
    border-radius: 8px;
    width: 360px;
    display: flex;
    flex-direction: column;
    box-shadow: var(--shadow-lg);
  }

  .about-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 12px 16px;
    border-bottom: 1px solid var(--border-primary);
  }

  .about-header h3 {
    margin: 0;
    font-size: 14px;
    color: var(--text-primary);
  }

  .close-btn {
    background: none;
    border: none;
    color: var(--text-tertiary);
    cursor: pointer;
    font-size: 14px;
    padding: 4px 8px;
    border-radius: 4px;
  }

  .close-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .about-body {
    padding: 24px 16px;
    text-align: center;
  }

  .about-name {
    font-size: 18px;
    font-weight: 600;
    color: var(--text-primary);
    margin: 0 0 8px 0;
  }

  .about-version {
    font-size: 12px;
    color: var(--text-secondary);
    margin: 0 0 12px 0;
  }

  .about-desc {
    font-size: 12px;
    color: var(--text-tertiary);
    margin: 0;
  }

  .about-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--border-primary);
  }

  .save-btn {
    background: var(--accent);
    border: none;
    color: var(--text-inverse);
    padding: 6px 20px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .save-btn:hover {
    background: var(--accent-hover);
  }

  .cancel-btn {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
    padding: 6px 20px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .cancel-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  /* Disconnect banner */
  .disconnect-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 16px;
    background: rgba(239, 68, 68, 0.15);
    border-bottom: 1px solid rgba(239, 68, 68, 0.3);
    color: #fca5a5;
    font-size: 13px;
    flex-shrink: 0;
  }

  .disconnect-banner-content {
    display: flex;
    align-items: center;
    gap: 8px;
    overflow: hidden;
  }

  .disconnect-icon {
    color: #ef4444;
    font-size: 16px;
  }

  .disconnect-detail {
    opacity: 0.85;
    font-size: 12px;
  }

  .disconnect-banner-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .reconnect-btn {
    background: #ef4444;
    color: #ffffff;
    border: none;
    border-radius: 4px;
    padding: 4px 12px;
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: background 0.15s ease;
  }

  .reconnect-btn:hover:not(:disabled) {
    background: #dc2626;
  }

  .reconnect-btn:disabled {
    opacity: 0.6;
    cursor: wait;
  }

  .disconnect-close-btn {
    background: transparent;
    border: 1px solid rgba(239, 68, 68, 0.4);
    color: #fca5a5;
    border-radius: 4px;
    padding: 4px 10px;
    font-size: 12px;
    cursor: pointer;
  }

  .disconnect-close-btn:hover {
    background: rgba(239, 68, 68, 0.2);
  }

  /* Empty terminal state inside active workspace */
  .empty-terminal-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    flex: 1;
    height: 100%;
    gap: 16px;
    color: var(--text-muted, #64748b);
  }

  .empty-terminal-icon {
    font-family: monospace;
    font-size: 42px;
    font-weight: bold;
    color: var(--text-secondary, #94a3b8);
    opacity: 0.4;
  }

  .empty-terminal-state h3 {
    margin: 0;
    font-size: 14px;
    font-weight: 500;
    color: var(--text-secondary, #94a3b8);
  }

  .primary-btn {
    background: var(--accent, #6366f1);
    color: #ffffff;
    border: none;
    border-radius: 6px;
    padding: 8px 16px;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    transition: opacity 0.15s ease;
  }

  .primary-btn:hover {
    opacity: 0.9;
  }
</style>
