<script lang="ts">
  import ContextMenu from '../common/ContextMenu.svelte'
  import { commandItems, type MenuRow } from '$lib/commands/menu-items'
  import { dispatch } from '$lib/commands/registry'
  import { t } from '$lib/utils/i18n'
  import { leaves } from '$lib/workspace/tree'
  import type { Workspace } from '$lib/workspace/workspace.svelte'

  let { workspace }: { workspace: Workspace } = $props()

  const ACTIONS = [
    'terminal.copy', 'terminal.paste', 'terminal.search', null,
    'pane.splitRight', 'pane.splitDown', 'pane.zoom', 'pane.equalize', null,
    'pane.moveLeft', 'pane.moveRight', 'pane.moveUp', 'pane.moveDown', 'pane.moveToNewTab',
  ]
  const ENDING = [null, 'pane.reconnect', 'host.disconnect', 'pane.close']
  const MOVE = 'move-tab:'

  let menu = $state.raw<{ x: number; y: number; items: MenuRow[] } | null>(null)

  export function open(leafId: string, x: number, y: number) {
    const { store } = workspace
    // The commands act on the focused pane, so focus the one that was asked.
    store.focus(leafId)
    const others = store.tabs.filter((tab) => tab.id !== store.activeTabId)
    menu = {
      x,
      y,
      items: [
        ...commandItems(ACTIONS),
        ...others.map((tab) => ({
          label: t('shell.pane.moveToTab', { title: leaves(tab.root)[0].title }),
          action: MOVE + tab.id,
        })),
        ...commandItems(ENDING),
      ],
    }
  }

  function run(action: string) {
    if (!action.startsWith(MOVE)) return void dispatch(action, 'menu')
    const leaf = workspace.focusedLeaf()
    if (leaf) workspace.store.moveToTab(leaf.id, action.slice(MOVE.length))
  }
</script>

{#if menu}
  <ContextMenu items={menu.items} x={menu.x} y={menu.y} label={t('shell.pane.menu')} onaction={run} onclose={() => (menu = null)} />
{/if}
