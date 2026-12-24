/**
 * Two SSH servers, each with one transport per saved host, on top of the
 * desktop and files mocks. `?long` lengthens the interface strings.
 */
import { emit } from '@tauri-apps/api/event'
import './mock-desktop'
import en from '../../src/i18n/en.json'

if (new URLSearchParams(location.search).has('long')) {
  const lengthen = (value: Record<string, unknown>) => {
    for (const [key, entry] of Object.entries(value)) {
      if (typeof entry === 'string') value[key] = `${entry} verylongtranslation`
      else lengthen(entry as Record<string, unknown>)
    }
  }
  const strings = en as unknown as Record<string, Record<string, unknown>>
  for (const section of ['shell', 'toolbar', 'sidebar', 'workspace']) lengthen(strings[section])
}

type Invoke = (command: string, args?: unknown, options?: unknown) => Promise<unknown>
const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__
const fallback = internals.invoke.bind(internals)

const live = new Set<string>()
/** Shell channel to the host it runs on. */
const channels = new Map<string, string>()
let generation = 0

const exit = (channelId: string, reason: 'transport_lost' | 'closed') =>
  emit(`terminal-exit-${channelId}`, { reason, status: null, signal: null, message: null })

async function end(host: string, state: 'lost' | 'closed') {
  if (!live.delete(host)) return
  const current = generation
  const gone = [...channels].filter(([, owner]) => owner === host).map(([channelId]) => channelId)
  for (const channelId of gone) {
    channels.delete(channelId)
    await exit(channelId, state === 'lost' ? 'transport_lost' : 'closed')
  }
  await emit(`session-state-${host}`, { state, generation: current })
}

const hosts = {
  connects: [] as string[],
  disconnects: [] as string[],
  opened: [] as { host: string; channelId: string }[],
  /** Keeps the next connections waiting until cancelled. */
  hold: false,
  /** Milliseconds a server takes to open a shell. */
  openDelay: 0,
  cancels: [] as string[],
  forwards: [] as { session_id: string; state: 'active' | 'ended' }[],
  /** The network goes away under one server. */
  drop: (host: string) => end(host, 'lost'),
}
Object.assign(window, { mockHosts: hosts })
const held = new Map<string, () => void>()

const shell = () =>
  (window as unknown as { mockShell: { writes: { channelId: string; text: string }[]; closed: string[] } }).mockShell

internals.invoke = async (command, args, options) => {
  const input = (args ?? {}) as Record<string, string>
  switch (command) {
    case 'list_sessions':
      return {
        id: 'root', name: 'Root', folders: [],
        items: ['alpha', 'beta'].map((id) => ({
          id, name: id[0].toUpperCase() + id.slice(1), host: `${id}.invalid`, port: 22, username: 'ann',
        })),
      }
    case 'ssh_connect': {
      hosts.connects.push(input.sessionId)
      if (hosts.hold) {
        await new Promise<void>((resolve) => held.set(input.sessionId, resolve))
        await emit(`ssh-connection-phase-${input.attemptId}`, 'cancelled')
        throw 'SSH connection cancelled'
      }
      live.add(input.sessionId)
      await emit(`session-state-${input.sessionId}`, { state: 'connected', generation: ++generation })
      return { session_id: input.sessionId, host_key_status: 'Trusted', host_key_fingerprint: null }
    }
    case 'ssh_cancel_connect':
      hosts.cancels.push(input.sessionId)
      held.get(input.sessionId)?.()
      return
    case 'port_forward_list':
      return hosts.forwards.filter((forward) => forward.session_id === input.sessionId)
    case 'ssh_disconnect':
      hosts.disconnects.push(input.sessionId)
      return end(input.sessionId, 'closed')
    case 'ssh_is_connected':
      return live.has(input.sessionId)
    case 'ssh_open_shell':
      if (!live.has(input.sessionId)) throw `No SSH connection for session '${input.sessionId}'`
      if (hosts.openDelay) await new Promise((resolve) => setTimeout(resolve, hosts.openDelay))
      channels.set(input.channelId, input.sessionId)
      hosts.opened.push({ host: input.sessionId, channelId: input.channelId })
      return
    case 'ssh_write_shell': {
      const bytes = Uint8Array.from(atob(input.data), (char) => char.charCodeAt(0))
      shell().writes.push({ channelId: input.channelId, text: new TextDecoder().decode(bytes) })
      return
    }
    case 'ssh_close_shell':
      channels.delete(input.channelId)
      shell().closed.push(input.channelId)
      return
    case 'ssh_resize_shell':
    case 'tool_cancel':
      return
    case 'search_remote_files':
      return { entries: [{ path: '/var/log/app/report.txt', isDir: false }], truncated: false, timedOut: false, denied: false }
    case 'tool_capabilities':
      return {
        exec: true, sftp: true, system: 'Linux', user: 'ann', host: input.sessionId,
        utilities: ['ps', 'ss', 'df', 'du', 'find', 'stat', 'tail', 'head', 'cut', 'grep-offsets', 'procfs'],
      }
    case 'tool_snapshot':
      return {
        stdout: 'PID PPID USER %CPU %MEM VSZ RSS TT STAT TIME COMMAND\n42 1 ann 1.0 0.5 100 50 ? S 00:00:01 fixture-daemon\n',
        stderr: '', exitCode: 0, truncated: false, timedOut: false,
      }
    default:
      return fallback(command, args, options)
  }
}
