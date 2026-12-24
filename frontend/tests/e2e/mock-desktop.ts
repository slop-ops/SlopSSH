import { emit } from '@tauri-apps/api/event'
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { filesCommand } from './mock-files'

mockWindows('main')
// Settings outlive a reload, as the file on disk would.
let settings: Record<string, unknown> = JSON.parse(
  sessionStorage.getItem('mock-settings') ?? '{"language":"en","theme":"dark","font_size":14}',
)
const shellWorks = new URLSearchParams(location.search).get('shell') === 'ok'

// What the tests can see and drive.
const shell = {
  opened: [] as string[],
  closed: [] as string[],
  writes: [] as { channelId: string; text: string }[],
  acked: 0,
  quitAnswers: [] as boolean[],
  quits: 0,
  /** As the tray, the menu or the window's close button would. */
  requestQuit: () => emit('quit-requested'),
  output: (channelId: string, text: string) =>
    emit(`terminal-output-${channelId}`, btoa(String.fromCharCode(...new TextEncoder().encode(text)))),
  exit: (channelId: string, status: number) =>
    emit(`terminal-exit-${channelId}`, { reason: 'exited', status, signal: null, message: null }),
}
Object.assign(window, { mockShell: shell })
let resolveTrust: ((decision: string) => void) | undefined
// Stands in for a build with the `plugins` feature. Without it the plugin
// commands are not registered, so the mock rejects them like any unknown one.
const pluginBuild = localStorage.getItem('fixture-plugins') === 'on'
const plugin = {
  id: 'hello', name: 'Hello', version: '0.1.0', description: 'Fixture plugin',
  permissions: ['notifications', 'connection-events'],
  commands: [{ id: 'greet', title: 'Say hello' }], themes: [],
  contentHash: 'fixture-hash', status: 'needs_consent', fault: null, changed: false,
}

async function pluginCommand(command: string, args: unknown) {
  const { pluginId, contentHash, enabled, commandId } = (args ?? {}) as Record<string, unknown>
  if (command === 'plugin_commands') {
    if (plugin.status !== 'enabled') return []
    return [{ pluginId: plugin.id, pluginName: plugin.name, commandId: 'greet', title: 'Say hello' }]
  }
  if (command !== 'plugin_list' && pluginId !== plugin.id) throw 'Plugin not found'
  switch (command) {
    case 'plugin_list':
      return structuredClone({ safeMode: false, directory: '/fixture/plugins', plugins: [plugin], problems: [] })
    case 'plugin_grant':
      if (contentHash !== plugin.contentHash) throw 'The plugin changed since it was shown; review it again'
      plugin.status = 'enabled'
      return
    case 'plugin_set_enabled':
      plugin.status = enabled ? 'enabled' : 'disabled'
      return
    case 'plugin_revoke':
      plugin.status = 'needs_consent'
      return
    case 'plugin_run_command':
      if (plugin.status !== 'enabled' || commandId !== 'greet') throw 'The plugin needs your consent before it can run'
      await emit('plugin-notification', { pluginId, pluginName: plugin.name, title: 'Greeting', body: 'from the fixture' })
      return
    default:
      throw new Error(`Unhandled desktop command: ${command}`)
  }
}

mockIPC(async (command, args) => {
  if (command.startsWith('plugin_') && pluginBuild) return pluginCommand(command, args)
  const files = await filesCommand(command, args)
  if (files) return files.value
  switch (command) {
    case 'app_capabilities':
      return { plugins: pluginBuild }
    case 'list_sessions':
      return {
        id: 'root', name: 'Root', folders: [],
        items: [{ id: 'test-host', name: 'Test host', host: 'fixture.invalid', port: 22 }],
      }
    case 'ssh_connect': {
      const decision = new Promise<string>((resolve) => { resolveTrust = resolve })
      const { attemptId } = args as { attemptId: string }
      await emit(`ssh-connection-phase-${attemptId}`, 'verifying')
      await emit(`ssh-connection-phase-${attemptId}`, 'awaiting_decision')
      await emit(`ssh-host-key-${attemptId}`, {
        id: 'fixture-challenge',
        question: { host: 'fixture.invalid', port: 22, hop: null, fingerprint: 'SHA256:test-fingerprint', algorithm: 'ssh-ed25519' },
      })
      const response = await decision
      if (response === 'reject') {
        await emit(`ssh-connection-phase-${attemptId}`, 'cancelled')
        throw 'SSH key approval was cancelled for fixture.invalid:22'
      }
      throw new Error(`Unexpected fixture decision: ${response}`)
    }
    case 'decide_host_key': {
      const { id, decision } = args as { id: string; decision: string }
      if (id !== 'fixture-challenge' || !resolveTrust) throw new Error('Unexpected SSH challenge ID')
      resolveTrust(decision)
      resolveTrust = undefined
      return
    }
    case 'get_settings':
      return structuredClone(settings)
    case 'save_settings':
      settings = structuredClone((args as { settings: Record<string, unknown> }).settings)
      sessionStorage.setItem('mock-settings', JSON.stringify(settings))
      return
    case 'local_shell_choices':
      return ['system', 'custom']
    case 'credential_status':
      return { mode: 'session_only', legacy_file: false }
    case 'list_system_fonts':
      return { fonts: [], default_font: 'monospace' }
    case 'detect_editors':
      return []
    case 'local_terminal_open': {
      const { channelId, useSystemShell } = args as { channelId: string; useSystemShell?: boolean }
      if (!useSystemShell && !shellWorks) throw 'The configured shell is unavailable'
      shell.opened.push(channelId)
      return
    }
    case 'local_terminal_write': {
      const { channelId, data } = args as { channelId: string; data: string }
      const bytes = Uint8Array.from(atob(data), (char) => char.charCodeAt(0))
      shell.writes.push({ channelId, text: new TextDecoder().decode(bytes) })
      return
    }
    case 'list_snippets':
      return [{ id: 'two-lines', name: 'Two lines', command: 'echo a\necho b', description: null }]
    case 'terminal_ack':
      shell.acked += (args as { bytes: number }).bytes
      return
    case 'local_terminal_close':
      shell.closed.push((args as { channelId: string }).channelId)
      return
    case 'local_terminal_resize':
    case 'update_tray_tooltip':
    case 'sftp_connect':
    case 'sftp_disconnect':
    case 'ssh_disconnect':
      return
    case 'ssh_is_connected':
      return false
    // The layout outlives a reload, as workspace.json would.
    case 'workspace_load': {
      const stored = sessionStorage.getItem('mock-workspace')
      return { state: stored ? JSON.parse(stored) : { version: 2, tabs: [], activeTabId: null }, notice: null }
    }
    case 'workspace_save':
      sessionStorage.setItem('mock-workspace', JSON.stringify((args as { state: unknown }).state))
      return
    case 'quit_answer':
      shell.quitAnswers.push((args as { prompting: boolean }).prompting)
      return
    case 'quit_confirm':
      shell.quits++
      return
    case 'get_version':
    case 'get_app_version':
      return '0.5.2'
    default:
      throw new Error(`Unhandled desktop command: ${command}`)
  }
}, { shouldMockEvents: true })
