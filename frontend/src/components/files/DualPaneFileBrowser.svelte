<script lang="ts">
  import { untrack } from 'svelte'
  import FilePane from './FilePane.svelte'
  import FileEditor from './FileEditor.svelte'
  import ConflictDialog from './ConflictDialog.svelte'
  import * as files from '$lib/api/files'
  import { decide } from '$lib/files/conflicts'
  import { toBase64, type PaneDrag } from '$lib/files/drag'
  import Icon from '../common/Icon.svelte'
  import { getBuffer, openBuffer } from '$lib/stores/editors.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import { onCommitted, startTransferStore } from '$lib/stores/transfers.svelte'
  import { parentPath } from '$lib/files/paths'
  import type { FileItem } from '$lib/types'
  import { t } from '$lib/utils/i18n'

  let {
    sessionId,
    requestedPath,
    requestedFile,
    onOpenTerminal,
  }: {
    sessionId: string
    /** A remote directory another view asked to show. */
    requestedPath?: string
    /** A remote file another view asked to edit; a new object asks again. */
    requestedFile?: { path: string }
    onOpenTerminal?: (sessionId: string, dir: string) => void
  } = $props()

  /** Dropped files are held in memory on the way to the backend. */
  const MAX_DROPPED = 100 * 1024 * 1024

  let remotePane = $state<FilePane>()
  let localPane = $state<FilePane>()
  let conflicts = $state<ConflictDialog>()
  let isDualPane = $state(true)
  // Reopens a buffer that outlived an earlier instance of this view.
  // svelte-ignore state_referenced_locally
  let editing = $state(Boolean(getBuffer(sessionId)))

  startTransferStore()

  $effect(() =>
    onCommitted((transfer) => {
      if (transfer.session_id !== sessionId) return
      const download = transfer.direction === 'Download'
      const pane = download ? localPane : remotePane
      if (pane && parentPath(transfer.dest_path ?? '', download) === pane.getCurrentPath()) pane.refresh()
    })
  )

  interface Item {
    name: string
    size: number
    start: (spec: Omit<files.TransferSpec, 'sourcePath'>) => Promise<void>
  }

  /** Asks about existing destinations, then queues what the user confirmed. */
  async function queue(direction: files.Direction, destDir: string, items: Item[]) {
    if (items.length === 0) return
    try {
      const existing = await files.transferInspect(sessionId, direction, destDir, items.map((item) => item.name))
      const decisions = await decide(items, existing, async (item, found, remaining) =>
        (await conflicts?.ask(item.name, found, remaining)) ?? null
      )
      for (const { item, policy, expected } of decisions ?? []) {
        await item.start({
          id: crypto.randomUUID(),
          sessionId,
          direction,
          destDir,
          name: item.name,
          policy,
          expected,
        })
      }
    } catch (e) {
      showToast(String(e), 'error', 8000)
    }
  }

  function transfer(direction: files.Direction, selection: FileItem[], destDir: string | undefined) {
    if (!destDir) return
    const only = selection.filter((item) => !item.isDir && !item.linkIsDir)
    if (only.length < selection.length) showToast(t('fileOps.foldersUnsupported'), 'warning')
    queue(
      direction,
      destDir,
      only.map((item) => ({
        name: item.name,
        size: item.size,
        start: (spec) => files.transferEnqueue({ ...spec, sourcePath: item.path }),
      }))
    )
  }

  function upload(selection: FileItem[], destDir = remotePane?.getCurrentPath()) {
    transfer('upload', selection, destDir)
  }

  function download(selection: FileItem[], destDir = localPane?.getCurrentPath()) {
    if (!localPane) showToast(t('fileOps.showLocalPane'), 'info')
    else transfer('download', selection, destDir)
  }

  function paneDrop(drag: PaneDrag, destDir: string) {
    if (drag.mode === 'local') upload(drag.items, destDir)
    else if (drag.sessionId === sessionId) download(drag.items, destDir)
  }

  function uploadDropped(dropped: File[], destDir: string) {
    const small = dropped.filter((file) => file.size <= MAX_DROPPED)
    if (small.length < dropped.length) showToast(t('fileOps.dropTooLarge'), 'warning', 8000)
    queue(
      'upload',
      destDir,
      small.map((file) => ({
        name: file.name,
        size: file.size,
        start: async (spec) => {
          // A dropped folder cannot be read and fails here.
          const data = toBase64(new Uint8Array(await file.arrayBuffer()))
          await files.transferUploadDropped({ ...spec, sourcePath: '' }, data)
        },
      }))
    )
  }

  function quick(direction: files.Direction) {
    const pane = direction === 'upload' ? localPane : remotePane
    const selected = pane?.getSelected() ?? []
    if (selected.length === 0) showToast(t('fileOps.selectFirst'), 'info')
    else if (direction === 'upload') upload(selected)
    else download(selected)
  }

  $effect(() => {
    const file = requestedFile
    if (file) untrack(() => openFile(file))
  })

  function openFile(file: { path: string }) {
    if (openBuffer(sessionId, file.path)) editing = true
    else {
      editing = true
      showToast(t('fileOps.finishEditing'), 'warning')
    }
  }
</script>

<div class="dual-pane-browser" role="region" aria-label={t('toolbar.fileBrowser')}>
  <!-- Top Toolbar -->
  <div class="browser-top-bar">
    <div class="view-toggle-group">
      <button type="button" class="toggle-btn" class:active={isDualPane} aria-pressed={isDualPane} onclick={() => (isDualPane = true)}>
        <Icon name="split-v" size={12} /> {t('fileOps.dualPane')}
      </button>
      <button type="button" class="toggle-btn" class:active={!isDualPane} aria-pressed={!isDualPane} onclick={() => (isDualPane = false)}>
        <Icon name="split-none" size={12} /> {t('fileOps.remoteOnly')}
      </button>
    </div>

    <div class="spacer"></div>

    <div class="transfer-actions">
      {#if getBuffer(sessionId) && !editing}
        <button type="button" class="transfer-btn" onclick={() => (editing = true)}>{t('fileOps.resumeEditing')}</button>
      {/if}
      {#if isDualPane}
        <button type="button" class="transfer-btn upload-btn" onclick={() => quick('upload')}>
          <Icon name="arrow-left" size={12} />{t('fileOps.upload')}
        </button>
        <button type="button" class="transfer-btn download-btn" onclick={() => quick('download')}>
          {t('fileOps.download')}<Icon name="arrow-right" size={12} />
        </button>
      {/if}
    </div>
  </div>

  <!-- Main Panes Area -->
  <div class="panes-container" class:dual={isDualPane}>
    <!-- Left: Remote SFTP File Pane -->
    <div class="pane-column remote-column">
      <FilePane
        bind:this={remotePane}
        mode="remote"
        {sessionId}
        title={t('fileOps.remoteTitle')}
        {requestedPath}
        {onOpenTerminal}
        onFileOpen={openFile}
        onTransfer={isDualPane ? (items) => download(items) : undefined}
        onPaneDrop={paneDrop}
        onDropFiles={uploadDropped}
      />
    </div>

    <!-- Right: Local Filesystem Pane -->
    {#if isDualPane}
      <div class="pane-column local-column">
        <FilePane
          bind:this={localPane}
          mode="local"
          title={t('fileOps.localTitle')}
          onTransfer={(items) => upload(items)}
          onPaneDrop={paneDrop}
        />
      </div>
    {/if}
  </div>

  {#if editing}
    <FileEditor
      {sessionId}
      onclose={() => {
        editing = false
        remotePane?.refresh()
      }}
    />
  {/if}
</div>

<ConflictDialog bind:this={conflicts} />

<style>
  .dual-pane-browser {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100%;
    width: 100%;
    background: var(--bg-primary, #15181e);
    overflow: hidden;
  }

  .browser-top-bar {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 6px 12px;
    background: var(--bg-secondary, #1a1e27);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    min-height: 36px;
    flex-shrink: 0;
  }

  .view-toggle-group {
    display: flex;
    align-items: center;
    background: var(--bg-primary, rgba(0, 0, 0, 0.25));
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.1));
    border-radius: 5px;
    padding: 2px;
    gap: 2px;
  }

  .toggle-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    border-radius: 4px;
    border: none;
    background: transparent;
    color: var(--text-secondary, #94a3b8);
    cursor: pointer;
    font-size: 11px;
    font-weight: 500;
    transition: all 0.15s ease;
  }

  .toggle-btn:hover {
    color: var(--text-primary, #ffffff);
  }

  .toggle-btn.active {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .spacer {
    flex: 1;
  }

  .transfer-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .transfer-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 10px;
    border-radius: 4px;
    font-size: 11px;
    font-weight: 500;
    cursor: pointer;
    border: 1px solid transparent;
    transition: all 0.15s ease;
  }

  .upload-btn {
    background: transparent;
    color: var(--success);
    border-color: rgba(16, 185, 129, 0.3);
  }

  .upload-btn:hover {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .download-btn {
    background: transparent;
    color: var(--accent-text);
    border-color: rgba(59, 130, 246, 0.3);
  }

  .download-btn:hover {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .panes-container {
    display: flex;
    flex: 1;
    min-height: 0;
    gap: 6px;
    padding: 6px;
    overflow: hidden;
  }

  .pane-column {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
  }
  .toggle-btn:focus-visible,
  .transfer-btn:focus-visible {
    outline: 2px solid var(--accent, #6366f1);
  }
</style>
