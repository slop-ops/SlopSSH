<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import DualPaneFileBrowser from '../files/DualPaneFileBrowser.svelte'
  import * as api from '$lib/api/invoke'
  import { getBuffer } from '$lib/stores/editors.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Workspace } from '$lib/workspace/workspace.svelte'

  /** The single place where the workspace hands requests to the file browser. */
  let { workspace, sessionId }: { workspace: Workspace; sessionId: string } = $props()

  let ready = $state(false)
  let error = $state('')
  let requestedPath = $state<string>()
  let requestedFile = $state.raw<{ path: string }>()

  // Opened here so that a requested folder is not listed before SFTP is up.
  async function open() {
    error = ''
    try {
      await api.sftpConnect(sessionId)
      ready = true
    } catch (reason) {
      error = String(reason)
    }
  }

  onMount(() => void open())

  $effect(() => {
    const request = workspace.fileRequest(sessionId)
    if (!request || !ready) return
    untrack(async () => {
      workspace.clearFileRequest(sessionId)
      if (request.kind === 'open') requestedFile = { path: request.path }
      else {
        // The same folder asked for twice must be shown again.
        requestedPath = undefined
        await tick()
        requestedPath = request.path
      }
    })
  })
</script>

{#if ready || getBuffer(sessionId)}
  <DualPaneFileBrowser
    {sessionId}
    {requestedPath}
    {requestedFile}
    onOpenTerminal={(id, directory) => workspace.openTerminalAt(id, directory)}
  />
{:else}
  <div class="opening">
    {#if error}
      <p role="alert">{error}</p>
      <button type="button" class="btn" onclick={open}>{t('shell.actions.retry')}</button>
    {:else}
      <p role="status">{t('shell.hosts.opening')}</p>
    {/if}
  </div>
{/if}

<style>
  .opening {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-6);
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }
</style>
