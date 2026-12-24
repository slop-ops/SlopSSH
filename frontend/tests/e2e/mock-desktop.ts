import { emit } from '@tauri-apps/api/event'
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'

mockWindows('main')
let settings: Record<string, unknown> = { language: 'en', theme: 'dark', font_size: 14 }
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
      return
    case 'local_shell_choices':
      return ['system', 'custom']
    case 'credential_status':
      return { mode: 'session_only', legacy_file: false }
    case 'list_system_fonts':
      return { fonts: [], default_font: 'monospace' }
    case 'detect_editors':
      return []
    case 'local_terminal_open':
      if (!(args as { useSystemShell?: boolean }).useSystemShell) throw 'The configured shell is unavailable'
      return
    case 'local_terminal_close':
    case 'local_terminal_resize':
    case 'save_tab_state':
      return
    case 'load_tab_state':
      return null
    case 'get_version':
    case 'get_app_version':
      return '0.5.2'
    default:
      throw new Error(`Unhandled desktop command: ${command}`)
  }
}, { shouldMockEvents: true })
