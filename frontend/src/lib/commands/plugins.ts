// Puts the commands of enabled plugins in the palette and the shortcut editor.

import { pluginCommands, pluginRunCommand } from '$lib/api/plugins'
import { showToast } from '$lib/stores/toast.svelte'
import { registerCommands } from './registry'

let unregister = () => {}

/** Call after anything that changes which plugins are enabled. */
export async function syncPluginCommands(): Promise<void> {
  const commands = await pluginCommands()
  unregister()
  unregister = registerCommands(commands.map(({ pluginId, pluginName, commandId, title }) => ({
    id: `plugin.${pluginId}.${commandId}`,
    titleKey: 'pluginPreview.tab',
    title: `${pluginName}: ${title}`,
    contexts: ['global'],
    run: () => {
      pluginRunCommand(pluginId, commandId).catch(async (error) => {
        showToast(String(error), 'error')
        // A fault disables the plugin, which removes its commands.
        await syncPluginCommands().catch(() => {})
      })
    },
  })))
}
