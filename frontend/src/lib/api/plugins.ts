// IPC for the plugin preview. The commands exist only in builds with the
// `plugins` cargo feature, so check `appCapabilities` first.
import { invoke } from '@tauri-apps/api/core'
import type { CustomPalette } from '$lib/terminal/themes'

export type PluginPermission = 'notifications' | 'connection-events'
export type PluginStatus = 'needs_consent' | 'enabled' | 'disabled' | 'faulted'

export interface PluginSummary {
  id: string
  name: string
  version: string
  description: string
  permissions: PluginPermission[]
  commands: { id: string; title: string }[]
  themes: { id: string; name: string; colors: CustomPalette }[]
  contentHash: string
  status: PluginStatus
  fault: string | null
  changed: boolean
}

export interface PluginListing {
  safeMode: boolean
  directory: string
  plugins: PluginSummary[]
  problems: { location: string; message: string }[]
}

export interface PluginCommand {
  pluginId: string
  pluginName: string
  commandId: string
  title: string
}

export function appCapabilities(): Promise<{ plugins: boolean }> {
  return invoke('app_capabilities')
}

export function pluginList(): Promise<PluginListing> {
  return invoke('plugin_list')
}

export function pluginGrant(pluginId: string, contentHash: string): Promise<void> {
  return invoke('plugin_grant', { pluginId, contentHash })
}

export function pluginSetEnabled(pluginId: string, enabled: boolean): Promise<void> {
  return invoke('plugin_set_enabled', { pluginId, enabled })
}

export function pluginRevoke(pluginId: string): Promise<void> {
  return invoke('plugin_revoke', { pluginId })
}

export function pluginRemove(pluginId: string): Promise<void> {
  return invoke('plugin_remove', { pluginId })
}

/** Commands of enabled plugins, for the command palette. */
export function pluginCommands(): Promise<PluginCommand[]> {
  return invoke('plugin_commands')
}

export function pluginRunCommand(pluginId: string, commandId: string): Promise<void> {
  return invoke('plugin_run_command', { pluginId, commandId })
}
