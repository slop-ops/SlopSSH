<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Leaf } from '$lib/workspace/tree'
  import type { Workspace } from '$lib/workspace/workspace.svelte'

  /** A remote pane without a shell yet: restored, waiting, or refused. */
  let { workspace, leaf }: { workspace: Workspace; leaf: Leaf } = $props()

  let profileId = $derived(leaf.profileId!)
  let host = $derived(workspace.connections.get(profileId))
  let waiting = $derived(host.status === 'connecting' && workspace.isWanted(leaf.id))
  let name = $derived(workspace.nameOf(profileId))
  let action = $derived.by(() => {
    if (host.status === 'connected') return 'shell.actions.open'
    if (host.status === 'failed') return 'shell.actions.retry'
    return host.status === 'lost' ? 'shell.actions.reconnect' : 'shell.actions.connect'
  })
</script>

<div class="placeholder">
  <Icon name={waiting ? 'loader' : host.status === 'failed' ? 'error' : 'server'} size={28} />
  <p class="where">{workspace.hostLabel(leaf)}</p>
  {#if waiting}
    <p role="status">{host.phase ? t(`connectionPhase.${host.phase}`) : t('shell.status.connecting')}</p>
    <button type="button" class="btn" onclick={() => workspace.cancelConnect(profileId)}>{t('shell.actions.cancel')}</button>
  {:else}
    {#if host.status === 'failed' && host.error}
      <p class="error" role="alert">{host.error}</p>
    {:else if host.status !== 'connected'}
      <p>{t('shell.pane.offline', { host: name })}</p>
    {/if}
    <button type="button" class="btn primary" onclick={() => workspace.requestLeaf(leaf.id)}>{t(action)}</button>
  {/if}
</div>

<style>
  .placeholder {
    display: flex;
    flex-direction: column;
    align-items: center;
    /* `safe` keeps the top reachable when the pane is very small. */
    justify-content: safe center;
    gap: var(--space-2);
    height: 100%;
    overflow: auto;
    padding: var(--space-3);
    color: var(--text-secondary);
    text-align: center;
  }

  p {
    margin: 0;
    max-width: 100%;
    overflow-wrap: anywhere;
  }

  .where {
    color: var(--text-primary);
    font-weight: 600;
  }

  .error {
    color: var(--error);
  }

  .btn {
    flex: none;
  }
</style>
