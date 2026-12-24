<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import ProcessViewer from './ProcessViewer.svelte'
  import LogViewer from './LogViewer.svelte'
  import DiskAnalyzer from './DiskAnalyzer.svelte'
  import SearchPanel from './SearchPanel.svelte'
  import SysInfoPanel from './SysInfoPanel.svelte'
  import SystemLoad from './SystemLoad.svelte'
  import PortViewer from './PortViewer.svelte'
  import KeyManager from './KeyManager.svelte'
  import PortForwarding from './PortForwarding.svelte'
  import ToolNotice from './shared/ToolNotice.svelte'
  import { onSessionState, toolCancel, toolCapabilities, type Capabilities } from '$lib/api/tools'
  import { canSearchLogs, missingRequirement, needsProbe, targetLabel, type ToolId } from '$lib/tools/capabilities'
  import { errorText } from '$lib/tools/errors'
  import { createRequestScope } from '$lib/tools/requests'
  import { appWindow } from '$lib/tools/visibility.svelte'
  import { clearSessionCache, getCached, onSessionCleared, setCache } from '$lib/utils/toolCache'
  import { t } from '$lib/utils/i18n'

  let {
    sessionId,
    hostLabel = '',
    isVisible = true,
    isConnected = true,
    onOpenFile,
    onRevealInFiles,
    onOpenTerminal,
  }: {
    sessionId: string
    hostLabel?: string
    isVisible?: boolean
    isConnected?: boolean
    onOpenFile?: (sessionId: string, path: string) => void
    onRevealInFiles?: (sessionId: string, dir: string) => void
    onOpenTerminal?: (sessionId: string, dir: string) => void
  } = $props()

  let activeTool = $state<ToolId>('processes')
  let logRequest = $state<string | null>(null)

  const tools: { id: ToolId; label: () => string }[] = [
    { id: 'processes', label: () => t('tools.processes') },
    { id: 'logs', label: () => t('tools.logs') },
    { id: 'disk', label: () => t('tools.disk') },
    { id: 'search', label: () => t('tools.search') },
    { id: 'sysinfo', label: () => t('tools.sysinfo') },
    { id: 'load', label: () => t('tools.load') },
    { id: 'ports', label: () => t('tools.ports') },
    { id: 'keys', label: () => t('tools.keys') },
    { id: 'forwarding', label: () => t('tools.forwarding') },
  ]

  // Bumped to remount the panels, so nothing survives from an old connection.
  let epoch = $state(0)
  let lost = $state(false)
  let generation: number | null = null

  let shown = $derived(isVisible && !appWindow.hidden)
  let active = $derived(shown && isConnected && !lost)

  const unsubscribeCleared = onSessionCleared((cleared) => {
    if (cleared !== sessionId) return
    capabilities = null
    probeError = ''
    epoch += 1
  })

  let unlisten: (() => void) | undefined
  let destroyed = false
  onSessionState(untrack(() => sessionId), (event) => {
    lost = event.state !== 'connected'
    if (lost || (generation !== null && generation !== event.generation)) clearSessionCache(sessionId)
    generation = event.generation
  })
    .then((stop) => {
      if (destroyed) stop()
      else unlisten = stop
    })
    // Without the event, the disconnect and reconnect handlers still clear the cache.
    .catch(() => {})

  const scope = untrack(() => createRequestScope(sessionId, toolCancel))
  const capabilityKey = untrack(() => `${sessionId}:capabilities`)
  let capabilities = $state.raw<Capabilities | null>(getCached<Capabilities>(capabilityKey, 10 * 60_000))
  let probeError = $state('')

  onDestroy(() => {
    destroyed = true
    unlisten?.()
    unsubscribeCleared()
    scope.dispose()
  })

  async function probe() {
    // `pending` drops at once on cancellation, so a reset cannot block the next probe.
    if (scope.pending() > 0 || !active) return
    probeError = ''
    try {
      const result = await scope.run((requestId) => toolCapabilities(sessionId, requestId))
      if (result) {
        capabilities = result
        setCache(capabilityKey, result)
      }
    } catch (e) {
      probeError = errorText(e)
    }
  }

  $effect(() => {
    const wanted = active && needsProbe(activeTool)
    void epoch
    const visible = active
    untrack(() => {
      if (!visible) scope.cancelAll()
      else if (wanted && !capabilities && !probeError) probe()
    })
  })

  let missing = $derived(capabilities ? missingRequirement(activeTool, capabilities) : null)
  let target = $derived(targetLabel(hostLabel, capabilities))

  function viewLog(path: string) {
    logRequest = path
    activeTool = 'logs'
  }

  function selectTool(id: ToolId) {
    logRequest = null
    activeTool = id
  }

  function handleTabKeydown(e: KeyboardEvent, index: number) {
    let newIndex = index
    if (e.key === 'ArrowRight') newIndex = (index + 1) % tools.length
    else if (e.key === 'ArrowLeft') newIndex = (index - 1 + tools.length) % tools.length
    else if (e.key === 'Home') newIndex = 0
    else if (e.key === 'End') newIndex = tools.length - 1
    else return
    e.preventDefault()
    selectTool(tools[newIndex].id)
    const tabList = (e.currentTarget as HTMLElement).parentElement
    tabList?.querySelector<HTMLElement>(`[data-tool-tab="${tools[newIndex].id}"]`)?.focus()
  }
</script>

<div class="tools-panel">
  <div class="tool-tabs" role="tablist">
    {#each tools as tool, i}
      <button
        class="tool-tab"
        class:active={activeTool === tool.id}
        role="tab"
        aria-selected={activeTool === tool.id}
        aria-controls="tabpanel-{tool.id}"
        tabindex={activeTool === tool.id ? 0 : -1}
        data-tool-tab={tool.id}
        onclick={() => selectTool(tool.id)}
        onkeydown={(e) => handleTabKeydown(e, i)}
      >
        {tool.label()}
      </button>
    {/each}
  </div>
  <div class="tool-content" role="tabpanel" id="tabpanel-{activeTool}">
    {#if activeTool === 'forwarding'}
      <!-- Stays up without a connection: forwards that ended are listed here. -->
      <PortForwarding {sessionId} connected={isConnected && !lost} />
    {:else if !isConnected || lost}
      <ToolNotice title={t('remoteTools.disconnectedTitle')} message={t('remoteTools.disconnectedMessage')} />
    {:else if !capabilities}
      {#if probeError}
        <ToolNotice title={t('remoteTools.probeFailed')} message={probeError} onRetry={probe} />
      {:else}
        <ToolNotice title={t('remoteTools.checking')} />
      {/if}
    {:else if missing?.kind === 'exec'}
      <ToolNotice
        title={t('remoteTools.execTitle')}
        message={t(capabilities.sftp ? 'remoteTools.execSftp' : 'remoteTools.execNoSftp')}
      />
    {:else if missing?.kind === 'utility'}
      <ToolNotice
        title={t('remoteTools.utilityTitle')}
        message={t('remoteTools.utilityMessage', { names: missing.names.join(', ') })}
      />
    {:else}
      {#key epoch}
        {#if activeTool === 'processes'}
          <ProcessViewer {sessionId} hostLabel={target} isVisible={active} />
        {:else if activeTool === 'logs'}
          <LogViewer {sessionId} isVisible={active} canSearch={canSearchLogs(capabilities)} requestedPath={logRequest} />
        {:else if activeTool === 'disk'}
          <DiskAnalyzer {sessionId} isVisible={active} />
        {:else if activeTool === 'search'}
          <SearchPanel
            {sessionId}
            isVisible={active}
            onViewLog={missingRequirement('logs', capabilities) ? undefined : viewLog}
            {onOpenFile}
            {onRevealInFiles}
            {onOpenTerminal}
          />
        {:else if activeTool === 'sysinfo'}
          <SysInfoPanel {sessionId} isVisible={active} />
        {:else if activeTool === 'load'}
          <SystemLoad {sessionId} isVisible={active} />
        {:else if activeTool === 'ports'}
          <PortViewer {sessionId} hostLabel={target} isVisible={active} />
        {:else if activeTool === 'keys'}
          <KeyManager {sessionId} hostLabel={target} canExec={capabilities.exec} isVisible={active} />
        {/if}
      {/key}
    {/if}
  </div>
</div>

<style>
  .tools-panel {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-tertiary);
  }

  .tool-tabs {
    display: flex;
    gap: 0;
    padding: 0 8px;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    overflow-x: auto;
    flex-shrink: 0;
  }

  .tool-tab {
    background: transparent;
    border: none;
    color: var(--text-secondary);
    padding: 8px 12px;
    cursor: pointer;
    font-size: 12px;
    border-bottom: 2px solid transparent;
    transition: color 0.15s, border-color 0.15s;
    white-space: nowrap;
  }

  .tool-tab:hover {
    color: var(--text-primary);
  }

  .tool-tab.active {
    color: var(--accent-text);
    border-bottom-color: var(--accent);
  }

  .tool-content {
    flex: 1;
    overflow: hidden;
    min-height: 0;
  }
</style>
