import { describe, it, expect, vi, beforeEach } from 'vitest'

const invoke = vi.fn(async (..._args: unknown[]) => {})
const handlers = new Map<string, (event: { payload: unknown }) => void>()
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args) }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    handlers.set(name, handler)
    return () => handlers.delete(name)
  }),
}))

// The command wrappers pull in a rune store that only Svelte can compile.
vi.mock('$lib/stores/host-key.svelte', () => ({ addHostKeyPrompt: vi.fn(), clearHostKeyPrompts: vi.fn() }))

const { localAdapter, sshAdapter } = await import('$lib/terminal/adapters')

beforeEach(() => {
  invoke.mockClear()
  handlers.clear()
})

describe('terminal adapters', () => {
  it('speak the shared event and ack contract for both kinds', async () => {
    for (const adapter of [localAdapter('c1'), sshAdapter('s1', 'c1')]) {
      const output = vi.fn()
      const exited = vi.fn()
      await adapter.onOutput(output)
      await adapter.onExit(exited)
      expect([...handlers.keys()]).toEqual(['terminal-output-c1', 'terminal-exit-c1'])
      handlers.get('terminal-output-c1')!({ payload: btoa('\xf0\x9f') })
      expect(output).toHaveBeenCalledWith(new Uint8Array([0xf0, 0x9f]))
      await adapter.ack(2)
      expect(invoke).toHaveBeenLastCalledWith('terminal_ack', { channelId: 'c1', bytes: 2 })
    }
  })

  it('keep the existing command arguments', async () => {
    await sshAdapter('s1', 'c1').write(new TextEncoder().encode('é'))
    expect(invoke).toHaveBeenLastCalledWith('ssh_write_shell', { sessionId: 's1', channelId: 'c1', data: 'w6k=' })
    await localAdapter('c2').open(80, 24, { useSystemShell: true })
    expect(invoke).toHaveBeenLastCalledWith('local_terminal_open', { channelId: 'c2', cols: 80, rows: 24, useSystemShell: true })
  })
})
