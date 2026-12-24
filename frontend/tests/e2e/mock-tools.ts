// Extends the desktop mock with a connected host and remote tool commands.
import './mock-desktop'

type Invoke = (command: string, args?: unknown, options?: unknown) => Promise<unknown>
const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__
const fallback = internals.invoke.bind(internals)
const calls: string[] = []
;(window as unknown as { __toolCalls: string[] }).__toolCalls = calls

const TOOL_COMMAND = /^(tool_(?!cancel)|search_remote|analyze_remote|signal_remote|list_remote_keys)/

internals.invoke = async (command, args, options) => {
  if (TOOL_COMMAND.test(command)) calls.push(command)
  switch (command) {
    case 'ssh_connect':
      return { session_id: 'test-host', host_key_status: 'Trusted', host_key_fingerprint: null }
    case 'ssh_is_connected':
      return true
    case 'ssh_open_shell':
    case 'ssh_write_shell':
    case 'ssh_resize_shell':
    case 'ssh_close_shell':
    case 'terminal_ack':
    case 'update_tray_tooltip':
    case 'tool_cancel':
      return
    case 'tool_capabilities':
      return {
        exec: true, sftp: true, system: 'Linux', user: 'fixture', host: 'fixture',
        utilities: ['ps', 'ss', 'df', 'du', 'find', 'stat', 'tail', 'head', 'cut', 'grep-offsets', 'procfs'],
      }
    case 'tool_snapshot':
      return {
        stdout: 'PID PPID USER %CPU %MEM VSZ RSS TT STAT TIME COMMAND\n42 1 fixture 1.0 0.5 100 50 ? S 00:00:01 fixture-daemon\n',
        stderr: '', exitCode: 0, truncated: false, timedOut: false,
      }
    default:
      return fallback(command, args, options)
  }
}
