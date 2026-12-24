// Commands that act on the focused terminal.

import { activeTerminal, type TerminalHandle } from '$lib/terminal/active'
import { registerCommands, type Command } from './registry'

function command(
  id: string,
  title: string,
  defaultBinding: string | string[] | null,
  run: (terminal: TerminalHandle) => void,
): Command {
  return {
    id,
    titleKey: `keys.commands.${title}`,
    contexts: ['terminal'],
    defaultBinding,
    enabled: () => !!activeTerminal(),
    run: () => {
      const terminal = activeTerminal()
      if (terminal) run(terminal)
    },
  }
}

export function terminalCommands(): Command[] {
  return [
    command('terminal.copy', 'terminalCopy', 'Mod+Shift+C', (terminal) => terminal.copy()),
    command('terminal.paste', 'terminalPaste', 'Mod+Shift+V', (terminal) => terminal.paste()),
    command('terminal.selectAll', 'terminalSelectAll', null, (terminal) => terminal.selectAll()),
    command('terminal.search', 'terminalSearch', 'Mod+Shift+F', (terminal) => terminal.search()),
    command('terminal.clear', 'terminalClear', 'Mod+Shift+K', (terminal) => terminal.clear()),
    command('terminal.zoomIn', 'terminalZoomIn', ['Mod+=', 'Mod+Shift+=', 'Mod+Plus'],
      (terminal) => terminal.zoom(1)),
    command('terminal.zoomOut', 'terminalZoomOut', 'Mod+-', (terminal) => terminal.zoom(-1)),
    command('terminal.zoomReset', 'terminalZoomReset', 'Mod+0', (terminal) => terminal.zoom(0)),
  ]
}

export function registerTerminalCommands(): () => void {
  return registerCommands(terminalCommands())
}
