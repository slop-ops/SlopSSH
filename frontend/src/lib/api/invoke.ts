import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { addHostKeyPrompt, clearHostKeyPrompts, type HostKeyPrompt } from '$lib/stores/host-key.svelte'
import type {
  Settings,
  ShellChoice,
  SessionInfo,
  SessionFolder,
  DirEntry,
  FileItem,
  Snippet,
  TransferProgress,
  SshKeyInfo,
  EditorInfo,
  PluginInfo,
  RemoteExecResult,
  ConnectionPhase,
  ConnectResult,
  TabState,
  UpdateInfo,
} from '$lib/types'

export async function getSettings(): Promise<Settings> {
  return invoke('get_settings')
}

export async function saveSettings(settings: Settings): Promise<void> {
  return invoke('save_settings', { settings })
}

export async function listSessions(): Promise<SessionFolder> {
  return invoke('list_sessions')
}

export async function createSession(session: Partial<SessionInfo>): Promise<string> {
  return invoke<string>('create_session', { session })
}

export async function updateSession(session: SessionInfo): Promise<void> {
  return invoke('update_session', { session })
}

export async function deleteSession(sessionId: string): Promise<void> {
  return invoke('delete_session', { sessionId })
}

export async function createFolder(name: string, parentId?: string): Promise<string> {
  return invoke<string>('create_folder', { name, parentId: parentId ?? null })
}

export async function moveSession(sessionId: string, targetFolderId?: string): Promise<void> {
  return invoke('move_session', { sessionId, targetFolderId: targetFolderId ?? null })
}

export async function sshConnect(
  sessionId: string,
  password?: string,
  savePassword?: boolean,
  onPhase?: (phase: ConnectionPhase) => void,
): Promise<ConnectResult> {
  const attemptId = crypto.randomUUID()
  let active = true
  const unlisten = await listen<HostKeyPrompt>(`ssh-host-key-${attemptId}`, ({ payload }) => {
    if (!active) return
    addHostKeyPrompt({
      ...payload,
      attemptId,
      answer: (decision) => invoke('decide_host_key', { id: payload.id, decision }),
    })
  })
  let unlistenPhase: (() => void) | undefined
  try {
    if (onPhase) {
      unlistenPhase = await listen<ConnectionPhase>(`ssh-connection-phase-${attemptId}`, ({ payload }) => { if (active) onPhase(payload) })
    }
    return await invoke('ssh_connect', { sessionId, attemptId, password: password ?? null, savePassword: savePassword ?? null })
  } finally {
    active = false
    unlistenPhase?.()
    unlisten()
    clearHostKeyPrompts(attemptId)
  }
}

export async function sshDisconnect(sessionId: string): Promise<void> {
  return invoke('ssh_disconnect', { sessionId })
}

export async function sshIsConnected(sessionId: string): Promise<boolean> {
  return invoke<boolean>('ssh_is_connected', { sessionId })
}

export async function sshOpenShell(sessionId: string, channelId: string, cols: number, rows: number): Promise<void> {
  return invoke('ssh_open_shell', { sessionId, channelId, cols, rows })
}

export async function sshWriteShell(sessionId: string, channelId: string, data: string): Promise<void> {
  return invoke('ssh_write_shell', { sessionId, channelId, data })
}

export async function sshResizeShell(sessionId: string, channelId: string, cols: number, rows: number): Promise<void> {
  return invoke('ssh_resize_shell', { sessionId, channelId, cols, rows })
}

export async function sshCloseShell(sessionId: string, channelId: string): Promise<void> {
  return invoke('ssh_close_shell', { sessionId, channelId })
}

export async function sftpConnect(sessionId: string): Promise<void> {
  return invoke('sftp_connect', { sessionId })
}

export async function sftpDisconnect(sessionId: string): Promise<void> {
  return invoke('sftp_disconnect', { sessionId })
}

export async function sftpListDir(sessionId: string, path: string): Promise<DirEntry[]> {
  return invoke('sftp_list_dir', { sessionId, path })
}

export async function sftpMkdir(sessionId: string, path: string): Promise<void> {
  return invoke('sftp_mkdir', { sessionId, path })
}

export async function sftpRemove(sessionId: string, path: string): Promise<void> {
  return invoke('sftp_remove', { sessionId, path })
}

export async function sftpRename(sessionId: string, from: string, to: string): Promise<void> {
  return invoke('sftp_rename', { sessionId, from, to })
}

export async function sftpReadFile(sessionId: string, path: string): Promise<string> {
  return invoke<string>('sftp_read_file', { sessionId, path })
}

export async function sftpWriteFile(sessionId: string, path: string, data: string): Promise<void> {
  return invoke('sftp_write_file', { sessionId, path, data })
}

export async function sftpStat(sessionId: string, path: string): Promise<DirEntry['attributes']> {
  return invoke('sftp_stat', { sessionId, path })
}

export async function sftpHome(sessionId: string): Promise<string> {
  return invoke<string>('sftp_home', { sessionId })
}

export async function localGetHome(): Promise<string> {
  return invoke<string>('local_get_home')
}

export async function localGetDrives(): Promise<string[]> {
  return invoke<string[]>('local_get_drives')
}

export async function localListDir(path?: string): Promise<FileItem[]> {
  return invoke<FileItem[]>('local_list_dir', { path })
}

export async function localMkdir(path: string): Promise<void> {
  return invoke('local_mkdir', { path })
}

export async function localRemove(path: string): Promise<void> {
  return invoke('local_remove', { path })
}

export async function localRename(from: string, to: string): Promise<void> {
  return invoke('local_rename', { from, to })
}

export async function getAppVersion(): Promise<string> {
  return invoke<string>('get_app_version')
}

export async function listSnippets(): Promise<Snippet[]> {
  return invoke('list_snippets')
}

export async function createSnippet(snippet: Partial<Snippet>): Promise<string> {
  return invoke<string>('create_snippet', { snippet })
}

export async function updateSnippet(snippet: Snippet): Promise<void> {
  return invoke('update_snippet', { snippet })
}

export async function deleteSnippet(snippetId: string): Promise<void> {
  return invoke('delete_snippet', { snippetId })
}

export async function transferUpload(
  transferId: string,
  sessionId: string,
  localPath: string,
  remotePath: string,
  fileSize: number,
): Promise<void> {
  return invoke('transfer_upload', { transferId, sessionId, localPath, remotePath, fileSize })
}

export async function transferDownload(
  transferId: string,
  sessionId: string,
  remotePath: string,
  localPath: string,
  fileSize: number,
): Promise<void> {
  return invoke('transfer_download', { transferId, sessionId, remotePath, localPath, fileSize })
}

export async function transferCancel(transferId: string): Promise<boolean> {
  return invoke<boolean>('transfer_cancel', { transferId })
}

export async function transferList(): Promise<TransferProgress[]> {
  return invoke('transfer_list')
}

export async function transferClearCompleted(): Promise<void> {
  return invoke('transfer_clear_completed')
}

export function readLogTail(sessionId: string, path: string, lines: number): Promise<{ stdout: string; exitCode: number }> {
  return invoke('read_log_tail', { sessionId, path, lines })
}

export function searchRemoteFiles(sessionId: string, directory: string, pattern: string, content: string, limit: number): Promise<{ stdout: string; exitCode: number }> {
  return invoke('search_remote_files', { sessionId, directory, pattern, content, limit })
}

export function analyzeRemoteDirectory(sessionId: string, path: string): Promise<{ stdout: string }> {
  return invoke('analyze_remote_directory', { sessionId, path })
}

export function signalRemoteProcess(sessionId: string, pid: number, signal: number): Promise<void> {
  return invoke('signal_remote_process', { sessionId, pid, signal })
}

export async function remoteExec(
  sessionId: string,
  command: string,
  timeoutSecs?: number,
): Promise<RemoteExecResult> {
  return invoke('remote_exec', { sessionId, command, timeoutSecs: timeoutSecs ?? null })
}

export async function listLocalKeys(): Promise<SshKeyInfo[]> {
  return invoke('list_local_keys')
}

export async function listRemoteKeys(sessionId: string): Promise<SshKeyInfo[]> {
  return invoke('list_remote_keys', { sessionId })
}

export async function generateKeyPair(
  algorithm: string,
  path: string,
  passphrase?: string,
): Promise<SshKeyInfo> {
  return invoke('generate_key_pair', { algorithm, path, passphrase: passphrase ?? null })
}

export async function deployPublicKey(
  sessionId: string,
  publicKey: string,
): Promise<void> {
  return invoke('deploy_public_key', { sessionId, publicKey })
}

export async function readPublicKey(path: string): Promise<string> {
  return invoke<string>('read_public_key', { path })
}

export async function portForwardStart(
  sessionId: string,
  bindHost: string,
  bindPort: number,
  targetHost: string,
  targetPort: number,
  direction: 'local' | 'remote',
): Promise<string> {
  return invoke<string>('port_forward_start', {
    sessionId,
    bindHost,
    bindPort,
    targetHost,
    targetPort,
    direction,
  })
}

export async function portForwardStop(forwardId: string): Promise<void> {
  return invoke('port_forward_stop', { forwardId })
}

export async function portForwardList(): Promise<string[]> {
  return invoke('port_forward_list')
}

export async function importSshConfig(path?: string): Promise<Partial<SessionInfo>[]> {
  return invoke('import_ssh_config', { path: path ?? null })
}

export async function importSshConfigToFolder(path?: string): Promise<string> {
  return invoke<string>('import_ssh_config_to_folder', { path: path ?? null })
}

export async function credentialSave(
  sessionId: string,
  field: string,
  value: string,
): Promise<void> {
  return invoke('credential_save', { sessionId, field, value })
}

export function credentialStatus(): Promise<{ mode: 'keyring' | 'session_only' | 'legacy_file'; legacy_file: boolean }> {
  return invoke('credential_status')
}

export function migrateLegacyCredentials(removeSource: boolean): Promise<number> {
  return invoke('credential_migrate_legacy', { removeSource })
}

export function credentialDelete(sessionId: string): Promise<void> {
  return invoke('credential_delete', { sessionId })
}

export async function archiveCreate(
  sessionId: string,
  archivePath: string,
  sources: string[],
  format: string,
): Promise<void> {
  return invoke('archive_create', { sessionId, archivePath, sources, format })
}

export async function archiveExtract(
  sessionId: string,
  archivePath: string,
  targetDir: string,
): Promise<void> {
  return invoke('archive_extract', { sessionId, archivePath, targetDir })
}

export function localShellChoices(): Promise<ShellChoice[]> {
  return invoke('local_shell_choices')
}

export async function localTerminalOpen(
  channelId: string,
  cols: number,
  rows: number,
  useSystemShell = false,
): Promise<void> {
  return invoke('local_terminal_open', { channelId, cols, rows, useSystemShell })
}

export async function localTerminalWrite(
  channelId: string,
  data: string,
): Promise<void> {
  return invoke('local_terminal_write', { channelId, data })
}

export async function localTerminalResize(
  channelId: string,
  cols: number,
  rows: number,
): Promise<void> {
  return invoke('local_terminal_resize', { channelId, cols, rows })
}

export async function localTerminalClose(channelId: string): Promise<void> {
  return invoke('local_terminal_close', { channelId })
}

export async function detectEditors(): Promise<EditorInfo[]> {
  return invoke('detect_editors')
}

export async function openInEditor(filePath: string): Promise<void> {
  return invoke('open_in_editor', { filePath })
}

export async function pluginList(): Promise<PluginInfo[]> {
  return invoke('plugin_list')
}

export async function pluginDiscover(): Promise<PluginInfo[]> {
  return invoke('plugin_discover')
}

export async function pluginSetEnabled(pluginId: string, enabled: boolean): Promise<void> {
  return invoke('plugin_set_enabled', { pluginId, enabled })
}

export async function pluginRemove(pluginId: string): Promise<void> {
  return invoke('plugin_remove', { pluginId })
}

export async function pluginGetSetting(pluginId: string, key: string): Promise<string | null> {
  return invoke<string | null>('plugin_get_setting', { pluginId, key })
}

export async function pluginSetSetting(pluginId: string, key: string, value: string): Promise<void> {
  return invoke('plugin_set_setting', { pluginId, key, value })
}

export async function pluginGetAllSettings(pluginId: string): Promise<Record<string, string>> {
  return invoke('plugin_get_all_settings', { pluginId })
}

export async function pluginFireEvent(
  pluginId: string,
  eventType: string,
  payload: unknown,
): Promise<void> {
  return invoke('plugin_fire_event', { pluginId, eventType, payload })
}

export async function pluginShowNotification(
  pluginId: string,
  title: string,
  body: string,
): Promise<void> {
  return invoke('plugin_show_notification', { pluginId, title, body })
}

export async function saveTabState(tabs: TabState): Promise<void> {
  return invoke('save_tab_state', { tabs })
}

export async function loadTabState(): Promise<TabState> {
  return invoke('load_tab_state')
}

export async function clearTabState(): Promise<void> {
  return invoke('clear_tab_state')
}

export async function checkForUpdates(): Promise<UpdateInfo> {
  return invoke('check_for_updates')
}

export async function updateTrayTooltip(): Promise<void> {
  return invoke('update_tray_tooltip')
}

export interface SystemFontInfo {
  fonts: string[]
  default_font: string
}

export async function listSystemFonts(): Promise<SystemFontInfo> {
  return invoke('list_system_fonts')
}

