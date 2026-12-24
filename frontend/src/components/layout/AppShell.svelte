<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import { MediaQuery } from 'svelte/reactivity'
  import { listen } from '@tauri-apps/api/event'
  import SessionRail from './SessionRail.svelte'
  import TabStrip from './TabStrip.svelte'
  import StatusBar from './StatusBar.svelte'
  import SplitView from '../workspace/SplitView.svelte'
  import TerminalPane from '../workspace/TerminalPane.svelte'
  import EmptyState from '../workspace/EmptyState.svelte'
  import HostViews from '../workspace/HostViews.svelte'
  import SnippetPanel from '../terminal/SnippetPanel.svelte'
  import PaneMenu from '../workspace/PaneMenu.svelte'
  import SessionDialogs from './SessionDialogs.svelte'
  import ConnectionAttempts from '../session/ConnectionAttempts.svelte'
  import { leaves } from '$lib/workspace/tree'
  import ConfirmDialog from '../common/ConfirmDialog.svelte'
  import AboutDialog from '../common/AboutDialog.svelte'
  import QuitDialog from '../common/QuitDialog.svelte'
  import Toast from '../common/Toast.svelte'
  import SettingsDialog from '../settings/SettingsDialog.svelte'
  import * as api from '$lib/api/invoke'
  import type { SessionInfo } from '$lib/types'
  import { quitAnswer, quitConfirm } from '$lib/api/app'
  import { portForwardList, sshCancelConnect } from '$lib/api/routes'
  import { onSessionState } from '$lib/api/tools'
  import { registerAppCommands } from '$lib/commands/app'
  import { loadInputSettings } from '$lib/commands/boot'
  import { installKeyboard } from '$lib/commands/keyboard'
  import { handleMenuEvent } from '$lib/commands/menu'
  import { domFieldActions } from '$lib/commands/menu-fields'
  import { registerTerminalCommands } from '$lib/commands/terminal'
  import { commandUi } from '$lib/commands/ui.svelte'
  import { isFinal, totals } from '$lib/files/queue'
  import { dirtyBuffers } from '$lib/stores/editors.svelte'
  import { getTheme, persistTheme, toggleTheme } from '$lib/stores/theme.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import { getTransfers, refreshTransfers } from '$lib/stores/transfers.svelte'
  import { t } from '$lib/utils/i18n'
  import { clearSessionCache } from '$lib/utils/toolCache'
  import { commandHost } from '$lib/workspace/commands'
  import { createProfiles } from '$lib/workspace/profiles.svelte'
  import { createQuitGuard } from '$lib/workspace/quit.svelte'
  import { createWorkspaceStore } from '$lib/workspace/store.svelte'
  import { createWorkspace } from '$lib/workspace/workspace.svelte'

  const store = createWorkspaceStore()
  const profiles = createProfiles()

  let announcement = $state('')
  const workspace = createWorkspace({
    store,
    api: {
      connect: (id, onPhase) => api.sshConnect(id, undefined, undefined, onPhase),
      cancel: sshCancelConnect,
      disconnect: (id) => api.sshDisconnect(id),
      watch: onSessionState,
      isConnected: (id) => api.sshIsConnected(id),
      openSftp: (id) => api.sftpConnect(id),
    },
    profile: (id) => profiles.find(id),
    announce: (message) => (announcement = message),
    warn: (message) => showToast(message, 'warning'),
    notify: (message) => showToast(message, 'info'),
    hostGone: clearSessionCache,
  })

  const quit = createQuitGuard({
    answer: quitAnswer,
    confirm: quitConfirm,
    unsaved: dirtyBuffers,
    async activeTransfers() {
      await refreshTransfers()
      return totals(getTransfers()).active
    },
    flush: () => store.flush(),
  })

  const narrow = new MediaQuery('max-width: 760px')
  let collapsed = $state(false)
  let overlayOpen = $state(false)
  let rail = $state<SessionRail>()
  let snippetsOpen = $state(false)
  let showSettings = $state(false)
  let about = $state.raw<{ check: boolean } | null>(null)
  let newSession = $state.raw<{ folderId: string | null; session?: SessionInfo } | null>(null)
  let showImport = $state(false)
  let disconnecting = $state.raw<{ id: string; panes: number; forwards: number } | null>(null)
  let paneMenu = $state<PaneMenu>()

  /** Hosts for which a Cancel is already on screen: in a pane or the status bar. */
  let cancelShown = $derived.by(() => {
    const host = workspace.view === 'terminal' ? focused?.profileId : workspace.viewHost()
    const shown = new Set(host ? [host] : [])
    const tab = store.activeTab
    if (workspace.view !== 'terminal' || !tab) return shown
    for (const leaf of leaves(tab.root)) {
      if (!leaf.profileId || (tab.zoomedLeafId && tab.zoomedLeafId !== leaf.id)) continue
      const { channelId, state } = store.runtimeOf(leaf.id)
      const offers = channelId ? state === 'lost' || state === 'offline' : workspace.isWanted(leaf.id)
      if (offers) shown.add(leaf.profileId)
    }
    return shown
  })
  let railShown = $derived(narrow.current ? overlayOpen : !collapsed)
  let focused = $derived(workspace.focusedLeaf())
  let connectedCount = $derived(
    Object.keys(workspace.connections.all).filter((id) => workspace.statusOf(id) === 'connected').length,
  )

  function toggleSidebar() {
    if (narrow.current) overlayOpen = !overlayOpen
    else collapsed = !collapsed
  }

  async function showHosts() {
    if (!profiles.count) return void (newSession = { folderId: null })
    if (narrow.current) overlayOpen = true
    else collapsed = false
    await tick()
    rail?.focusSearch()
  }

  /** Disconnecting ends shells, transfers and forwards, so ask when there are any. */
  async function requestDisconnect(id: string) {
    const listed = await portForwardList(id).catch(() => [])
    const forwards = listed.filter((forward) => forward.state !== 'ended').length
    const panes = workspace
      .hostLeaves(id)
      .filter((leaf) => ['live', 'connecting'].includes(store.runtimeOf(leaf.id).state)).length
    const transferring = getTransfers().some((item) => item.session_id === id && !isFinal(item.status))
    if (panes || transferring || forwards) disconnecting = { id, panes, forwards }
    else void workspace.disconnect(id)
  }

  const unregister = [
    registerAppCommands(
      commandHost(workspace, {
        toggleSidebar,
        toggleSnippets: () => (snippetsOpen = !snippetsOpen),
        toggleTheme() {
          toggleTheme()
          persistTheme(getTheme())
        },
        openPalette: () => (commandUi.paletteOpen = true),
        toggleSettings: () => (showSettings = !showSettings),
        newSession: () => (newSession = { folderId: null }),
        importSessions: () => (showImport = true),
        toggleFullscreen() {
          if (document.fullscreenElement) void document.exitFullscreen()
          else void document.documentElement.requestFullscreen()
        },
        quit: () => void quit.requested(),
        showAbout: () => (about = { check: false }),
        checkUpdates: () => (about = { check: true }),
        disconnect: requestDisconnect,
      }),
    ),
    registerTerminalCommands(),
  ]

  // Choosing something in the overlay closes it.
  $effect(() => {
    void focused?.id
    void workspace.view
    untrack(() => (overlayOpen = false))
  })

  $effect(() => {
    void connectedCount
    api.updateTrayTooltip()?.catch(() => {})
  })

  $effect(() =>
    installKeyboard({
      activeContext: () => workspace.view,
      onChord: (prefix) => (commandUi.chord = prefix),
    }),
  )

  onMount(() => {
    void loadInputSettings()
    void profiles.load()
    void store.load()
    const listeners = [
      listen<string>('menu-event', (event) => handleMenuEvent(event.payload, domFieldActions)),
      listen('quit-requested', () => void quit.requested()),
      // The window is being hidden to the tray.
      listen('flush-requested', () => void quit.flush()),
    ]
    const flush = () => void store.flush()
    window.addEventListener('pagehide', flush)
    document.addEventListener('visibilitychange', flush)
    return () => {
      for (const listener of listeners) void listener.then((stop) => stop())
      window.removeEventListener('pagehide', flush)
      document.removeEventListener('visibilitychange', flush)
      unregister.forEach((stop) => stop())
      workspace.dispose()
    }
  })
</script>

<svelte:window onkeydown={(event) => event.key === 'Escape' && overlayOpen && (overlayOpen = false)} />

<div class="app-shell">
  {#if !narrow.current || overlayOpen}
    <div class="rail" class:overlay={narrow.current}>
      <SessionRail
        bind:this={rail}
        {workspace}
        {profiles}
        collapsed={!narrow.current && collapsed}
        onExpand={() => (collapsed = false)}
        onNewSession={(folderId) => (newSession = { folderId: folderId ?? null })}
        onEdit={(session, folderId) => (newSession = { folderId, session })}
        onImport={() => (showImport = true)}
        onDisconnect={requestDisconnect}
        onNavigate={() => (overlayOpen = false)}
      />
    </div>
    {#if narrow.current}
      <button type="button" class="backdrop" tabindex="-1" aria-label={t('shell.rail.hide')} onclick={() => (overlayOpen = false)}></button>
    {/if}
  {/if}

  <main class="content" inert={narrow.current && overlayOpen}>
    <TabStrip {workspace} {snippetsOpen} sidebarShown={railShown} onToggleSidebar={toggleSidebar} />
    <div class="stage">
      <div class="views">
        <SplitView
          {store}
          visible={workspace.view === 'terminal'}
          hostLabel={workspace.hostLabel}
          onClosePane={workspace.closeLeaf}
          onPaneMenu={(leafId, x, y) => paneMenu?.open(leafId, x, y)}
        >
          {#snippet content(pane)}
            <TerminalPane {workspace} {pane} />
          {/snippet}
        </SplitView>
        {#if store.loaded && !store.tabs.length && workspace.view === 'terminal'}
          <EmptyState
            onLocal={() => workspace.openLocal()}
            onConnect={showHosts}
            onImport={() => (showImport = true)}
          />
        {/if}
        <HostViews {workspace} />
      </div>
      {#if snippetsOpen && workspace.view === 'terminal' && store.tabs.length}
        <div class="snippets">
          <SnippetPanel
            target={focused ? `${focused.title} — ${workspace.hostLabel(focused)}` : null}
            onSend={workspace.sendSnippet}
            onclose={() => (snippetsOpen = false)}
          />
        </div>
      {/if}
    </div>
    <StatusBar {workspace} onDisconnect={requestDisconnect} />
  </main>
</div>

<div class="sr-only" role="status" aria-live="polite" data-testid="announcer">{announcement}</div>

<PaneMenu {workspace} bind:this={paneMenu} />

<SessionDialogs {profiles} bind:newSession bind:showImport />

<SettingsDialog bind:open={showSettings} />

{#if about}
  <AboutDialog checkNow={about.check} onclose={() => (about = null)} />
{/if}

<ConfirmDialog
  open={disconnecting !== null}
  title={t('shell.confirm.disconnectTitle', { host: disconnecting ? workspace.nameOf(disconnecting.id) : '' })}
  message={t('shell.confirm.disconnect', {
    count: String(disconnecting?.panes ?? 0),
    forwards: String(disconnecting?.forwards ?? 0),
  })}
  confirmLabel={t('shell.actions.disconnect')}
  cancelLabel={t('common.cancel')}
  isDanger
  onconfirm={() => {
    if (disconnecting) void workspace.disconnect(disconnecting.id)
    disconnecting = null
  }}
  oncancel={() => (disconnecting = null)}
/>

{#if quit.risk}
  <QuitDialog
    risk={quit.risk}
    hostName={workspace.nameOf}
    onkeep={() => {
      const file = quit.risk?.files[0]
      quit.cancel()
      if (file) workspace.showFiles(file.sessionId)
    }}
    onquit={() => void quit.proceed()}
  />
{/if}

<ConnectionAttempts covered={cancelShown} />

<Toast />

<style>
  .app-shell {
    display: flex;
    height: 100vh;
    overflow: hidden;
    background: var(--bg-primary);
    color: var(--text-primary);
  }

  .rail {
    display: flex;
    flex: none;
    min-height: 0;
  }

  .rail.overlay {
    position: fixed;
    inset: 0 auto 0 0;
    z-index: 30;
    box-shadow: var(--shadow-lg);
  }

  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 29;
    padding: 0;
    border: 0;
    background: rgb(0 0 0 / 40%);
  }

  .content {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  .stage {
    position: relative;
    display: flex;
    flex: 1;
    min-height: 0;
  }

  .views {
    position: relative;
    flex: 1;
    min-width: 0;
  }

  .snippets {
    display: flex;
    min-height: 0;
  }

  @media (max-width: 760px) {
    .snippets {
      position: absolute;
      inset: 0 0 0 auto;
      z-index: 10;
      max-width: 100%;
      box-shadow: var(--shadow-lg);
    }
  }
</style>
