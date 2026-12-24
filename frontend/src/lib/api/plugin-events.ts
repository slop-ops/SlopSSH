import { listen } from '@tauri-apps/api/event'
import { syncPluginCommands } from '$lib/commands/plugins'
import { showToast } from '$lib/stores/toast.svelte'
import { appCapabilities } from './plugins'

export interface PluginNotificationPayload {
  pluginId: string
  pluginName: string
  title: string
  body: string
}

/** Lists plugin commands and shows notifications as toasts naming their plugin. */
export async function startPlugins(): Promise<void> {
  if (!(await appCapabilities()).plugins) return
  await listen<PluginNotificationPayload>('plugin-notification', ({ payload }) => {
    showToast(`${payload.pluginName} · ${payload.title}: ${payload.body}`, 'info', 6000)
  })
  await syncPluginCommands()
}
