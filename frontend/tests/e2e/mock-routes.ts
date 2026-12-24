import { emit } from '@tauri-apps/api/event'
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks'

mockWindows('main')

// What the tests can see and drive.
const routes = {
  calls: [] as { command: string; args: Record<string, unknown> }[],
  connect: new URLSearchParams(location.search).get('connect') ?? 'challenge',
}
Object.assign(window, { mockRoutes: routes })

let answered: ((answers: string[] | null) => void) | undefined
let abandon: (() => void) | undefined
let forwards: Record<string, unknown>[] = []

const session = (id: string, name: string) => ({
  id, name, host: 'target.invalid', port: 2222, username: 'deploy', auth_type: 'password',
})

const saved = {
  ...session('test-host', 'Test host'),
  private_key_path: null, proxy_type: 'none', proxy_host: null, proxy_port: null, proxy_user: null,
  proxy_password_key: null, x11_forwarding: false, encoding: 'utf-8', start_directory: '/srv',
  jump_hosts: [
    JSON.stringify({ host: 'bastion.invalid', port: 22, username: 'ops', auth_type: 'password', password_key: 'jump-a', private_key_path: null }),
    JSON.stringify({ host: 'inner.invalid', port: 22, username: 'ops', auth_type: 'keyboard_interactive', password_key: null, private_key_path: null }),
  ],
  // Stale, as after the host was moved between folders.
  folder_id: null,
}

async function ask(attemptId: string, id: string, challenge: Record<string, unknown>) {
  const answers = new Promise<string[] | null>((resolve) => { answered = resolve })
  await emit(`ssh-connection-phase-${attemptId}`, 'awaiting_input')
  await emit(`ssh-auth-${attemptId}`, {
    id,
    challenge: {
      host: 'target.invalid', port: 2222, hop: null, username: 'deploy', kind: 'keyboard_interactive',
      name: '', instructions: '', retry: false, key_path: null, prompts: [], ...challenge,
    },
  })
  return answers
}

/** Two jump host and server questions, then success. */
async function challenge(attemptId: string) {
  const first = await ask(attemptId, 'first', {
    hop: 1,
    name: 'Fixture sign-in',
    instructions: 'Use your <b>token</b>',
    prompts: [{ text: 'Token serial: ', echo: true }, { text: 'PIN: ', echo: false }],
  })
  if (!first) return false
  const second = await ask(attemptId, 'second', { prompts: [{ text: 'One-time code: ', echo: false }] })
  if (!second) return false
  const password = await ask(attemptId, 'third', {
    kind: 'password', retry: true, prompts: [{ text: '', echo: false }],
  })
  return password !== null
}

mockIPC(async (command, args) => {
  const values = (args ?? {}) as Record<string, unknown>
  routes.calls.push({ command, args: values })
  switch (command) {
    case 'list_sessions':
      return {
        id: 'root',
        name: 'Root',
        items: [],
        folders: [{ id: 'prod', name: 'Production', folders: [], items: [saved] }],
      }
    case 'storage_notices':
      return new URLSearchParams(location.search).has('damaged')
        ? [{ kind: 'recovered', file: 'sessions.json', backup: '/cfg/sessions.json.bak.1', damaged: '/cfg/sessions.json.damaged-1' }]
        : []
    case 'credential_exists':
      return true
    case 'create_session':
      return 'new-host'
    case 'update_session':
    case 'credential_save':
      return
    case 'ssh_connect': {
      const attemptId = values.attemptId as string
      if (routes.connect === 'hang') {
        await new Promise<void>((resolve) => { abandon = resolve })
        await emit(`ssh-connection-phase-${attemptId}`, 'cancelled')
        throw 'SSH connection cancelled'
      }
      const proxy = routes.connect === 'proxy' && !(await ask(attemptId, 'proxy', {
        kind: 'proxy_password', host: 'proxy.invalid', port: 1080, username: 'relay', prompts: [{ text: '', echo: false }],
      }))
      if (proxy || (routes.connect === 'challenge' && !(await challenge(attemptId)))) {
        await emit(`ssh-connection-phase-${attemptId}`, 'cancelled')
        throw 'Sign-in to deploy@target.invalid:2222 was cancelled'
      }
      return { session_id: values.sessionId, host_key_status: 'matched', host_key_fingerprint: null }
    }
    case 'answer_auth_challenge':
      answered?.(values.answers as string[] | null)
      return
    case 'ssh_cancel_connect':
      abandon?.()
      return
    case 'port_forward_list':
      return structuredClone(forwards)
    case 'port_forward_start': {
      const forward = {
        id: `forward-${forwards.length}`,
        session_id: values.sessionId,
        direction: values.direction,
        bind_host: values.bindHost,
        bind_port: (values.bindPort as number) || 40123,
        target_host: values.targetHost,
        target_port: values.targetPort,
        state: 'active',
        error: null,
      }
      forwards.push(forward)
      return forward
    }
    case 'port_forward_stop':
      forwards = forwards.filter((forward) => forward.id !== values.forwardId)
      return
    case 'import_preview':
      if (values.path === '/missing') throw 'Cannot read /missing: No such file or directory'
      return {
        digest: 'digest-1',
        folders: [['SSH Config']],
        warnings: ['Patterns supply defaults and are not sessions of their own: *'],
        snippets: [],
        entries: [
          {
            key: 'web', folder: ['SSH Config'], jumps: ['ops@bastion.invalid:22'], duplicate: false, incomplete: false,
            session: session('', 'web'), unsupported: ['ForwardAgent yes'], warnings: [],
          },
          {
            key: 'Test host', folder: ['SSH Config'], jumps: [], duplicate: true, incomplete: false,
            session: session('', 'Test host'), unsupported: [], warnings: [],
          },
          {
            key: 'piped', folder: ['SSH Config'], jumps: [], duplicate: false, incomplete: true,
            session: session('', 'piped'), unsupported: ['ProxyCommand nc %h %p'],
            warnings: ['ProxyCommand is never run; this session would connect directly'],
          },
        ],
      }
    case 'import_apply':
      return (values.choices as unknown[]).length
    case 'export_sessions':
      return 1
    case 'x11_available':
      return false
    case 'get_settings':
      return { language: 'en', theme: 'dark', font_size: 14 }
    case 'local_shell_choices':
      return ['system']
    case 'credential_status':
      return { mode: 'session_only', legacy_file: false }
    case 'list_system_fonts':
      return { fonts: [], default_font: 'monospace' }
    case 'plugin_discover':
    case 'plugin_list':
    case 'detect_editors':
    case 'list_snippets':
      return []
    case 'load_tab_state':
      return null
    case 'ssh_is_connected':
      return true
    case 'tool_capabilities':
      return { exec: true, sftp: true, system: 'Linux', user: 'deploy', host: 'fixture', utilities: [] }
    case 'ssh_open_shell':
    case 'ssh_write_shell':
    case 'ssh_resize_shell':
    case 'ssh_close_shell':
    case 'terminal_ack':
    case 'update_tray_tooltip':
    case 'tool_cancel':
    case 'tool_snapshot':
    case 'save_tab_state':
    case 'local_terminal_open':
    case 'local_terminal_resize':
    case 'local_terminal_write':
    case 'local_terminal_close':
      return
    case 'get_version':
    case 'get_app_version':
      return '0.5.2'
    default:
      throw new Error(`Unhandled desktop command: ${command}`)
  }
}, { shouldMockEvents: true })
