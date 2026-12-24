<script lang="ts">
  import { SvelteSet } from 'svelte/reactivity'
  import Icon from '../common/Icon.svelte'
  import ContextMenu from '../common/ContextMenu.svelte'
  import ConfirmDialog from '../common/ConfirmDialog.svelte'
  import * as api from '$lib/api/invoke'
  import { commandItems, type MenuRow } from '$lib/commands/menu-items'
  import { dispatch } from '$lib/commands/registry'
  import { closeBuffer, dirtyBuffers } from '$lib/stores/editors.svelte'
  import { showToast } from '$lib/stores/toast.svelte'
  import { baseName } from '$lib/files/paths'
  import { t } from '$lib/utils/i18n'
  import type { SessionFolder, SessionInfo } from '$lib/types'
  import { hostAddress, profileName } from '$lib/workspace/labels'
  import type { Profiles } from '$lib/workspace/profiles.svelte'
  import type { Workspace } from '$lib/workspace/workspace.svelte'
  import { STATUS_ICONS } from './status'

  let {
    workspace,
    profiles,
    collapsed,
    onExpand,
    onNewSession,
    onEdit,
    onImport,
    onDisconnect,
    onNavigate,
  }: {
    workspace: Workspace
    profiles: Profiles
    collapsed: boolean
    onExpand: () => void
    onNewSession: (folderId?: string) => void
    onImport: () => void
    /** `folderId` is where the host is now. */
    onEdit: (session: SessionInfo, folderId: string | null) => void
    onDisconnect: (profileId: string) => void
    /** A destination was chosen, even if it was already showing. */
    onNavigate: () => void
  } = $props()

  function showHost(id: string) {
    onNavigate()
    workspace.showHost(id)
  }

  function openLocal() {
    onNavigate()
    workspace.openLocal()
  }

  interface Row {
    depth: number
    folder?: SessionFolder
    host?: SessionInfo
  }

  let query = $state('')
  let error = $state('')
  let naming = $state(false)
  let folderName = $state('')
  let dragOver = $state<string | null>(null)
  let menu = $state.raw<{ x: number; y: number; label: string; items: MenuRow[]; run: (action: string) => void } | null>(null)
  let deleting = $state.raw<SessionInfo | null>(null)
  const closedFolders = new SvelteSet<string>()
  let searchInput = $state<HTMLInputElement>()

  export function focusSearch() {
    searchInput?.focus()
  }

  let needle = $derived(query.trim().toLowerCase())
  let dirty = $derived(new Map(dirtyBuffers().map((file) => [file.sessionId, file.path])))

  const matches = (host: SessionInfo) =>
    [host.name, host.host, host.username, String(host.port)].some((value) => value?.toLowerCase().includes(needle))

  const hasMatch = (folder: SessionFolder): boolean =>
    (folder.items ?? []).some(matches) || (folder.folders ?? []).some(hasMatch)

  function flatten(folder: SessionFolder, depth = 0): Row[] {
    const hosts = (folder.items ?? []).filter((host) => !needle || matches(host)).map((host) => ({ depth, host }))
    const folders = (folder.folders ?? [])
      .filter((sub) => !needle || hasMatch(sub))
      .flatMap((sub) => [
        { depth, folder: sub },
        // Searching looks inside closed folders too.
        ...(needle || !closedFolders.has(sub.id) ? flatten(sub, depth + 1) : []),
      ])
    return [...hosts, ...folders]
  }

  let rows = $derived(profiles.tree ? flatten(profiles.tree) : [])
  let connected = $derived(
    Object.keys(workspace.connections.all)
      .filter((id) => workspace.statusOf(id) === 'connected')
      .map((id) => ({ id, name: workspace.nameOf(id) })),
  )

  function folderChoices(folder: SessionFolder, prefix = ''): { id: string; name: string }[] {
    return (folder.folders ?? []).flatMap((sub) => {
      const name = prefix ? `${prefix} / ${sub.name}` : sub.name
      return [{ id: sub.id, name }, ...folderChoices(sub, name)]
    })
  }

  function folderOf(folder: SessionFolder, hostId: string, id: string | null = null): string | null | undefined {
    if ((folder.items ?? []).some((host) => host.id === hostId)) return id
    for (const sub of folder.folders ?? []) {
      const found = folderOf(sub, hostId, sub.id)
      if (found !== undefined) return found
    }
  }

  async function run(action: () => Promise<unknown>) {
    error = ''
    try {
      await action()
      await profiles.load()
    } catch (reason) {
      error = String(reason)
    }
  }

  async function createFolder() {
    const name = folderName.trim()
    if (!name) return
    await run(() => api.createFolder(name))
    cancelFolder()
  }

  function cancelFolder() {
    naming = false
    folderName = ''
  }

  const move = (id: string, folderId?: string) => run(() => api.moveSession(id, folderId))

  async function confirmDelete() {
    const host = deleting
    deleting = null
    if (!host) return
    if (['connected', 'connecting'].includes(workspace.statusOf(host.id))) await workspace.disconnect(host.id)
    await run(async () => {
      const warning = await api.deleteSession(host.id)
      if (warning) showToast(warning, 'warning')
    })
    if (!profiles.find(host.id)) closeBuffer(host.id)
  }

  function deleteMessage(host: SessionInfo): string {
    const message = t('shell.confirm.delete', { name: profileName(host, host.id) })
    const path = dirty.get(host.id)
    return path ? `${message} ${t('shell.confirm.deleteUnsaved', { path })}` : message
  }

  function position(event: MouseEvent) {
    if (event.type === 'contextmenu') return { x: event.clientX, y: event.clientY }
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
    return { x: box.left, y: box.bottom + 2 }
  }

  function hostMenu(event: MouseEvent, host: SessionInfo) {
    event.preventDefault()
    const status = workspace.statusOf(host.id)
    const folders = profiles.tree ? folderChoices(profiles.tree) : []
    menu = {
      ...position(event),
      label: t('shell.rail.hostActions'),
      items: [
        { label: t('shell.rail.open'), action: 'open' },
        { label: t('shell.rail.newTab'), action: 'tab' },
        { label: t('shell.rail.splitRight'), action: 'right', disabled: !workspace.store.tabs.length },
        { label: t('shell.rail.splitDown'), action: 'bottom', disabled: !workspace.store.tabs.length },
        { label: '', separator: true },
        status === 'connected'
          ? { label: t('shell.actions.disconnect'), action: 'disconnect' }
          : status === 'connecting'
            ? { label: t('shell.actions.cancel'), action: 'cancel' }
            : { label: t(status === 'lost' ? 'shell.actions.reconnect' : 'shell.actions.connect'), action: 'open' },
        { label: t('sessionForm.edit'), action: 'edit' },
        { label: t('shell.rail.forget'), action: 'forget' },
        { label: '', separator: true },
        { label: t('shell.rail.moveTo', { folder: t('sidebar.rootLevel') }), action: 'move:' },
        ...folders.map((folder) => ({ label: t('shell.rail.moveTo', { folder: folder.name }), action: `move:${folder.id}` })),
        { label: '', separator: true },
        { label: t('shell.rail.delete'), action: 'delete' },
      ],
      run: (action) => {
        if (action === 'open') workspace.showHost(host.id)
        else if (action === 'tab') workspace.openHost(host.id)
        else if (action === 'right' || action === 'bottom') workspace.openHost(host.id, action)
        else if (action === 'disconnect') onDisconnect(host.id)
        else if (action === 'cancel') void workspace.cancelConnect(host.id)
        else if (action === 'forget') void run(() => api.credentialDelete(host.id))
        else if (action === 'delete') deleting = host
        else if (action === 'edit') onEdit(host, (profiles.tree && folderOf(profiles.tree, host.id)) ?? null)
        else void move(host.id, action.slice('move:'.length) || undefined)
      },
    }
  }

  function localMenu(event: MouseEvent) {
    menu = {
      ...position(event),
      label: t('shell.rail.localActions'),
      items: commandItems(['tab.newLocal', 'pane.splitRight', 'pane.splitDown']),
      run: (action) => {
        // Splitting from here means a local shell, whatever has focus.
        if (action === 'pane.splitRight') workspace.openLocal('right')
        else if (action === 'pane.splitDown') workspace.openLocal('bottom')
        else workspace.openLocal()
      },
    }
  }

  function dragProps(folderId: string | null) {
    const key = folderId ?? 'root'
    return {
      ondragover: (event: DragEvent) => {
        event.preventDefault()
        event.stopPropagation()
        dragOver = key
      },
      ondragleave: () => (dragOver = null),
      ondrop: (event: DragEvent) => {
        event.preventDefault()
        event.stopPropagation()
        dragOver = null
        const id = event.dataTransfer?.getData('text/plain')
        if (id && profiles.find(id)) void move(id, folderId ?? undefined)
      },
    }
  }
</script>

<aside class="sidebar" class:collapsed>
  <nav aria-label={t('sidebar.sessionList')}>
    {#if collapsed}
      <div class="strip">
        <button type="button" class="icon-button" onclick={onExpand} aria-label={t('shell.rail.expand')} title={t('shell.rail.expand')}>
          <Icon name="chevron-right" />
        </button>
        <button type="button" class="icon-button" onclick={openLocal} aria-label={t('shell.empty.local')} title={t('shell.empty.local')}>
          <Icon name="terminal" />
        </button>
        {#each connected as host (host.id)}
          <button type="button" class="icon-button initials" onclick={() => showHost(host.id)} aria-label="{host.name}, {t('shell.status.connected')}" title={host.name}>
            {host.name.slice(0, 2)}
          </button>
        {/each}
        <button type="button" class="icon-button" onclick={() => onNewSession()} aria-label={t('toolbar.newSession')} title={t('toolbar.newSession')}>
          <Icon name="plus" />
        </button>
      </div>
    {:else}
      <div class="head">
        <h2>{t('sidebar.sessions')}</h2>
        <button type="button" class="icon-button" onclick={() => (naming = !naming)} aria-expanded={naming} aria-label={t('shell.rail.newFolder')} title={t('shell.rail.newFolder')}>
          <Icon name="folder-plus" />
        </button>
        <button type="button" class="icon-button" onclick={onImport} aria-label={t('routes.importExport')} title={t('routes.importExport')}>
          <Icon name="download" />
        </button>
        <button type="button" class="icon-button" onclick={() => onNewSession()} aria-label={t('shell.rail.addHost')} title={t('shell.rail.addHost')}>
          <Icon name="plus" />
        </button>
      </div>

      <div class="search">
        <Icon name="search" size={13} />
        <input type="search" bind:this={searchInput} bind:value={query} placeholder={t('sidebar.searchHosts')} aria-label={t('sidebar.searchHosts')} />
        {#if query}
          <button type="button" class="icon-button" onclick={() => (query = '')} aria-label={t('sidebar.clearSearch')} title={t('sidebar.clearSearch')}>
            <Icon name="close" size={12} />
          </button>
        {/if}
      </div>
      <p class="matches" role="status">
        {#if needle}{t('shell.rail.matches', { count: String(rows.filter((row) => row.host).length) })}{/if}
      </p>

      {#if naming}
        <div class="new-folder">
          <!-- svelte-ignore a11y_autofocus -->
          <input
            type="text"
            autofocus
            bind:value={folderName}
            placeholder={t('sidebar.folderNamePlaceholder')}
            aria-label={t('sidebar.folderNamePlaceholder')}
            onkeydown={(event) => {
              if (event.key === 'Enter') void createFolder()
              else if (event.key === 'Escape') cancelFolder()
            }}
          />
          <button type="button" class="icon-button" onclick={createFolder} disabled={!folderName.trim()} aria-label={t('shell.rail.createFolder')}>
            <Icon name="check" />
          </button>
          <button type="button" class="icon-button" onclick={cancelFolder} aria-label={t('common.cancel')}>
            <Icon name="close" size={12} />
          </button>
        </div>
      {/if}

      {#if error || profiles.error}
        <p class="error" role="alert">{error || profiles.error}</p>
      {/if}

      <div class="local">
        <button type="button" class="row-main" onclick={openLocal}>
          <Icon name="terminal" />
          <span class="name">{t('shell.empty.local')}</span>
        </button>
        <button type="button" class="icon-button" onclick={localMenu} aria-haspopup="menu" aria-label={t('shell.rail.localActions')} title={t('shell.rail.localActions')}>
          <Icon name="more" />
        </button>
      </div>

      <!-- Dragging is a shortcut; the host menu moves hosts from the keyboard. -->
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="hosts" class:drag-over={dragOver === 'root'} {...dragProps(null)}>
        {#if !profiles.tree}
          <p class="empty">{t('sidebar.loading')}</p>
        {:else if !rows.length}
          <div class="empty">
            <p>{t(needle ? 'sidebar.noMatches' : 'sidebar.noSessions')}</p>
            <button type="button" class="btn" onclick={() => (needle ? (query = '') : onNewSession())}>
              {t(needle ? 'sidebar.clearSearch' : 'sidebar.addSession')}
            </button>
          </div>
        {:else}
          <ul>
            {#each rows as row (row.folder?.id ?? row.host?.id)}
              <li style:padding-left="{row.depth * 12}px">
                {#if row.folder}
                  {@const folder = row.folder}
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <div class="row folder" class:drag-over={dragOver === folder.id} {...dragProps(folder.id)}>
                    <button
                      type="button"
                      class="row-main"
                      aria-expanded={!!needle || !closedFolders.has(folder.id)}
                      onclick={() => (closedFolders.has(folder.id) ? closedFolders.delete(folder.id) : closedFolders.add(folder.id))}
                    >
                      <Icon name={needle || !closedFolders.has(folder.id) ? 'chevron-down' : 'chevron-right'} size={12} />
                      <span class="name">{folder.name}</span>
                    </button>
                    <button type="button" class="icon-button" onclick={() => onNewSession(folder.id)} aria-label="{t('sidebar.addToFolder')} ({folder.name})" title="{t('sidebar.addToFolder')} ({folder.name})">
                      <Icon name="plus" size={12} />
                    </button>
                  </div>
                {:else if row.host}
                  {@const host = row.host}
                  {@const status = workspace.statusOf(host.id)}
                  {@const unsaved = dirty.get(host.id)}
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <div
                    class="row"
                    draggable="true"
                    ondragstart={(event) => event.dataTransfer?.setData('text/plain', host.id)}
                    oncontextmenu={(event) => hostMenu(event, host)}
                  >
                    <button type="button" class="row-main" onclick={() => showHost(host.id)}>
                      <span class="status {status}"><Icon name={STATUS_ICONS[status]} /></span>
                      <span class="text">
                        <span class="name" id="host-{host.id}">{profileName(host, host.id)}</span>
                        <span class="address">{hostAddress(host)}</span>
                        {#if status !== 'offline'}
                          <span class="status {status}">{t(`shell.status.${status}`)}</span>
                        {/if}
                      </span>
                    </button>
                    {#if status === 'connected'}
                      <button type="button" class="icon-button" onclick={() => onDisconnect(host.id)} aria-label={t('shell.actions.disconnect')} aria-describedby="host-{host.id}" title={t('shell.actions.disconnect')}>
                        <Icon name="unplug" />
                      </button>
                    {:else if status === 'connecting'}
                      <button type="button" class="icon-button" onclick={() => workspace.cancelConnect(host.id)} aria-label={t('shell.actions.cancel')} aria-describedby="host-{host.id}" title={t('shell.actions.cancel')}>
                        <Icon name="close" />
                      </button>
                    {/if}
                    <button type="button" class="icon-button" onclick={(event) => hostMenu(event, host)} aria-haspopup="menu" aria-label={t('shell.rail.hostActions')} aria-describedby="host-{host.id}" title={t('shell.rail.hostActions')}>
                      <Icon name="more" />
                    </button>
                  </div>
                  {#if unsaved}
                    <button type="button" class="unsaved" onclick={() => workspace.showFiles(host.id)} title={unsaved}>
                      <Icon name="alert" size={12} />
                      <span>{t('shell.rail.unsaved', { name: baseName(unsaved, false) })}</span>
                    </button>
                  {/if}
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </nav>

  <div class="foot">
    <button type="button" class="icon-button" onclick={() => dispatch('app.settings', 'toolbar')} aria-label={t('toolbar.openSettings')} title={t('toolbar.openSettings')}>
      <Icon name="settings" />
    </button>
  </div>
</aside>

{#if menu}
  <ContextMenu items={menu.items} x={menu.x} y={menu.y} label={menu.label} onaction={menu.run} onclose={() => (menu = null)} />
{/if}

<ConfirmDialog
  open={deleting !== null}
  title={t('shell.confirm.deleteTitle')}
  message={deleting ? deleteMessage(deleting) : ''}
  confirmLabel={t('common.delete')}
  cancelLabel={t('common.cancel')}
  isDanger
  onconfirm={confirmDelete}
  oncancel={() => (deleting = null)}
/>

<style>
  .sidebar {
    display: flex;
    flex: none;
    flex-direction: column;
    width: 248px;
    min-height: 0;
    background: var(--bg-secondary);
    border-right: 1px solid var(--border-primary);
  }

  .sidebar.collapsed {
    width: 44px;
  }

  nav {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-2);
    gap: var(--space-1);
  }

  .collapsed nav {
    padding: var(--space-2) var(--space-1);
  }

  .strip {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-1);
  }

  .initials {
    font-size: var(--font-size-xs);
    font-weight: 700;
    text-transform: uppercase;
    border-color: var(--state-connected);
  }

  .head {
    display: flex;
    align-items: center;
    gap: 2px;
  }

  h2 {
    flex: 1;
    min-width: 0;
    margin: 0;
    padding-left: var(--space-1);
    font-size: var(--font-size-s);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .search,
  .new-folder {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--text-tertiary);
  }

  .search {
    padding: 0 var(--space-1) 0 var(--space-2);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-s);
  }

  .search:focus-within {
    outline: 2px solid var(--focus-ring);
  }

  input {
    flex: 1;
    min-width: 0;
    height: 28px;
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font: inherit;
    font-size: var(--font-size-s);
  }

  input::placeholder {
    color: var(--text-tertiary);
  }

  .search input:focus {
    outline: none;
  }

  input::-webkit-search-cancel-button {
    display: none;
  }

  .new-folder input {
    padding: 0 var(--space-2);
    background: var(--bg-primary);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-s);
  }

  .matches {
    margin: 0;
    padding-left: var(--space-1);
    color: var(--text-tertiary);
    font-size: var(--font-size-xs);
  }

  .matches:empty {
    display: none;
  }

  .hosts {
    flex: 1;
    border-radius: var(--radius-s);
  }

  .drag-over {
    outline: 2px dashed var(--focus-ring);
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .row,
  .local {
    display: flex;
    align-items: center;
    border-radius: var(--radius-s);
  }

  .local {
    border-bottom: 1px solid var(--border-primary);
    padding-bottom: var(--space-1);
  }

  .row:hover,
  .local:hover {
    background: var(--bg-hover);
  }

  .row-main {
    display: flex;
    flex: 1;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    padding: var(--space-1) var(--space-2);
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font: inherit;
    font-size: var(--font-size-s);
    text-align: left;
    cursor: pointer;
  }

  .row-main:focus-visible {
    outline-offset: -2px;
  }

  .folder .row-main {
    font-weight: 600;
  }

  .text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .name,
  .address {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .address {
    color: var(--text-secondary);
    font-size: var(--font-size-xs);
  }

  .status {
    display: inline-flex;
    flex: none;
    color: var(--state-offline);
    font-size: var(--font-size-xs);
  }

  .status.connected {
    color: var(--state-connected);
  }

  .status.connecting {
    color: var(--state-connecting);
  }

  .status.lost,
  .status.failed {
    color: var(--state-lost);
  }

  .unsaved {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    width: 100%;
    padding: 2px var(--space-2) var(--space-1) var(--space-6);
    border: 0;
    background: transparent;
    color: var(--warning);
    font: inherit;
    font-size: var(--font-size-xs);
    text-align: left;
    overflow-wrap: anywhere;
    cursor: pointer;
  }

  .unsaved:hover {
    text-decoration: underline;
  }

  .empty {
    padding: var(--space-4) var(--space-2);
    color: var(--text-secondary);
    text-align: center;
  }

  .error {
    margin: 0;
    padding: var(--space-1) var(--space-2);
    color: var(--error);
    font-size: var(--font-size-s);
    overflow-wrap: anywhere;
  }

  .foot {
    display: flex;
    flex: none;
    justify-content: flex-start;
    padding: var(--space-1) var(--space-2);
    border-top: 1px solid var(--border-primary);
  }

  .collapsed .foot {
    justify-content: center;
  }
</style>
