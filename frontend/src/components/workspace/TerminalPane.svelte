<script lang="ts">
  import TerminalView from '$lib/terminal/TerminalView.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Workspace } from '$lib/workspace/workspace.svelte'
  import PanePlaceholder from './PanePlaceholder.svelte'
  import type { PaneContext } from './SplitView.svelte'

  let { workspace, pane }: { workspace: Workspace; pane: PaneContext } = $props()

  let leaf = $derived(pane.leaf)
  let runtime = $derived(pane.runtime)

  /** Shown over the scrollback when this shell's connection is not there. */
  let recovery = $derived.by(() => {
    const profileId = leaf.profileId
    if (!profileId || (runtime.state !== 'lost' && runtime.state !== 'offline')) return null
    const host = workspace.connections.get(profileId)
    const name = workspace.nameOf(profileId)
    const busy = host.status === 'connecting'
    const lost = runtime.state === 'lost' || host.status === 'lost'
    const message =
      host.status === 'connected'
        ? t('shell.pane.notRunning')
        : t(lost ? 'shell.pane.lost' : 'shell.pane.closed', { host: name })
    let action = lost ? 'shell.actions.reconnect' : 'shell.actions.connect'
    if (host.status === 'connected') action = 'shell.actions.open'
    return {
      message,
      detail: host.status === 'failed' ? (host.error ?? undefined) : undefined,
      action: busy ? t(host.phase ? `connectionPhase.${host.phase}` : 'shell.status.connecting') : t(action),
      busy,
      run: () => workspace.requestLeaf(leaf.id),
      cancel: busy ? () => void workspace.cancelConnect(profileId) : undefined,
    }
  })
</script>

<!-- keyboard focus and tests find the focused pane by these classes -->
<div class="terminal-panel" class:active={pane.focused}>
  {#if runtime.channelId}
    <TerminalView
      kind={leaf.kind}
      sessionId={runtime.sessionId ?? undefined}
      channelId={runtime.channelId}
      isActive={pane.focused}
      targetLabel="{leaf.title} — {pane.hostLabel}"
      restartToken={runtime.attempt}
      {recovery}
      onRestart={leaf.profileId ? () => workspace.requestLeaf(leaf.id) : undefined}
      onState={(phase) => {
        if (phase === 'running') workspace.terminalRunning(leaf.id)
        else if (phase === 'failed') workspace.terminalFailed(leaf.id)
      }}
      onExit={(exit) => workspace.terminalExited(leaf.id, exit)}
      onFocus={() => workspace.store.focus(leaf.id)}
    />
  {:else if leaf.profileId}
    <PanePlaceholder {workspace} {leaf} />
  {/if}
</div>

<style>
  .terminal-panel {
    width: 100%;
    height: 100%;
  }
</style>
