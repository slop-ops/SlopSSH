// Menu rows for commands, so menus, keys and the palette always agree.

import { bindingsFor, formatBinding } from '$lib/utils/shortcuts'
import { t } from '$lib/utils/i18n'
import { isEnabled, listCommands } from './registry'

export interface MenuRow {
  label: string
  action?: string
  separator?: boolean
  disabled?: boolean
  hint?: string
}

/** `null` is a separator. Unknown ids are left out. */
export function commandItems(ids: (string | null)[]): MenuRow[] {
  const commands = new Map(listCommands().map((command) => [command.id, command]))
  return ids.flatMap((id): MenuRow[] => {
    if (id === null) return [{ label: '', separator: true }]
    const command = commands.get(id)
    if (!command) return []
    const binding = bindingsFor(command)[0]
    return [{
      label: t(command.titleKey),
      action: id,
      disabled: !isEnabled(command),
      hint: binding ? formatBinding(binding) : undefined,
    }]
  })
}
