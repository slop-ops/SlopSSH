import { invoke } from '@tauri-apps/api/core'
import type { Tab } from '$lib/workspace/tree'

export interface WorkspaceState {
  version: 2
  tabs: Tab[]
  activeTabId: string | null
}

export interface WorkspaceNotice {
  kind: 'corrupt' | 'repaired' | 'newerVersion' | 'unreadable'
  backupPath: string | null
}

export async function workspaceLoad(): Promise<{ state: WorkspaceState; notice: WorkspaceNotice | null }> {
  return invoke('workspace_load')
}

export async function workspaceSave(state: WorkspaceState): Promise<void> {
  return invoke('workspace_save', { state })
}
