<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import TransferStatus from '../files/TransferStatus.svelte'
  import { dirtyBuffers } from '$lib/stores/editors.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Workspace } from '$lib/workspace/workspace.svelte'
  import { STATUS_ICONS } from './status'

  let { workspace, onDisconnect }: { workspace: Workspace; onDisconnect: (profileId: string) => void } = $props()

  // Files and Tools act on the host they show, not necessarily the focused pane.
  let leaf = $derived(workspace.focusedLeaf())
  let host = $derived(workspace.view === 'terminal' ? (leaf?.profileId ?? null) : workspace.viewHost())
  let status = $derived(host ? workspace.statusOf(host) : null)
  let unsaved = $derived(dirtyBuffers())

  function connect() {
    if (!host) return
    if (leaf?.profileId === host) workspace.requestLeaf(leaf.id)
    else void workspace.connectHost(host)
  }
</script>

<footer class="statusbar" aria-label={t('shell.status.label')}>
  {#if host && status}
    <span class="target" title={workspace.nameOf(host)}>
      <span class="sr-only">{t('shell.status.target')}: </span>{workspace.nameOf(host)}
    </span>
    <span class="state {status}">
      <Icon name={STATUS_ICONS[status]} size={12} />
      {t(`shell.status.${status}`)}
    </span>
    {#if status === 'connected'}
      <button type="button" onclick={() => onDisconnect(host)}>{t('shell.actions.disconnect')}</button>
    {:else if status === 'connecting'}
      <button type="button" onclick={() => workspace.cancelConnect(host)}>{t('shell.actions.cancel')}</button>
    {:else}
      <button type="button" onclick={connect}>{t(status === 'lost' ? 'shell.actions.reconnect' : 'shell.actions.connect')}</button>
    {/if}
  {:else}
    <span class="target">{t(leaf && workspace.view === 'terminal' ? 'shell.status.local' : 'shell.status.noTarget')}</span>
  {/if}

  <span class="end">
    {#if unsaved.length}
      <button type="button" class="unsaved" onclick={() => workspace.showFiles(unsaved[0].sessionId)} title={unsaved.map((file) => file.path).join('\n')}>
        <Icon name="alert" size={12} />
        {t('shell.status.unsaved', { count: String(unsaved.length) })}
      </button>
    {/if}
    <TransferStatus />
  </span>
</footer>

<style>
  .statusbar {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    min-height: 24px;
    padding: 0 var(--space-3);
    background: var(--bg-secondary);
    border-top: 1px solid var(--border-primary);
    color: var(--text-secondary);
    font-size: var(--font-size-xs);
  }

  .target {
    max-width: 40vw;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-primary);
    font-weight: 600;
  }

  .state,
  .unsaved {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }

  .state.connected {
    color: var(--state-connected);
  }

  .state.connecting,
  .unsaved {
    color: var(--warning);
  }

  .state.lost,
  .state.failed {
    color: var(--state-lost);
  }

  .end {
    display: inline-flex;
    align-items: center;
    gap: var(--space-3);
    margin-left: auto;
  }

  button {
    padding: 1px var(--space-2);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-primary);
    font: inherit;
    cursor: pointer;
  }

  button.unsaved {
    color: var(--warning);
  }

  button:hover {
    background: var(--bg-hover);
  }
</style>
