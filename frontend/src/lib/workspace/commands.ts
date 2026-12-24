// Connects the command ids to the workspace. Window-level actions come from the shell.

import type { AppHost } from '$lib/commands/app'
import type { Workspace } from './workspace.svelte'
import { findLeaf, leaves, type Direction, type Side } from './tree'

export type WindowActions = Pick<
  AppHost,
  | 'toggleSidebar' | 'toggleSnippets' | 'toggleTheme' | 'openPalette' | 'toggleSettings' | 'newSession'
  | 'importSessions' | 'toggleFullscreen' | 'quit' | 'showAbout' | 'checkUpdates'
> & { disconnect(profileId: string): void }

const SIDES: Record<Direction, Side> = { left: 'left', right: 'right', up: 'top', down: 'bottom' }

export function commandHost(workspace: Workspace, actions: WindowActions): AppHost {
  const { store } = workspace
  const focused = () => workspace.focusedLeaf()
  const profile = () => focused()?.profileId ?? null

  return {
    ...actions,
    tabCount: () => store.tabs.length,
    cycleTab: (step) => (step > 0 ? store.nextTab() : store.previousTab()),
    selectTab: (index) => store.selectTab(index),
    closeTab: () => workspace.closeTab(),
    canReopenTab: () => store.canReopen,
    reopenTab: () => workspace.reopenTab(),
    duplicateTab: () => workspace.duplicateTab(),
    newLocalTab: () => void workspace.openLocal(),
    onHost: () => !!profile(),
    newHostTab: () => {
      const id = profile()
      if (id) workspace.openHost(id)
    },

    split: (side) => workspace.split(side),
    hasNeighbor: (direction) => store.neighbor(direction) !== null,
    focusPane: (direction) => store.focusDirection(direction),
    canResize: (direction) => {
      const tab = store.activeTab
      if (!tab) return false
      const axis = direction === 'left' || direction === 'right' ? 'row' : 'column'
      const moves = (node: typeof tab.root): boolean =>
        node.type === 'split' &&
        ((node.direction === axis && !!findLeaf(node, tab.focusedLeafId)) || moves(node.first) || moves(node.second))
      return moves(tab.root)
    },
    resizePane: (direction) => store.resize(direction),
    paneCount: () => (store.activeTab ? leaves(store.activeTab.root).length : 0),
    equalizePanes: () => store.equalize(),
    zoomPane: () => store.toggleZoom(),
    movePane: (direction) => {
      const leaf = focused()
      const target = store.neighbor(direction)
      if (leaf && target) store.move(leaf.id, target, SIDES[direction])
    },
    movePaneToNewTab: () => {
      const leaf = focused()
      if (leaf) store.moveToTab(leaf.id, null)
    },
    closePane: () => workspace.closeLeaf(),
    canReconnect: () => {
      const leaf = focused()
      if (!leaf?.profileId) return false
      return store.runtimeOf(leaf.id).state !== 'live' && workspace.statusOf(leaf.profileId) !== 'connecting'
    },
    reconnect: () => {
      const leaf = focused()
      if (leaf) workspace.requestLeaf(leaf.id)
    },
    canDisconnect: () => {
      const id = profile()
      return !!id && ['connected', 'connecting'].includes(workspace.statusOf(id))
    },
    disconnect: () => {
      const id = profile()
      if (id) actions.disconnect(id)
    },

    view: () => workspace.view,
    showView: (view) => (workspace.view = view),
  }
}
