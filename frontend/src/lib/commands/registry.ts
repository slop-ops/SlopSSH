// Every user action is a command; menus, toolbar, palette and keys all dispatch here.

export type CommandContext = 'global' | 'terminal' | 'files' | 'tools'
export type CommandSource = 'key' | 'menu' | 'toolbar' | 'palette'

export interface Command {
  id: string
  titleKey: string
  /** Shown instead of `titleKey` when the name is data, such as a plugin's. */
  title?: string
  contexts: CommandContext[]
  /** "Mod+Shift+T", a chord "Ctrl+K Ctrl+T", several of those, or none. */
  defaultBinding?: string | string[] | null
  enabled?: () => boolean
  run: (source: CommandSource) => void
  /** Id of a command this one intentionally shares a default binding with. */
  sharesBindingWith?: string
  /** False keeps the command out of the palette. */
  palette?: boolean
}

const commands = new Map<string, Command>()

export function registerCommand(command: Command): () => void {
  commands.set(command.id, command)
  return () => {
    if (commands.get(command.id) === command) commands.delete(command.id)
  }
}

export function registerCommands(list: Command[]): () => void {
  const unregister = list.map(registerCommand)
  return () => unregister.forEach((stop) => stop())
}

export function isEnabled(command: Command): boolean {
  return command.enabled?.() ?? true
}

export function listCommands(): Command[] {
  return [...commands.values()]
}

/** Runs a command; false when it is unknown or currently disabled. */
export function dispatch(id: string, source: CommandSource): boolean {
  const command = commands.get(id)
  if (!command || !isEnabled(command)) return false
  command.run(source)
  return true
}
