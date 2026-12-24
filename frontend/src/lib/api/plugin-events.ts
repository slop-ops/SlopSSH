import { listen } from '@tauri-apps/api/event'
import { showToast } from '$lib/stores/toast.svelte'
import { appCapabilities } from './plugins'

export interface PluginNotificationPayload {
  pluginId: string
  pluginName: string
  title: string
  body: string
}

/** Shows plugin notifications as toasts, naming the plugin that sent each. */
export async function startPluginNotifications(): Promise<void> {
  if (!(await appCapabilities()).plugins) return
  await listen<PluginNotificationPayload>('plugin-notification', ({ payload }) => {
    showToast(`${payload.pluginName} · ${payload.title}: ${payload.body}`, 'info', 6000)
  })
}
