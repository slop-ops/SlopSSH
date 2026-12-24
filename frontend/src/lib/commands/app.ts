// Application, tab, pane and view commands. The shell supplies the behaviour.

import { registerCommands, type Command, type CommandContext, type CommandSource } from './registry'

export type View = 'terminal' | 'files' | 'tools'
export type SplitMode = 'none' | 'vertical' | 'horizontal'
export type Pane = 'primary' | 'secondary'

export interface AppHost {
  /** True when a connected (SSH) workspace is in front. */
  hasRemoteWorkspace(): boolean
  newLocalTab(): void
  newSshTab(): void
  tabCount(): number
  cycleTab(step: 1 | -1): void
  closeActiveTab(): void
  canReopenTab(): boolean
  reopenTab(): void
  workspaceCount(): number
  selectWorkspace(index: number): void
  splitMode(): SplitMode
  split(mode: SplitMode): void
  focusedPane(): Pane
  focusPane(pane: Pane): void
  resizeSplit(delta: number | 'equal'): void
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

export function appCommands(host: AppHost): Command[] {
  const terminal: CommandContext[] = ['terminal']
  const remote = () => host.hasRemoteWorkspace()
  const split = () => host.splitMode() !== 'none'

  const focus = (id: string, title: string, key: string, mode: SplitMode, from: Pane) =>
    command(id, title, () => host.focusPane(from === 'primary' ? 'secondary' : 'primary'), {
      contexts: terminal,
      defaultBinding: `Mod+Shift+${key}`,
      enabled: () => host.splitMode() === mode && host.focusedPane() === from,
    })
  const resize = (id: string, title: string, key: string, mode: SplitMode, delta: number) =>
    command(id, title, () => host.resizeSplit(delta), {
      contexts: terminal,
      defaultBinding: `Alt+Shift+${key}`,
      enabled: () => host.splitMode() === mode,
    })
  const view = (id: string, title: string, target: View, binding: string) =>
    command(id, title,
      // Pressing the key again goes back to the terminal; a menu or button does not.
      (source) => host.showView(source === 'key' && host.view() === target ? 'terminal' : target),
      { defaultBinding: binding, enabled: remote })

  return [
    // Registered before tab.newLocal so the shared key opens a tab on the current host.
    command('tab.newSsh', 'tabNewSsh', () => host.newSshTab(), {
      defaultBinding: 'Mod+Shift+T', enabled: remote, sharesBindingWith: 'tab.newLocal',
    }),
    command('tab.newLocal', 'tabNewLocal', () => host.newLocalTab(), { defaultBinding: 'Mod+Shift+T' }),
    command('tab.next', 'tabNext', () => host.cycleTab(1), {
      contexts: terminal, defaultBinding: 'Ctrl+Tab', enabled: () => host.tabCount() > 1,
    }),
    command('tab.prev', 'tabPrev', () => host.cycleTab(-1), {
      contexts: terminal, defaultBinding: 'Ctrl+Shift+Tab', enabled: () => host.tabCount() > 1,
    }),
    ...Array.from({ length: 9 }, (_, index) =>
      command(`tab.select${index + 1}`, `tabSelect${index + 1}`, () => host.selectWorkspace(index), {
        defaultBinding: `Alt+${index + 1}`,
        enabled: () => host.workspaceCount() > index,
      })),
    command('tab.reopen', 'tabReopen', () => host.reopenTab(), {
      defaultBinding: 'Mod+Shift+Z', enabled: () => host.canReopenTab(),
    }),
    command('tab.close', 'tabClose', () => host.closeActiveTab(), {
      contexts: terminal, defaultBinding: 'Mod+Shift+W', enabled: () => host.tabCount() > 0,
    }),

    command('pane.splitRight', 'paneSplitRight', () => host.split('vertical'), {
      contexts: terminal, defaultBinding: 'Mod+Shift+D', enabled: remote,
    }),
    command('pane.splitDown', 'paneSplitDown', () => host.split('horizontal'), {
      contexts: terminal, defaultBinding: 'Mod+Shift+S', enabled: remote,
    }),
    focus('pane.focusLeft', 'paneFocusLeft', 'ArrowLeft', 'vertical', 'secondary'),
    focus('pane.focusRight', 'paneFocusRight', 'ArrowRight', 'vertical', 'primary'),
    focus('pane.focusUp', 'paneFocusUp', 'ArrowUp', 'horizontal', 'secondary'),
    focus('pane.focusDown', 'paneFocusDown', 'ArrowDown', 'horizontal', 'primary'),
    resize('pane.resizeLeft', 'paneResizeLeft', 'ArrowLeft', 'vertical', -5),
    resize('pane.resizeRight', 'paneResizeRight', 'ArrowRight', 'vertical', 5),
    resize('pane.resizeUp', 'paneResizeUp', 'ArrowUp', 'horizontal', -5),
    resize('pane.resizeDown', 'paneResizeDown', 'ArrowDown', 'horizontal', 5),
    command('pane.equalize', 'paneEqualize', () => host.resizeSplit('equal'), {
      contexts: terminal, defaultBinding: 'Alt+Shift+=', enabled: split,
    }),
    command('pane.close', 'paneClose', () => host.split('none'), {
      contexts: terminal, defaultBinding: 'Mod+Shift+X', enabled: split,
    }),

    view('view.terminal', 'viewTerminal', 'terminal', 'Mod+Shift+J'),
    view('view.files', 'viewFiles', 'files', 'Mod+Shift+E'),
    view('view.tools', 'viewTools', 'tools', 'Mod+Shift+L'),
    command('view.toggleSidebar', 'viewToggleSidebar', () => host.toggleSidebar(), {
      defaultBinding: 'Mod+Shift+B',
    }),
    command('view.snippets', 'viewSnippets', () => host.toggleSnippets(), {
      enabled: () => host.view() === 'terminal' && host.tabCount() > 0,
    }),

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
