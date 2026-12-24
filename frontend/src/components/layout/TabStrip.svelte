<script lang="ts">
  import Icon from '../common/Icon.svelte'
  import ContextMenu from '../common/ContextMenu.svelte'
  import { commandItems, type MenuRow } from '$lib/commands/menu-items'
  import { dispatch } from '$lib/commands/registry'
  import { dirtyBuffers } from '$lib/stores/editors.svelte'
  import { t } from '$lib/utils/i18n'
  import type { Workspace } from '$lib/workspace/workspace.svelte'
  import { findLeaf, leaves, type Tab } from '$lib/workspace/tree'

  let {
    workspace,
    snippetsOpen,
    onToggleSidebar,
    sidebarShown,
  }: {
    workspace: Workspace
    snippetsOpen: boolean
    sidebarShown: boolean
    onToggleSidebar: () => void
  } = $props()

  const MORE = [
    'terminal.search', 'terminal.clear', 'terminal.zoomIn', 'terminal.zoomOut', 'terminal.zoomReset', null,
    'pane.splitRight', 'pane.splitDown', 'pane.zoom', 'pane.moveToNewTab', 'pane.equalize',
    'tab.duplicate', 'tab.reopen', 'host.disconnect', null,
    'app.palette', 'app.newSession', 'app.import', 'app.toggleTheme', 'app.settings', 'app.about',
    'app.checkUpdates',
  ]
  const VIEWS = ['terminal', 'files', 'tools'] as const

  let store = $derived(workspace.store)
  let dirtyHosts = $derived(new Set(dirtyBuffers().map((file) => file.sessionId)))
  let menu = $state.raw<{
    x: number
    y: number
    label: string
    items: MenuRow[]
    run: (action: string) => void
  } | null>(null)
  let list = $state<HTMLDivElement>()

  // Keeps the selected tab in view when many are open.
  $effect(() => {
    const id = store.activeTabId
    list?.querySelector(`[data-tab-id="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  })

  function describe(tab: Tab) {
    const all = leaves(tab.root)
    const focused = findLeaf(tab.root, tab.focusedLeafId) ?? all[0]
    return {
      title: focused.title,
      others: all.length - 1,
      lost: all.some((leaf) => ['lost', 'failed'].includes(store.runtimeOf(leaf.id).state)),
      unsaved: all.some((leaf) => leaf.profileId !== null && dirtyHosts.has(leaf.profileId)),
    }
  }

  function below(event: MouseEvent) {
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
    return { x: box.left, y: box.bottom + 2 }
  }

  function openNewTabMenu(event: MouseEvent) {
    const profileId = workspace.focusedLeaf()?.profileId
    const items: MenuRow[] = [
      { label: t('shell.empty.local'), action: 'local' },
      ...(profileId ? [{ label: t('shell.tabs.newOnHost', { host: workspace.nameOf(profileId) }), action: 'host' }] : []),
      { label: '', separator: true },
      { label: t('shell.tabs.newSession'), action: 'session' },
    ]
    menu = {
      ...below(event),
      label: t('shell.tabs.new'),
      items,
      run: (action) => {
        if (action === 'local') workspace.openLocal()
        else if (action === 'host' && profileId) workspace.openHost(profileId)
        else dispatch('app.newSession', 'menu')
      },
    }
  }

  function openMore(event: MouseEvent) {
    menu = {
      ...below(event),
      label: t('shell.tabs.more'),
      items: commandItems(MORE),
      run: (action) => void dispatch(action, 'toolbar'),
    }
  }

  function openTabMenu(event: MouseEvent, tab: Tab) {
    event.preventDefault()
    menu = {
      x: event.clientX,
      y: event.clientY,
      label: t('shell.tabs.actions'),
      items: [
        { label: t('keys.commands.tabDuplicate'), action: 'duplicate' },
        { label: t('keys.commands.tabClose'), action: 'close' },
      ],
      run: (action) => {
        store.setActiveTab(tab.id)
        if (action === 'close') workspace.closeTab(tab.id)
        else workspace.duplicateTab()
      },
    }
  }

  function select(event: MouseEvent, tab: Tab) {
    // The close mark is not a button of its own: a tab may not contain one.
    if ((event.target as Element).closest('[data-close]')) return workspace.closeTab(tab.id)
    workspace.view = 'terminal'
    store.setActiveTab(tab.id)
  }

  /** Arrows move between tabs without activating; Enter or Space activates. */
  function onTabKey(event: KeyboardEvent, tab: Tab) {
    if (event.ctrlKey || event.altKey || event.metaKey) return
    const tabs = [...(list?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])]
    const index = tabs.indexOf(event.currentTarget as HTMLElement)
    const target: Record<string, number> = {
      ArrowLeft: (index - 1 + tabs.length) % tabs.length,
      ArrowRight: (index + 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    }
    if (event.key in target) tabs[target[event.key]]?.focus()
    else if (event.key === 'Delete') workspace.closeTab(tab.id)
    else return
    event.preventDefault()
  }
</script>

<div class="tabstrip">
  <button
    type="button"
    class="icon-button"
    onclick={onToggleSidebar}
    aria-expanded={sidebarShown}
    aria-label={t(sidebarShown ? 'shell.rail.hide' : 'shell.rail.show')}
    title={t(sidebarShown ? 'shell.rail.hide' : 'shell.rail.show')}
  >
    <Icon name="panel" />
  </button>

  <div class="tabs">
    {#if store.tabs.length}
      <div class="list" role="tablist" aria-label={t('shell.tabs.label')} bind:this={list}>
        {#each store.tabs as tab (tab.id)}
          {@const info = describe(tab)}
          {@const active = tab.id === store.activeTabId}
          <button
            type="button"
            role="tab"
            class="tab"
            data-tab-id={tab.id}
            aria-selected={active}
            aria-keyshortcuts="Delete"
            tabindex={active ? 0 : -1}
            title={info.title}
            onclick={(event) => select(event, tab)}
            onauxclick={(event) => event.button === 1 && workspace.closeTab(tab.id)}
            oncontextmenu={(event) => openTabMenu(event, tab)}
            onkeydown={(event) => onTabKey(event, tab)}
          >
            {#if info.lost}
              <span class="lost"><Icon name="alert" size={12} /><span class="sr-only">{t('shell.tabs.lost')}</span></span>
            {/if}
            <span class="title">{info.title}</span>
            {#if info.others}<span class="count">+{info.others}</span>{/if}
            {#if info.unsaved}
              <span class="unsaved"><span aria-hidden="true" class="dot"></span><span class="sr-only">{t('shell.tabs.unsaved')}</span></span>
            {/if}
            <span class="close" data-close aria-hidden="true" title={t('shell.tabs.close')}><Icon name="close" size={12} /></span>
          </button>
        {/each}
      </div>
    {/if}
    <button type="button" class="icon-button" onclick={openNewTabMenu} aria-haspopup="menu" aria-label={t('shell.tabs.new')} title={t('shell.tabs.new')}>
      <Icon name="plus" />
    </button>
  </div>

  <div class="views" role="group" aria-label={t('shell.tabs.views')}>
    {#each VIEWS as view (view)}
      <button
        type="button"
        aria-pressed={workspace.view === view}
        onclick={() => dispatch(`view.${view}`, 'toolbar')}
      >
        {t(`toolbar.${view}`)}
      </button>
    {/each}
  </div>

  <button
    type="button"
    class="icon-button"
    aria-pressed={snippetsOpen}
    disabled={workspace.view !== 'terminal' || !store.tabs.length}
    onclick={() => dispatch('view.snippets', 'toolbar')}
    aria-label={t('terminal.snippets')}
    title={t('terminal.snippets')}
  >
    <Icon name="snippet" />
  </button>
  <button type="button" class="icon-button" onclick={openMore} aria-haspopup="menu" aria-label={t('shell.tabs.more')} title={t('shell.tabs.more')}>
    <Icon name="more" />
  </button>
</div>

{#if menu}
  <ContextMenu items={menu.items} x={menu.x} y={menu.y} label={menu.label} onaction={menu.run} onclose={() => (menu = null)} />
{/if}

<style>
  .tabstrip {
    display: flex;
    flex: none;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-1);
    min-height: var(--bar-height);
    padding: var(--space-1) var(--space-2);
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
  }

  /* Takes the free width; below that the view switch wraps to its own line. */
  .tabs {
    display: flex;
    flex: 1 1 10rem;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
  }

  .list {
    display: flex;
    min-width: 0;
    gap: 2px;
    overflow-x: auto;
    scrollbar-width: thin;
  }

  .tab {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: var(--space-1);
    max-width: 16rem;
    height: 28px;
    padding: 0 var(--space-1) 0 var(--space-3);
    border: 1px solid transparent;
    border-bottom: 2px solid transparent;
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: var(--font-size-s);
    cursor: pointer;
  }

  .tab:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .tab[aria-selected='true'] {
    background: var(--bg-primary);
    border-bottom-color: var(--accent-text);
    color: var(--text-primary);
  }

  .tab:focus-visible {
    outline-offset: -2px;
  }

  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .count,
  .close {
    color: var(--text-secondary);
  }

  .lost {
    display: inline-flex;
    color: var(--state-lost);
  }

  .dot {
    display: block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--warning);
  }

  .close {
    display: inline-flex;
    padding: 3px;
    border-radius: var(--radius-s);
  }

  .close:hover {
    background: var(--bg-active);
    color: var(--text-primary);
  }

  .views {
    display: flex;
    margin-left: auto;
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-s);
    overflow: hidden;
  }

  .views button {
    height: 26px;
    padding: 0 var(--space-3);
    border: 0;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: var(--font-size-s);
    cursor: pointer;
  }

  .views button:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  .views button[aria-pressed='true'] {
    background: var(--accent-solid);
    color: var(--on-accent);
  }

  .views button:focus-visible {
    outline-offset: -3px;
    outline-color: currentColor;
  }
</style>
