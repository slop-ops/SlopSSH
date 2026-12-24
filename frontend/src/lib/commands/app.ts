// Application, tab, pane and view commands. The shell supplies the behaviour.

import type { Direction } from '$lib/workspace/tree'
import { registerCommands, type Command, type CommandContext, type CommandSource } from './registry'

export type View = 'terminal' | 'files' | 'tools'
export type SplitSide = 'right' | 'bottom'

export interface AppHost {
  tabCount(): number
  cycleTab(step: 1 | -1): void
  selectTab(index: number): void
  closeTab(): void
  canReopenTab(): boolean
  reopenTab(): void
  duplicateTab(): void
  newLocalTab(): void
  /** True when the focused pane belongs to a saved host. */
  onHost(): boolean
  newHostTab(): void

  split(side: SplitSide): void
  /** True when another pane lies in that direction of the focused one. */
  hasNeighbor(direction: Direction): boolean
  focusPane(direction: Direction): void
  /** True when a divider near the focused pane moves along that direction. */
  canResize(direction: Direction): boolean
  resizePane(direction: Direction): void
  /** Panes in the active tab. */
  paneCount(): number
  equalizePanes(): void
  zoomPane(): void
  movePane(direction: Direction): void
  movePaneToNewTab(): void
  closePane(): void
  canReconnect(): boolean
  reconnect(): void
  canDisconnect(): boolean
  disconnect(): void

  view(): View
  showView(view: View): void
  toggleSidebar(): void
  toggleSnippets(): void
  toggleTheme(): void
  openPalette(): void
  toggleSettings(): void
  newSession(): void
  importSessions(): void
  toggleFullscreen(): void
  quit(): void
  showAbout(): void
  checkUpdates(): void
}

type Options = Partial<Omit<Command, 'id' | 'titleKey' | 'run'>>

function command(
  id: string,
  title: string,
  run: (source: CommandSource) => void,
  options: Options = {},
): Command {
  const contexts: CommandContext[] = options.contexts ?? ['global']
  return { id, titleKey: `keys.commands.${title}`, run, ...options, contexts }
}

const DIRECTIONS: [Direction, string][] = [['left', 'Left'], ['right', 'Right'], ['up', 'Up'], ['down', 'Down']]

export function appCommands(host: AppHost): Command[] {
  const terminal: CommandContext[] = ['terminal']
  const inTerminal = () => host.view() === 'terminal'
  const hasPane = () => inTerminal() && host.tabCount() > 0
  const split = () => hasPane() && host.paneCount() > 1

  const perDirection = (
    verb: 'focus' | 'resize' | 'move',
    modifiers: string,
    enabled: (direction: Direction) => boolean,
    run: (direction: Direction) => void,
  ) =>
    DIRECTIONS.map(([direction, name]) =>
      command(`pane.${verb}${name}`, `pane${verb[0].toUpperCase()}${verb.slice(1)}${name}`, () => run(direction), {
        contexts: terminal,
        defaultBinding: `${modifiers}+Arrow${name}`,
        // A disabled command leaves its key to the shell.
        enabled: () => hasPane() && enabled(direction),
      }))

  const view = (id: string, title: string, target: View, binding: string) =>
    command(id, title,
      // Pressing the key again goes back to the terminal; a menu or button does not.
      (source) => host.showView(source === 'key' && host.view() === target ? 'terminal' : target),
      { defaultBinding: binding })

  return [
    // Registered before tab.newLocal so the shared key opens a tab on the current host.
    command('tab.newSsh', 'tabNewSsh', () => host.newHostTab(), {
      defaultBinding: 'Mod+Shift+T', enabled: () => host.onHost(), sharesBindingWith: 'tab.newLocal',
    }),
    command('tab.newLocal', 'tabNewLocal', () => host.newLocalTab(), { defaultBinding: 'Mod+Shift+T' }),
    command('tab.next', 'tabNext', () => host.cycleTab(1), {
      contexts: terminal, defaultBinding: 'Ctrl+Tab', enabled: () => host.tabCount() > 1,
    }),
    command('tab.prev', 'tabPrev', () => host.cycleTab(-1), {
      contexts: terminal, defaultBinding: 'Ctrl+Shift+Tab', enabled: () => host.tabCount() > 1,
    }),
    ...Array.from({ length: 9 }, (_, index) =>
      command(`tab.select${index + 1}`, `tabSelect${index + 1}`, () => host.selectTab(index), {
        defaultBinding: `Alt+${index + 1}`,
        enabled: () => host.tabCount() > index,
      })),
    command('tab.reopen', 'tabReopen', () => host.reopenTab(), {
      defaultBinding: 'Mod+Shift+Z', enabled: () => host.canReopenTab(),
    }),
    command('tab.duplicate', 'tabDuplicate', () => host.duplicateTab(), { enabled: () => host.tabCount() > 0 }),
    command('tab.close', 'tabClose', () => host.closeTab(), {
      contexts: terminal, defaultBinding: 'Mod+Shift+W', enabled: () => host.tabCount() > 0,
    }),

    command('pane.splitRight', 'paneSplitRight', () => host.split('right'), {
      contexts: terminal, defaultBinding: 'Mod+Shift+D', enabled: hasPane,
    }),
    command('pane.splitDown', 'paneSplitDown', () => host.split('bottom'), {
      contexts: terminal, defaultBinding: 'Mod+Shift+S', enabled: hasPane,
    }),
    ...perDirection('focus', 'Mod+Shift', (d) => host.hasNeighbor(d), (d) => host.focusPane(d)),
    ...perDirection('resize', 'Alt+Shift', (d) => host.canResize(d), (d) => host.resizePane(d)),
    ...perDirection('move', 'Mod+Alt+Shift', (d) => host.hasNeighbor(d), (d) => host.movePane(d)),
    command('pane.moveToNewTab', 'paneMoveToNewTab', () => host.movePaneToNewTab(), {
      contexts: terminal, defaultBinding: 'Mod+Shift+M', enabled: split,
    }),
    command('pane.equalize', 'paneEqualize', () => host.equalizePanes(), {
      contexts: terminal, defaultBinding: 'Alt+Shift+=', enabled: split,
    }),
    command('pane.zoom', 'paneZoom', () => host.zoomPane(), {
      contexts: terminal, defaultBinding: 'Mod+Shift+Enter', enabled: split,
    }),
    command('pane.close', 'paneClose', () => host.closePane(), {
      contexts: terminal, defaultBinding: 'Mod+Shift+X', enabled: hasPane,
    }),
    command('pane.reconnect', 'paneReconnect', () => host.reconnect(), { enabled: () => host.canReconnect() }),
    command('host.disconnect', 'hostDisconnect', () => host.disconnect(), { enabled: () => host.canDisconnect() }),

    view('view.terminal', 'viewTerminal', 'terminal', 'Mod+Shift+J'),
    view('view.files', 'viewFiles', 'files', 'Mod+Shift+E'),
    view('view.tools', 'viewTools', 'tools', 'Mod+Shift+L'),
    command('view.toggleSidebar', 'viewToggleSidebar', () => host.toggleSidebar(), {
      defaultBinding: 'Mod+Shift+B',
    }),
    command('view.snippets', 'viewSnippets', () => host.toggleSnippets(), { enabled: hasPane }),

    command('app.palette', 'appPalette', () => host.openPalette(), {
      defaultBinding: 'Mod+Shift+P', palette: false,
    }),
    command('app.settings', 'appSettings', () => host.toggleSettings(), { defaultBinding: 'Mod+,' }),
    command('app.newSession', 'appNewSession', () => host.newSession(), { defaultBinding: 'Mod+Shift+N' }),
    command('app.import', 'appImport', () => host.importSessions()),
    command('app.fullscreen', 'appFullscreen', () => host.toggleFullscreen(), { defaultBinding: 'F11' }),
    command('app.toggleTheme', 'appToggleTheme', () => host.toggleTheme()),
    command('app.about', 'appAbout', () => host.showAbout()),
    command('app.checkUpdates', 'appCheckUpdates', () => host.checkUpdates()),
    command('app.quit', 'appQuit', () => host.quit()),
  ]
}

export function registerAppCommands(host: AppHost): () => void {
  return registerCommands(appCommands(host))
}
