<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import FileEditor from '../files/FileEditor.svelte'
  import TransferQueue from '../files/TransferQueue.svelte'
  import ToolsPanel from '../tools/ToolsPanel.svelte'
  import { STATUS_ICONS } from '../layout/status'
  import { getBuffer } from '$lib/stores/editors.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Workspace } from '$lib/workspace/workspace.svelte'
  import FilesView from './FilesView.svelte'

  /** Files and Tools. Each host's views stay mounted once opened. */
  let { workspace }: { workspace: Workspace } = $props()

  let view = $derived(workspace.view)
  let host = $derived(workspace.viewHost())
  let status = $derived(host ? workspace.statusOf(host) : null)
  let mounted = $derived(
    !!host && (view === 'files' ? workspace.openedFiles.has(host) : workspace.openedTools.has(host)),
  )
  let unsaved = $derived(view === 'files' && !!host && !mounted && !!getBuffer(host))
  let connected = $derived(
    Object.keys(workspace.connections.all).filter((id) => workspace.statusOf(id) === 'connected'),
  )

  $effect(() => workspace.keepMounted())
</script>

<div class="host-views" class:hidden={view === 'terminal'}>
  {#if host && status && status !== 'connected' && (mounted || unsaved)}
    <div class="banner" role="status">
      <Icon name={STATUS_ICONS[status]} />
      <span>{workspace.nameOf(host)}: {t(`shell.status.${status}`)}</span>
      {#if status !== 'connecting'}
        <button type="button" class="btn" onclick={() => workspace.connectHost(host)}>
          {t(status === 'lost' ? 'shell.actions.reconnect' : 'shell.actions.connect')}
        </button>
      {/if}
    </div>
  {/if}

  <div class="body">
    {#each [...workspace.openedFiles] as id (id)}
      <div class="layer" class:hidden={view !== 'files' || host !== id}>
        <FilesView {workspace} sessionId={id} />
      </div>
    {/each}

    {#each [...workspace.openedTools] as id (id)}
      <div class="layer" class:hidden={view !== 'tools' || host !== id}>
        <ToolsPanel
          sessionId={id}
          hostLabel={workspace.nameOf(id)}
          isVisible={view === 'tools' && host === id}
          isConnected={workspace.statusOf(id) === 'connected'}
          onOpenFile={(sessionId, path) => workspace.openFile(sessionId, path)}
          onRevealInFiles={(sessionId, directory) => workspace.revealInFiles(sessionId, directory)}
          onOpenTerminal={(sessionId, directory) => workspace.openTerminalAt(sessionId, directory)}
        />
      </div>
    {/each}

    {#if view !== 'terminal' && !mounted}
      {#if unsaved && host}
        <!-- Unsaved work stays editable while its host is away. -->
        <div class="layer">
          <FileEditor sessionId={host} onclose={() => {}} />
        </div>
      {:else if !host}
        <div class="message">
          <p>{t('shell.hosts.local')}</p>
          {#if connected.length}
            <h2>{t('shell.hosts.pick')}</h2>
            <div class="choices">
              {#each connected as id (id)}
                <button type="button" class="btn" onclick={() => workspace.pickHost(id)}>
                  <Icon name="server" size={14} />{workspace.nameOf(id)}
                </button>
              {/each}
            </div>
          {:else}
            <p>{t('shell.hosts.none')}</p>
          {/if}
        </div>
      {:else if status !== 'connected'}
        <div class="message">
          <p>{t('shell.hosts.offline', { host: workspace.nameOf(host) })}</p>
          {#if status === 'connecting'}
            <p role="status">{t('shell.status.connecting')}</p>
            <button type="button" class="btn" onclick={() => workspace.cancelConnect(host)}>{t('shell.actions.cancel')}</button>
          {:else}
            {#if status === 'failed' && workspace.connections.get(host).error}
              <p class="error" role="alert">{workspace.connections.get(host).error}</p>
            {/if}
            <button type="button" class="btn primary" onclick={() => workspace.connectHost(host)}>{t('shell.actions.connect')}</button>
          {/if}
        </div>
      {/if}
    {/if}
  </div>

  <div class="queue" class:hidden={view !== 'files'}>
    <TransferQueue onRevealInFiles={(sessionId, directory) => workspace.revealInFiles(sessionId, directory)} />
  </div>
</div>

<style>
  .host-views {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-primary);
  }

  .hidden {
    display: none !important;
  }

  .banner {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    border-left: 3px solid var(--state-lost);
    font-size: var(--font-size-s);
  }

  .body {
    position: relative;
    flex: 1;
    min-height: 0;
  }

  .layer {
    position: absolute;
    inset: 0;
    overflow: auto;
  }

  .queue {
    flex: none;
    max-height: 40%;
    overflow: auto;
  }

  .message {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: safe center;
    gap: var(--space-3);
    height: 100%;
    overflow: auto;
    padding: var(--space-4);
    color: var(--text-secondary);
    text-align: center;
    overflow-wrap: anywhere;
  }

  p,
  h2 {
    margin: 0;
    max-width: 48ch;
  }

  h2 {
    color: var(--text-primary);
    font-size: var(--font-size-m);
  }

  .error {
    color: var(--error);
  }

  .choices {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: var(--space-2);
  }
</style>
