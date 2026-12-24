<script lang="ts" module>
  import type { Leaf } from '$lib/workspace/tree'
  import type { LeafRuntime } from '$lib/workspace/store.svelte'

  export interface PaneContext {
    leaf: Leaf
    tabId: string
    runtime: LeafRuntime
    /** On screen: in the active tab and not hidden behind a zoomed pane. */
    visible: boolean
    /** Visible and holding the tab's focus; pass as `isActive` to a terminal. */
    focused: boolean
    hostLabel: string
  }
</script>

<script lang="ts">
  import type { Snippet } from 'svelte'
  import Icon from '../common/Icon.svelte'
  import { t } from '$lib/utils/i18n'
  import type { WorkspaceStore } from '$lib/workspace/store.svelte'
  import { computeLayout, leaves, DIVIDER_SIZE, type Divider, type Rect, type Size } from '$lib/workspace/tree'

  let {
    store,
    content,
    hostLabel = (leaf: Leaf) => (leaf.kind === 'local' ? t('workspace.localShell') : leaf.title),
    visible = true,
    onClosePane,
  }: {
    store: WorkspaceStore
    /**
     * Body of a pane. It stays mounted for as long as the leaf exists, so
     * mount the terminal whenever `runtime.channelId` is set, whatever the state.
     */
    content: Snippet<[PaneContext]>
    hostLabel?: (leaf: Leaf) => string
    /** False while another view covers the workspace. */
    visible?: boolean
    onClosePane?: (leafId: string) => void
  } = $props()

  let width = $state(0)
  let height = $state(0)
  // The last real size, so that hiding the container does not resize terminals.
  let size = $state.raw<Size | null>(null)
  let root: HTMLDivElement
  let dragging = $state<string | null>(null)

  $effect(() => {
    if (width > 0 && height > 0) {
      // A local copy: reading `size` back here would make the effect loop.
      const measured = { width, height }
      size = measured
      store.setViewport(measured)
    }
  })

  const layouts = $derived.by(() => {
    if (!size) return []
    const bounds: Rect = { x: 0, y: 0, ...size }
    return store.tabs.map((tab) => ({ tab, bounds, ...computeLayout(tab.root, bounds) }))
  })

  // One flat list over every tab. Ordering by leaf id means Svelte never has to
  // reorder the DOM when panes move, which would drop focus and scroll position.
  const panes = $derived(
    layouts
      .flatMap(({ tab, bounds, leaves: rects }) => {
        const all = leaves(tab.root)
        return all.map((leaf) => {
          const onScreen =
            visible && tab.id === store.activeTabId && (!tab.zoomedLeafId || tab.zoomedLeafId === leaf.id)
          return {
            leaf,
            tabId: tab.id,
            rect: tab.zoomedLeafId === leaf.id ? bounds : rects.get(leaf.id)!,
            visible: onScreen,
            focused: onScreen && tab.focusedLeafId === leaf.id,
            multiple: all.length > 1,
            zoomed: tab.zoomedLeafId === leaf.id,
          }
        })
      })
      .sort((a, b) => (a.leaf.id < b.leaf.id ? -1 : 1)),
  )

  const dividers = $derived.by(() => {
    const active = layouts.find(({ tab }) => tab.id === store.activeTabId)
    return visible && active && !active.tab.zoomedLeafId ? active.dividers : []
  })

  const box = (rect: Rect) =>
    `left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px`

  function close(leafId: string) {
    if (onClosePane) onClosePane(leafId)
    else store.closeLeaf(leafId)
  }

  function dragTo(event: PointerEvent, divider: Divider) {
    if (dragging !== divider.splitId) return
    const origin = root.getBoundingClientRect()
    const row = divider.direction === 'row'
    const start = row ? origin.left + divider.area.x : origin.top + divider.area.y
    const extent = (row ? divider.area.width : divider.area.height) - DIVIDER_SIZE
    if (extent <= 0) return
    const position = (row ? event.clientX : event.clientY) - start - DIVIDER_SIZE / 2
    store.setRatio(divider.splitId, position / extent)
  }

  function startDrag(event: PointerEvent, divider: Divider) {
    if (event.button !== 0) return
    event.preventDefault()
    const handle = event.currentTarget as HTMLElement
    handle.focus()
    handle.setPointerCapture(event.pointerId)
    dragging = divider.splitId
  }

  function handleKey(event: KeyboardEvent, divider: Divider) {
    if (event.ctrlKey || event.altKey || event.metaKey) return
    const row = divider.direction === 'row'
    const step = event.shiftKey ? 0.1 : 0.02
    const targets: Record<string, number> = {
      [row ? 'ArrowLeft' : 'ArrowUp']: divider.ratio - step,
      [row ? 'ArrowRight' : 'ArrowDown']: divider.ratio + step,
      Home: divider.minRatio,
      End: divider.maxRatio,
      Enter: 0.5,
    }
    if (!(event.key in targets)) return
    event.preventDefault()
    event.stopPropagation()
    store.setRatio(divider.splitId, targets[event.key])
  }
</script>

<div class="split-view" bind:this={root} bind:clientWidth={width} bind:clientHeight={height}>
  {#each panes as pane (pane.leaf.id)}
    {@const runtime = store.runtimeOf(pane.leaf.id)}
    {@const label = hostLabel(pane.leaf)}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="pane"
      class:hidden={!pane.visible}
      class:focused={pane.focused && pane.multiple}
      style={box(pane.rect)}
      data-leaf-id={pane.leaf.id}
      role={pane.multiple ? 'group' : undefined}
      aria-label={pane.multiple
        ? t('workspace.paneLabel', { host: label, state: t(`workspace.state.${runtime.state}`) })
        : undefined}
      onpointerdowncapture={() => store.focus(pane.leaf.id)}
      onfocusin={() => pane.visible && store.focus(pane.leaf.id)}
    >
      {#if pane.multiple}
        <div class="header">
          <span class="host" title={label}>{label}</span>
          <span class="state {runtime.state}">{t(`workspace.state.${runtime.state}`)}</span>
          <button
            type="button"
            aria-label={t(pane.zoomed ? 'workspace.unzoomPane' : 'workspace.zoomPane', { host: label })}
            title={t(pane.zoomed ? 'workspace.unzoomPane' : 'workspace.zoomPane', { host: label })}
            aria-pressed={pane.zoomed}
            onclick={() => store.toggleZoom(pane.leaf.id)}
          >
            <span aria-hidden="true">⤢</span>
          </button>
          <button
            type="button"
            aria-label={t('workspace.closePane', { host: label })}
            title={t('workspace.closePane', { host: label })}
            onclick={() => close(pane.leaf.id)}
          >
            <Icon name="close" size={12} />
          </button>
        </div>
      {/if}
      <div class="body">
        {@render content({
          leaf: pane.leaf,
          tabId: pane.tabId,
          runtime,
          visible: pane.visible,
          focused: pane.focused,
          hostLabel: label,
        })}
      </div>
    </div>
  {/each}

  {#each dividers as divider (divider.splitId)}
    <!-- A focusable separator is an interactive widget (WAI-ARIA window splitter). -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="divider {divider.direction}"
      class:dragging={dragging === divider.splitId}
      style={box(divider.rect)}
      role="separator"
      tabindex="0"
      aria-label={t('workspace.resizePanes')}
      aria-orientation={divider.direction === 'row' ? 'vertical' : 'horizontal'}
      aria-valuenow={Math.round(divider.ratio * 100)}
      aria-valuemin={Math.round(divider.minRatio * 100)}
      aria-valuemax={Math.round(divider.maxRatio * 100)}
      onpointerdown={(event) => startDrag(event, divider)}
      onpointermove={(event) => dragTo(event, divider)}
      onlostpointercapture={() => (dragging = null)}
      ondblclick={() => store.setRatio(divider.splitId, 0.5)}
      onkeydown={(event) => handleKey(event, divider)}
    ></div>
  {/each}

  {#if store.notice || store.saveFailed}
    <div class="notice" role="status">
      {#if store.notice}
        <span>
          {t(`workspace.notice.${store.notice.kind}`)}
          {#if store.notice.backupPath}
            {t('workspace.notice.backup', { path: store.notice.backupPath })}
          {/if}
        </span>
        <button type="button" onclick={() => store.dismissNotice()}>{t('workspace.notice.dismiss')}</button>
      {:else}
        <span>{t('workspace.notice.saveFailed')}</span>
      {/if}
    </div>
  {/if}
</div>

<style>
  .split-view {
    position: relative;
    width: 100%;
    height: 100%;
    overflow: hidden;
    /* Pane geometry is physical; mirroring would separate panes from dividers. */
    direction: ltr;
    background: var(--bg-primary);
  }

  .pane {
    position: absolute;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .pane.hidden {
    visibility: hidden;
    pointer-events: none;
  }

  .pane.focused::after {
    content: '';
    position: absolute;
    inset: 0;
    border: 2px solid var(--accent);
    pointer-events: none;
    z-index: 3;
  }

  .header {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
    padding: 2px 6px;
    font-size: 11px;
    background: var(--bg-secondary);
    border-bottom: 1px solid var(--border-primary);
    color: var(--text-primary);
    white-space: nowrap;
  }

  .host {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font-weight: 600;
  }

  .state {
    color: var(--text-secondary);
  }

  .state.lost {
    color: var(--error);
  }

  .body {
    flex: 1;
    min-width: 0;
    min-height: 0;
    position: relative;
  }

  button {
    display: inline-flex;
    align-items: center;
    background: transparent;
    border: 0;
    border-radius: 3px;
    padding: 2px 4px;
    color: var(--text-secondary);
    cursor: pointer;
    font: inherit;
  }

  button:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }

  button:focus-visible,
  .divider:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .divider {
    position: absolute;
    z-index: 4;
    background: var(--border-primary);
    touch-action: none;
  }

  .divider.row {
    cursor: col-resize;
  }

  .divider.column {
    cursor: row-resize;
  }

  .divider:hover,
  .divider:focus-visible,
  .divider.dragging {
    background: var(--accent);
  }

  .notice {
    position: absolute;
    right: 8px;
    bottom: 8px;
    max-width: min(480px, calc(100% - 16px));
    z-index: 5;
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 8px 12px;
    font-size: 12px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-primary);
    border-radius: 6px;
    color: var(--text-primary);
    overflow-wrap: anywhere;
  }
</style>
