<script lang="ts">
  import { untrack } from 'svelte'
  import * as api from '$lib/api/invoke'
  import * as files from '$lib/api/files'
  import { draggedItems, endDrag, startDrag, type PaneDrag } from '$lib/files/drag'
  import {
    baseName,
    crumbs,
    formatMode,
    formatSize,
    isArchive,
    isValidName,
    joinPath,
    parentPath,
    parseMode,
  } from '$lib/files/paths'
  import { filePrefs } from '$lib/files/prefs.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import type { FileItem } from '$lib/types'
  import { t } from '$lib/utils/i18n'
  import Icon from '../common/Icon.svelte'
  import Modal from './Modal.svelte'

  let {
    mode = 'remote',
    sessionId = '',
    title = '',
    requestedPath,
    onFileOpen,
    onTransfer,
    onPaneDrop,
    onDropFiles,
    onOpenTerminal,
  }: {
    mode: 'remote' | 'local'
    sessionId?: string
    title?: string
    requestedPath?: string
    onFileOpen?: (file: FileItem) => void
    onTransfer?: (items: FileItem[]) => void
    onPaneDrop?: (drag: PaneDrag, destDir: string) => void
    onDropFiles?: (dropped: File[], destDir: string) => void
    onOpenTerminal?: (sessionId: string, dir: string) => void
  } = $props()

  let local = $derived(mode === 'local')
  let currentPath = $state('')
  let pathInput = $state('')
  let editingPath = $state(false)
  let entries = $state<FileItem[]>([])
  let loading = $state(false)
  let error = $state('')
  let searchQuery = $state('')
  /** Starts as saved in Settings; the button overrides it for this pane. */
  let showHidden = $derived(filePrefs.showHidden)
  let selection = $state<string[]>([])
  let cursor = $state<string | null>(null)
  let anchor: string | null = null
  let dragOverSelf = $state(false)
  let menu = $state<{ x: number; y: number; entry: FileItem | null } | null>(null)
  let drives = $state<string[]>([])
  let showDrivesDropdown = $state(false)
  let body = $state<HTMLTableSectionElement>()
  /** Only the latest listing request may change the pane. */
  let listing = 0

  type Prompt =
    | { kind: 'newFolder' }
    | { kind: 'rename'; entry: FileItem }
    | { kind: 'chmod'; entry: FileItem }
  let prompt = $state<Prompt | null>(null)
  let promptValue = $state('')
  let promptError = $state('')
  let deleting = $state<{ items: FileItem[]; dir: string } | null>(null)

  let filteredEntries = $derived(
    entries
      .filter((e) => {
        if (!showHidden && e.name.startsWith('.')) return false
        if (!searchQuery) return true
        return e.name.toLowerCase().includes(searchQuery.toLowerCase())
      })
      .sort((a, b) => {
        const dirs = Number(opensAsDirectory(b)) - Number(opensAsDirectory(a))
        return dirs || a.name.localeCompare(b.name)
      })
  )
  let selected = $derived(filteredEntries.filter((entry) => selection.includes(entry.path)))
  /** The single row that is in the tab order. */
  let tabStop = $derived(
    filteredEntries.some((entry) => entry.path === cursor) ? cursor : filteredEntries[0]?.path
  )

  $effect(() => {
    const id = sessionId
    untrack(() => {
      if (local || id) goHome()
    })
  })

  $effect(() => {
    const path = requestedPath
    if (path) untrack(() => loadDir(path))
  })

  function opensAsDirectory(entry: FileItem): boolean {
    return entry.isDir || Boolean(entry.linkIsDir)
  }

  async function goHome() {
    const request = ++listing
    loading = true
    error = ''
    try {
      if (!local) {
        try {
          await api.sftpConnect(sessionId)
        } catch {
          // already connected
        }
      }
      const home = local ? await api.localGetHome() : await api.sftpHome(sessionId)
      // A requested path or a later navigation wins over the home directory.
      if (request !== listing) return
      await loadDir(home || '/')
      if (local) {
        try {
          drives = await api.localGetDrives()
        } catch {
          drives = []
        }
      }
    } catch (e) {
      if (request !== listing) return
      error = String(e)
      loading = false
    }
  }

  export async function loadDir(path: string) {
    const request = ++listing
    loading = true
    error = ''
    try {
      const raw = local
        ? await api.localListDir(path)
        : ((await api.sftpListDir(sessionId, path)) as unknown as FileItem[])
      if (request !== listing) return
      entries = raw || []
      if (path !== currentPath) {
        selection = []
        cursor = null
        searchQuery = ''
      }
      currentPath = path
      pathInput = path
    } catch (e) {
      if (request === listing) error = String(e)
    } finally {
      if (request === listing) loading = false
    }
  }

  export function refresh() {
    if (currentPath) loadDir(currentPath)
  }

  export function getCurrentPath(): string {
    return currentPath
  }

  export function getSelected(): FileItem[] {
    return selected
  }

  function activate(entry: FileItem) {
    if (opensAsDirectory(entry)) loadDir(entry.path)
    else if (local) showToast(t('fileOps.localEditUnsupported'), 'info')
    else onFileOpen?.(entry)
  }

  function goUp() {
    if (currentPath) loadDir(parentPath(currentPath, local))
  }

  function submitPath() {
    editingPath = false
    if (pathInput && pathInput !== currentPath) loadDir(pathInput)
  }

  function select(entry: FileItem, event?: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }) {
    const paths = filteredEntries.map((item) => item.path)
    if (event?.shiftKey && anchor && paths.includes(anchor)) {
      const [from, to] = [paths.indexOf(anchor), paths.indexOf(entry.path)].sort((a, b) => a - b)
      selection = paths.slice(from, to + 1)
    } else if (event?.ctrlKey || event?.metaKey) {
      selection = selection.includes(entry.path)
        ? selection.filter((path) => path !== entry.path)
        : [...selection, entry.path]
      anchor = entry.path
    } else {
      selection = [entry.path]
      anchor = entry.path
    }
    cursor = entry.path
  }

  function focusRow(path: string | null | undefined) {
    const rows = body?.querySelectorAll<HTMLTableRowElement>('tr') ?? []
    for (const row of rows) {
      if (row.dataset.path === path) row.focus()
    }
  }

  function handleKeydown(event: KeyboardEvent, entry: FileItem) {
    const index = filteredEntries.findIndex((item) => item.path === entry.path)
    const moves: Record<string, number> = {
      ArrowDown: index + 1,
      ArrowUp: index - 1,
      PageDown: index + 10,
      PageUp: index - 10,
      Home: 0,
      End: filteredEntries.length - 1,
    }
    const command = event.ctrlKey || event.metaKey
    if (event.key in moves && !command) {
      const next = filteredEntries[Math.max(0, Math.min(filteredEntries.length - 1, moves[event.key]))]
      // Ctrl is left to global shortcuts; Shift extends the selection.
      select(next, event)
      focusRow(next.path)
    } else if (event.key === 'Enter') {
      activate(entry)
    } else if (event.key === ' ') {
      select(entry, { shiftKey: false, ctrlKey: true, metaKey: false })
    } else if (event.key.toLowerCase() === 'a' && command && !event.shiftKey) {
      selection = filteredEntries.map((item) => item.path)
    } else if (event.key === 'Backspace') {
      goUp()
    } else if (event.key === 'F2') {
      startRename(entry)
    } else if (event.key === 'Delete') {
      if (!selection.includes(entry.path)) select(entry)
      startDelete()
    } else if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
      const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
      openMenu(entry, box.left + 40, box.bottom)
    } else {
      return
    }
    event.preventDefault()
  }

  function openMenu(entry: FileItem | null, x: number, y: number) {
    if (entry && !selection.includes(entry.path)) select(entry)
    menu = { x, y, entry }
  }

  function menuAction(action: () => unknown) {
    menu = null
    action()
  }

  function menuKeydown(event: KeyboardEvent) {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    const items = [...(event.currentTarget as HTMLElement).querySelectorAll('button')]
    const at = items.indexOf(document.activeElement as HTMLButtonElement)
    const step = event.key === 'ArrowDown' ? 1 : -1
    items[(at + step + items.length) % items.length]?.focus()
  }

  function startPrompt(next: Prompt, value: string) {
    promptValue = value
    promptError = ''
    prompt = next
  }

  function startNewFolder() {
    startPrompt({ kind: 'newFolder' }, '')
  }

  function startRename(entry: FileItem) {
    startPrompt({ kind: 'rename', entry }, entry.name)
  }

  function startChmod(entry: FileItem) {
    startPrompt({ kind: 'chmod', entry }, formatMode(entry.permissions ?? 0))
  }

  async function submitPrompt() {
    const current = prompt
    if (!current) return
    const dir = currentPath
    promptError = ''
    try {
      if (current.kind === 'chmod') {
        const bits = parseMode(promptValue)
        if (bits === null) {
          promptError = t('fileOps.invalidMode')
          return
        }
        if (local) await files.localChmod(current.entry.path, bits)
        else await files.sftpChmod(sessionId, current.entry.path, bits)
      } else {
        if (!isValidName(promptValue, local, dir)) {
          promptError = t('fileOps.invalidName')
          return
        }
        const path = joinPath(dir, promptValue, local)
        if (current.kind === 'newFolder') {
          if (local) await api.localMkdir(path)
          else await api.sftpMkdir(sessionId, path)
        } else if (path !== current.entry.path) {
          if (local) await api.localRename(current.entry.path, path)
          else await api.sftpRename(sessionId, current.entry.path, path)
        }
      }
      prompt = null
      await loadDir(dir)
    } catch (e) {
      promptError = String(e)
    }
  }

  function startDelete() {
    if (selected.length > 0) deleting = { items: selected, dir: currentPath }
  }

  async function confirmDelete() {
    const current = deleting
    deleting = null
    if (!current) return
    const failures: string[] = []
    for (const item of current.items) {
      try {
        if (local) await api.localRemove(item.path)
        else await api.sftpRemove(sessionId, item.path)
      } catch (e) {
        failures.push(`${item.name}: ${e}`)
      }
    }
    const done = current.items.length - failures.length
    if (done > 0) showToast(t('fileOps.deleted', { count: String(done) }), 'success')
    if (failures.length > 0) {
      showToast(t('fileOps.deleteFailed', { count: String(failures.length), error: failures[0] }), 'error', 8000)
    }
    await loadDir(current.dir)
  }

  async function createArchive(items: FileItem[]) {
    const dir = currentPath
    const name = items.length === 1 ? items[0].name : baseName(dir, false) || 'archive'
    showToast(t('fileOps.archiving'), 'info')
    try {
      const created = await files.archiveCreate(
        sessionId,
        joinPath(dir, `${name}.tar.gz`, false),
        items.map((item) => item.path)
      )
      showToast(t('fileOps.archived', { name: baseName(created, false) }), 'success')
      if (currentPath === dir) await loadDir(dir)
    } catch (e) {
      showToast(String(e), 'error', 8000)
    }
  }

  async function extract(entry: FileItem) {
    const dir = currentPath
    showToast(t('fileOps.extracting'), 'info')
    try {
      const folder = await files.archiveExtract(sessionId, entry.path)
      showToast(t('fileOps.extracted', { name: baseName(folder, false) }), 'success')
      if (currentPath === dir) await loadDir(dir)
    } catch (e) {
      showToast(String(e), 'error', 8000)
    }
  }

  function formatDate(ts: number | null): string {
    if (!ts) return '-'
    return new Date(ts).toLocaleDateString(undefined, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    })
  }

  function handleDragStart(entry: FileItem, e: DragEvent) {
    if (!e.dataTransfer) return
    if (!selection.includes(entry.path)) select(entry)
    startDrag({ mode, sessionId, items: selected })
    e.dataTransfer.setData('text/plain', entry.path)
    e.dataTransfer.effectAllowed = 'copy'
  }

  function handleDragOver(e: DragEvent) {
    e.preventDefault()
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'
    dragOverSelf = true
  }

  function handleDrop(e: DragEvent, targetFolder?: FileItem) {
    e.preventDefault()
    e.stopPropagation()
    dragOverSelf = false
    const destDir = targetFolder && opensAsDirectory(targetFolder) ? targetFolder.path : currentPath
    const drag = draggedItems()
    if (drag) {
      endDrag()
      if (drag.mode !== mode) onPaneDrop?.(drag, destDir)
      return
    }
    // Files dropped from the system file manager.
    const dropped = [...(e.dataTransfer?.files ?? [])]
    if (dropped.length > 0) onDropFiles?.(dropped, destDir)
  }
</script>

<div
  class="file-pane {mode}"
  class:drag-over={dragOverSelf}
  ondragover={handleDragOver}
  ondragleave={() => (dragOverSelf = false)}
  ondrop={(e) => handleDrop(e)}
  role="region"
  aria-label={title || mode}
>
  <!-- Top Navigation & Path Bar -->
  <div class="pane-header">
    <div class="pane-title-badge">
      <span class="badge {mode}-badge">{local ? t('fileOps.local') : t('fileOps.remote')}</span>
      {#if title}
        <span class="pane-title-text" {title}>{title}</span>
      {/if}
    </div>

    <div class="pane-nav-buttons">
      <button type="button" class="nav-btn" onclick={goUp} title={t('files.goUp')} aria-label={t('files.goUp')}><Icon name="arrow-up" /></button>
      <button type="button" class="nav-btn" onclick={goHome} title={t('fileOps.home')} aria-label={t('fileOps.home')}><Icon name="home" /></button>
      <button type="button" class="nav-btn" onclick={() => loadDir(crumbs(currentPath, local)[0]?.path ?? '/')} title={t('fileOps.root')} aria-label={t('fileOps.root')}>/</button>

      {#if local && drives.length > 0}
        <div class="drives-dropdown-container">
          <button type="button" class="nav-btn drives-btn" aria-expanded={showDrivesDropdown} onclick={() => (showDrivesDropdown = !showDrivesDropdown)} title={t('fileOps.drives')} aria-label={t('fileOps.drives')}><Icon name="drive" /></button>
          {#if showDrivesDropdown}
            <div class="drives-menu">
              {#each drives as drive}
                <button type="button" class="drive-item" onclick={() => { loadDir(drive); showDrivesDropdown = false }}>{drive}</button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}

      <button type="button" class="nav-btn" onclick={refresh} title={t('files.refresh')} aria-label={t('files.refresh')}><Icon name="refresh" /></button>
      <button type="button" class="nav-btn" class:active={showHidden} aria-pressed={showHidden} onclick={() => (showHidden = !showHidden)} title={t('fileOps.hidden')} aria-label={t('fileOps.hidden')}><Icon name="eye" /></button>
      <button type="button" class="nav-btn" onclick={startNewFolder} title={t('files.newFolder')} aria-label={t('files.newFolder')}><Icon name="folder-plus" /></button>
      {#if !local && onOpenTerminal}
        <button type="button" class="nav-btn" onclick={() => onOpenTerminal(sessionId, currentPath)} title={t('fileOps.openTerminal')} aria-label={t('fileOps.openTerminal')}><Icon name="terminal" /></button>
      {/if}
    </div>
  </div>

  <!-- Breadcrumbs & Path Input -->
  <div class="path-bar">
    {#if editingPath}
      <form onsubmit={(e) => { e.preventDefault(); submitPath() }} class="path-form">
        <!-- svelte-ignore a11y_autofocus -->
        <input
          type="text"
          class="path-input"
          aria-label={t('files.addressBar')}
          bind:value={pathInput}
          onblur={() => (editingPath = false)}
          autofocus
        />
      </form>
    {:else}
      <nav class="breadcrumbs-container" aria-label={t('files.addressBar')}>
        {#each crumbs(currentPath, local) as crumb, index (crumb.path)}
          {#if index > 1}<span class="crumb-sep">/</span>{/if}
          <button type="button" class="crumb-btn" onclick={() => loadDir(crumb.path)}>{crumb.name}</button>
        {/each}
      </nav>
      <button type="button" class="edit-path-btn" onclick={() => (editingPath = true)} title={t('fileOps.editPath')} aria-label={t('fileOps.editPath')}><Icon name="edit" size={12} /></button>
    {/if}
  </div>

  <!-- Search Filter Bar -->
  <div class="search-filter-bar">
    <span class="search-icon"><Icon name="search" size={12} /></span>
    <input
      type="text"
      class="filter-input"
      placeholder={t('fileOps.filter')}
      aria-label={t('fileOps.filter')}
      bind:value={searchQuery}
    />
    {#if searchQuery}
      <button type="button" class="clear-search-btn" aria-label={t('files.clear')} onclick={() => (searchQuery = '')}><Icon name="close" size={12} /></button>
    {/if}
    <span class="item-count">
      {selected.length > 1
        ? t('fileOps.selectedCount', { count: String(selected.length) })
        : t('fileOps.itemCount', { count: String(filteredEntries.length) })}
    </span>
  </div>

  <!-- File Table -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="file-table-container"
    oncontextmenu={(e) => { e.preventDefault(); openMenu(null, e.clientX, e.clientY) }}
  >
    {#if loading}
      <div class="pane-loading">
        <span class="loading-spinner"></span>
        <span>{t('files.loading')}</span>
      </div>
    {:else if error}
      <div class="pane-error" role="alert">
        <Icon name="alert" size={24} />
        <span>{error}</span>
        <button type="button" class="retry-btn" onclick={() => (currentPath ? refresh() : goHome())}>{t('fileOps.retry')}</button>
      </div>
    {:else if filteredEntries.length === 0}
      <div class="pane-empty">
        <p>{t('files.empty')}</p>
      </div>
    {:else}
      <table class="file-table" role="grid" aria-multiselectable="true" aria-label={title || mode}>
        <thead>
          <tr>
            <th class="th-icon"></th>
            <th class="th-name">{t('files.name')}</th>
            <th class="th-size">{t('files.size')}</th>
            <th class="th-modified">{t('files.modified')}</th>
          </tr>
        </thead>
        <tbody bind:this={body}>
          {#each filteredEntries as entry (entry.path)}
            <tr
              class="file-row"
              class:selected={selection.includes(entry.path)}
              class:is-dir={opensAsDirectory(entry)}
              data-path={entry.path}
              tabindex={entry.path === tabStop ? 0 : -1}
              aria-selected={selection.includes(entry.path)}
              draggable="true"
              onclick={(e) => select(entry, e)}
              ondblclick={() => activate(entry)}
              onkeydown={(e) => handleKeydown(e, entry)}
              ondragstart={(e) => handleDragStart(entry, e)}
              ondragend={endDrag}
              ondrop={(e) => handleDrop(e, entry)}
              oncontextmenu={(e) => { e.preventDefault(); e.stopPropagation(); openMenu(entry, e.clientX, e.clientY) }}
            >
              <td class="td-icon">
                {#if opensAsDirectory(entry)}
                  <svg class="file-svg-icon dir-icon" width="16" height="16" viewBox="0 0 24 24" fill="currentColor">
                    <path d="M10 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z"/>
                  </svg>
                {:else if entry.isSymlink}
                  <svg class="file-svg-icon link-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/>
                    <path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>
                  </svg>
                {:else if isArchive(entry.name)}
                  <svg class="file-svg-icon archive-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <polyline points="21 8 21 21 3 21 3 8"/>
                    <rect x="1" y="3" width="22" height="5"/>
                    <line x1="10" y1="12" x2="14" y2="12"/>
                  </svg>
                {:else}
                  <svg class="file-svg-icon file-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/>
                    <polyline points="14 2 14 8 20 8"/>
                  </svg>
                {/if}
              </td>
              <td class="td-name">
                <span class="file-name" title={entry.permissions == null ? entry.name : `${entry.name} (${formatMode(entry.permissions)})`}>{entry.name}</span>
                {#if entry.isSymlink}
                  <span class="link-target"><Icon name="arrow-right" size={10} /> {entry.linkTarget ?? '?'}</span>
                {/if}
              </td>
              <td class="td-size">{opensAsDirectory(entry) ? '-' : formatSize(entry.size)}</td>
              <td class="td-modified">{formatDate(entry.modified)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
</div>

{#if menu}
  {@const entry = menu.entry}
  <Modal label={t('fileOps.actions')} position={{ x: menu.x, y: menu.y }} onclose={() => (menu = null)}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="menu-items" onkeydown={menuKeydown}>
      {#if entry}
        <button type="button" class="menu-item" data-autofocus onclick={() => menuAction(() => activate(entry))}>
          {opensAsDirectory(entry) ? t('files.open') : t('files.edit')}
        </button>
        {#if onTransfer}
          <button type="button" class="menu-item" onclick={() => menuAction(() => onTransfer(selected))}>
            {local ? t('fileOps.upload') : t('fileOps.download')}
          </button>
        {/if}
        {#if !local && onOpenTerminal}
          <button type="button" class="menu-item" onclick={() => menuAction(() => onOpenTerminal(sessionId, opensAsDirectory(entry) ? entry.path : currentPath))}>
            {t('fileOps.openTerminal')}
          </button>
        {/if}
        <div class="menu-sep"></div>
        <button type="button" class="menu-item" onclick={() => menuAction(() => startRename(entry))}>{t('files.rename')}</button>
        {#if entry.permissions != null}
          <button type="button" class="menu-item" onclick={() => menuAction(() => startChmod(entry))}>{t('fileOps.permissions')}</button>
        {/if}
        {#if !local}
          {#if isArchive(entry.name) && !opensAsDirectory(entry)}
            <button type="button" class="menu-item" onclick={() => menuAction(() => extract(entry))}>{t('files.extractHere')}</button>
          {/if}
          <button type="button" class="menu-item" onclick={() => menuAction(() => createArchive(selected))}>{t('files.archive')}</button>
        {/if}
        <button type="button" class="menu-item" onclick={() => menuAction(() => navigator.clipboard.writeText(entry.path))}>
          {t('fileOps.copyPath')}
        </button>
        <div class="menu-sep"></div>
        <button type="button" class="menu-item danger" onclick={() => menuAction(startDelete)}>{t('files.delete')}</button>
      {:else}
        <button type="button" class="menu-item" data-autofocus onclick={() => menuAction(startNewFolder)}>{t('files.newFolder')}</button>
        <button type="button" class="menu-item" onclick={() => menuAction(refresh)}>{t('files.refresh')}</button>
        {#if !local && onOpenTerminal}
          <button type="button" class="menu-item" onclick={() => menuAction(() => onOpenTerminal(sessionId, currentPath))}>{t('fileOps.openTerminal')}</button>
        {/if}
      {/if}
    </div>
  </Modal>
{/if}

{#if prompt}
  {@const label =
    prompt.kind === 'newFolder' ? t('files.newFolder') : prompt.kind === 'rename' ? t('files.rename') : t('fileOps.permissions')}
  <Modal {label} onclose={() => (prompt = null)}>
    <form onsubmit={(e) => { e.preventDefault(); submitPrompt() }}>
      <h3>{label}</h3>
      <p>{prompt.kind === 'newFolder' ? currentPath : prompt.entry.path}</p>
      <input
        type="text"
        data-autofocus
        aria-label={prompt.kind === 'chmod' ? t('fileOps.modeLabel') : t('files.name')}
        bind:value={promptValue}
      />
      {#if promptError}
        <p class="prompt-error" role="alert">{promptError}</p>
      {/if}
      <div class="actions">
        <button type="button" onclick={() => (prompt = null)}>{t('common.cancel')}</button>
        <button type="submit" class="primary">{t('common.ok')}</button>
      </div>
    </form>
  </Modal>
{/if}

{#if deleting}
  <Modal label={t('fileOps.deleteTitle')} onclose={() => (deleting = null)}>
    <h3>{t('fileOps.deleteTitle')}</h3>
    <p>
      {t('fileOps.deleteMessage', {
        count: String(deleting.items.length),
        location: `${local ? t('fileOps.thisComputer') : t('fileOps.theServer')}: ${deleting.dir}`,
      })}
    </p>
    <ul>
      {#each deleting.items.slice(0, 5) as item (item.path)}
        <li>{item.name}</li>
      {/each}
    </ul>
    {#if deleting.items.length > 5}
      <p>{t('fileOps.andMore', { count: String(deleting.items.length - 5) })}</p>
    {/if}
    {#if deleting.items.some((item) => item.isDir)}
      <p>{t('fileOps.emptyFoldersOnly')}</p>
    {/if}
    <div class="actions">
      <button type="button" data-autofocus onclick={() => (deleting = null)}>{t('common.cancel')}</button>
      <button type="button" class="danger" onclick={confirmDelete}>{t('files.delete')}</button>
    </div>
  </Modal>
{/if}

<style>
  .file-pane {
    display: flex;
    flex-direction: column;
    height: 100%;
    width: 100%;
    background: var(--bg-primary, #15181e);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    border-radius: 6px;
    overflow: hidden;
    position: relative;
  }

  .file-pane.drag-over {
    border-color: var(--accent-primary, #6366f1);
    box-shadow: inset 0 0 12px rgba(99, 102, 241, 0.25);
  }

  .pane-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6px 8px;
    background: var(--bg-secondary, #1a1e27);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    gap: 8px;
    min-height: 36px;
    flex-shrink: 0;
  }

  .pane-title-badge {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    font-weight: 600;
  }

  .badge {
    padding: 2px 8px;
    border-radius: 4px;
    text-transform: uppercase;
    letter-spacing: 0.5px;
    font-size: 10px;
  }

  .remote-badge {
    background: transparent;
    color: var(--success);
    border: 1px solid rgba(16, 185, 129, 0.3);
  }

  .local-badge {
    background: transparent;
    color: var(--accent-text);
    border: 1px solid rgba(59, 130, 246, 0.3);
  }

  .pane-title-badge {
    min-width: 0;
  }

  .pane-title-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-secondary, #94a3b8);
  }

  .pane-nav-buttons {
    display: flex;
    align-items: center;
    gap: 3px;
  }

  .nav-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    border-radius: 4px;
    background: transparent;
    border: 1px solid transparent;
    color: var(--text-secondary, #94a3b8);
    cursor: pointer;
    font-size: 12px;
    transition: all 0.12s ease;
    padding: 0;
  }

  .nav-btn:hover {
    background: var(--bg-hover, rgba(255, 255, 255, 0.08));
    color: var(--text-primary, #ffffff);
    border-color: var(--border-primary, rgba(255, 255, 255, 0.1));
  }

  .nav-btn.active {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .drives-dropdown-container {
    position: relative;
  }

  .drives-menu {
    position: absolute;
    top: 28px;
    right: 0;
    z-index: 50;
    background: var(--bg-secondary, #1e222b);
    border: 1px solid var(--border-primary, rgba(255, 255, 255, 0.15));
    border-radius: 6px;
    padding: 4px;
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.5);
    min-width: 80px;
  }

  .drive-item {
    display: block;
    width: 100%;
    text-align: left;
    padding: 4px 8px;
    background: transparent;
    border: none;
    color: var(--text-primary, #ffffff);
    font-size: 12px;
    cursor: pointer;
    border-radius: 4px;
  }

  .drive-item:hover {
    background: var(--accent-primary, #6366f1);
  }

  .path-bar {
    display: flex;
    align-items: center;
    padding: 3px 8px;
    background: var(--bg-tertiary, #12141a);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.06));
    min-height: 28px;
    flex-shrink: 0;
  }

  .path-form {
    flex: 1;
    display: flex;
  }

  .path-input {
    flex: 1;
    background: var(--bg-primary, #15181e);
    border: 1px solid var(--accent-primary, #6366f1);
    color: var(--text-primary, #ffffff);
    border-radius: 3px;
    padding: 2px 6px;
    font-size: 11px;
    font-family: monospace;
    outline: none;
  }

  .breadcrumbs-container {
    flex: 1;
    display: flex;
    align-items: center;
    overflow-x: auto;
    scrollbar-width: none;
    font-size: 11px;
  }

  .breadcrumbs-container::-webkit-scrollbar {
    display: none;
  }

  .crumb-btn {
    background: transparent;
    border: none;
    color: var(--text-secondary, #94a3b8);
    cursor: pointer;
    padding: 1px 3px;
    border-radius: 3px;
    font-size: 11px;
    white-space: nowrap;
  }

  .crumb-btn:hover {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-primary, #ffffff);
  }

  .crumb-sep {
    color: var(--text-muted, #475569);
    margin: 0 1px;
    font-size: 10px;
  }

  .edit-path-btn {
    background: transparent;
    border: none;
    color: var(--text-muted, #64748b);
    cursor: pointer;
    font-size: 11px;
    padding: 2px 4px;
    border-radius: 3px;
    opacity: 0.6;
  }

  .edit-path-btn:hover {
    opacity: 1;
    color: var(--text-primary, #ffffff);
  }

  .search-filter-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    background: var(--bg-primary, #15181e);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.04));
    font-size: 11px;
    flex-shrink: 0;
  }

  .search-icon {
    display: inline-flex;
    color: var(--text-muted, #64748b);
  }

  .filter-input {
    flex: 1;
    background: transparent;
    border: none;
    color: var(--text-primary, #ffffff);
    font-size: 11px;
    outline: none;
  }

  .clear-search-btn {
    background: transparent;
    border: none;
    color: var(--text-muted, #64748b);
    cursor: pointer;
    font-size: 14px;
    padding: 0 2px;
  }

  .item-count {
    font-size: 10px;
    color: var(--text-muted, #64748b);
  }

  .file-table-container {
    flex: 1;
    overflow-y: auto;
    overflow-x: hidden;
    position: relative;
  }

  .file-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
    table-layout: fixed;
  }

  .file-table th {
    text-align: left;
    padding: 6px 8px;
    font-weight: 500;
    color: var(--text-muted, #64748b);
    border-bottom: 1px solid var(--border-primary, rgba(255, 255, 255, 0.08));
    font-size: 11px;
    user-select: none;
  }

  .th-icon { width: 28px; }
  .th-name { width: auto; }
  .th-size { width: 80px; text-align: right; }
  .th-modified { width: 150px; text-align: right; }

  .file-row {
    cursor: pointer;
    user-select: none;
    transition: background 0.1s ease;
  }

  .file-row:hover {
    background: rgba(255, 255, 255, 0.04);
  }

  .file-row.selected {
    background: rgba(99, 102, 241, 0.18);
  }

  .file-row td {
    padding: 4px 8px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .td-icon {
    display: flex;
    align-items: center;
    justify-content: center;
    padding-top: 6px;
  }

  .file-svg-icon {
    flex-shrink: 0;
  }

  .dir-icon {
    color: #f59e0b;
  }

  .link-icon {
    color: #a855f7;
  }

  .archive-icon {
    color: #ec4899;
  }

  .file-icon {
    color: #94a3b8;
  }

  .td-name {
    color: var(--text-primary, #f1f5f9);
  }

  .file-row.is-dir .td-name {
    font-weight: 500;
  }

  .td-size {
    text-align: right;
    color: var(--text-secondary, #94a3b8);
    font-family: monospace;
    font-size: 11px;
  }

  .td-modified {
    text-align: right;
    color: var(--text-muted, #64748b);
    font-size: 11px;
  }

  .pane-loading,
  .pane-empty,
  .pane-error {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 100%;
    gap: 8px;
    color: var(--text-muted, #64748b);
    font-size: 12px;
    padding: 24px;
    text-align: center;
  }

  .pane-error {
    color: #ef4444;
  }

  .retry-btn {
    margin-top: 6px;
    padding: 4px 12px;
    background: rgba(239, 68, 68, 0.15);
    border: 1px solid rgba(239, 68, 68, 0.3);
    color: #ef4444;
    border-radius: 4px;
    cursor: pointer;
    font-size: 11px;
  }

  .file-row:focus-visible {
    outline: 2px solid var(--accent, #6366f1);
    outline-offset: -2px;
  }

  .nav-btn:focus-visible,
  .crumb-btn:focus-visible,
  .edit-path-btn:focus-visible,
  .retry-btn:focus-visible {
    outline: 2px solid var(--accent, #6366f1);
  }

  .link-target {
    margin-left: 6px;
    color: var(--text-muted, #64748b);
    font-size: 11px;
  }

  .menu-items {
    display: flex;
    flex-direction: column;
  }

  .menu-item {
    background: transparent;
    border: none;
    color: var(--text-primary, #ffffff);
    text-align: left;
    padding: 5px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }

  .menu-item:hover,
  .menu-item:focus-visible {
    background: var(--bg-hover, rgba(255, 255, 255, 0.1));
  }

  .menu-item.danger {
    color: var(--error, #ef4444);
  }

  .menu-sep {
    height: 1px;
    background: var(--border-primary, rgba(255, 255, 255, 0.08));
    margin: 3px 0;
  }

  .prompt-error {
    color: var(--error);
  }
</style>
