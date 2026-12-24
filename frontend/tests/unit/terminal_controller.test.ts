import { describe, it, expect, vi } from 'vitest'
import { Terminal } from '@xterm/xterm'
import {
  createTerminalController,
  type ControllerOptions,
  type TerminalAdapter,
  type TerminalExit,
  type TerminalSurface,
  type TerminalState,
} from '$lib/terminal/controller'

const encoder = new TextEncoder()
const decoder = new TextDecoder()
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

function deferred() {
  let resolve!: () => void
  let reject!: (error: unknown) => void
  const promise = new Promise<void>((ok, fail) => {
    resolve = ok
    reject = fail
  })
  return { promise, resolve, reject }
}

function fakeAdapter() {
  const adapter = {
    output: undefined as undefined | ((bytes: Uint8Array) => void),
    exit: undefined as undefined | ((exit: TerminalExit) => void),
    unlistened: 0,
    written: [] as string[],
    acked: [] as number[],
    onOutput: vi.fn(async (handler: (bytes: Uint8Array) => void) => {
      adapter.output = handler
      return () => void adapter.unlistened++
    }),
    onExit: vi.fn(async (handler: (exit: TerminalExit) => void) => {
      adapter.exit = handler
      return () => void adapter.unlistened++
    }),
    open: vi.fn<TerminalAdapter['open']>(async () => {}),
    write: vi.fn<TerminalAdapter['write']>(async (bytes) => void adapter.written.push(decoder.decode(bytes))),
    resize: vi.fn(async () => {}),
    close: vi.fn(async () => {}),
    ack: vi.fn(async (bytes: number) => void adapter.acked.push(bytes)),
  }
  return adapter
}

/** Records writes; parsing finishes only when the test calls `parse`. */
function fakeSurface() {
  let data: (text: string) => void = () => {}
  let resized: (size: { cols: number; rows: number }) => void = () => {}
  const callbacks: (() => void)[] = []
  const surface = {
    cols: 80,
    rows: 24,
    writes: [] as (string | Uint8Array)[],
    write: (chunk: string | Uint8Array, callback?: () => void) => {
      surface.writes.push(typeof chunk === 'string' ? chunk : chunk.slice())
      if (callback) callbacks.push(callback)
    },
    onData: (handler: (text: string) => void) => ((data = handler), { dispose: vi.fn() }),
    onBinary: () => ({ dispose: vi.fn() }),
    onResize: (handler: typeof resized) => ((resized = handler), { dispose: vi.fn() }),
    dispose: vi.fn(),
    type: (text: string) => data(text),
    resizeTo(cols: number, rows: number) {
      surface.cols = cols
      surface.rows = rows
      resized({ cols, rows })
    },
    parse: () => callbacks.splice(0).forEach((callback) => callback()),
    text: () => surface.writes.map((w) => (typeof w === 'string' ? w : decoder.decode(w))).join(''),
  }
  return surface
}

function manualScheduler() {
  let queued: (() => void)[] = []
  return {
    schedule: (flush: () => void) => {
      queued.push(flush)
      return () => void (queued = queued.filter((item) => item !== flush))
    },
    frame: () => queued.splice(0).forEach((flush) => flush()),
    get pending() {
      return queued.length
    },
  }
}

function setup(options: Partial<ControllerOptions> = {}) {
  const adapter = fakeAdapter()
  const surface = fakeSurface()
  const frames = manualScheduler()
  const states: TerminalState[] = []
  const controller = createTerminalController(adapter, {
    terminal: surface,
    schedule: frames.schedule,
    onState: (state) => states.push(state),
    ...options,
  })
  return { adapter, surface, frames, states, controller }
}

const exit = (reason: TerminalExit['reason'], status: number | null = null): TerminalExit =>
  ({ reason, status, signal: reason === 'signal' ? 'TERM' : null, message: null })

describe('terminal output', () => {
  // Includes characters with 0x80 continuation bytes (’ … ─ and the joiner),
  // which xterm 6 drops when a write ends inside them.
  const fixture = 'ok 👍🏽👩\u200d💻 e\u0301 Å 漢字カナ 한글 ’…─ end'
  const bytes = encoder.encode(fixture)

  function screen(terminal: Terminal) {
    return terminal.buffer.active.getLine(0)?.translateToString(true)
  }

  async function render(chunks: Uint8Array[], frameBudget?: number) {
    const xterm = new Terminal({ cols: 120, rows: 5 })
    const adapter = fakeAdapter()
    const frames = manualScheduler()
    const controller = createTerminalController(adapter, {
      terminal: xterm as TerminalSurface,
      schedule: frames.schedule,
      frameBudget,
    })
    await controller.open()
    // A frame after each chunk, so the terminal sees the same boundaries.
    for (const chunk of chunks) {
      adapter.output!(chunk)
      while (frames.pending) frames.frame()
    }
    await new Promise<void>((resolve) => xterm.write('', resolve))
    const result = { text: screen(xterm), acked: adapter.acked.reduce((a, b) => a + b, 0) }
    controller.dispose()
    return result
  }

  it('survives UTF-8 split at every byte boundary', async () => {
    const whole = await render([bytes])
    expect(whole.text).toContain('漢')
    for (let cut = 0; cut <= bytes.length; cut++) {
      const split = await render([bytes.subarray(0, cut), bytes.subarray(cut)])
      expect(split, `split at byte ${cut}`).toEqual({ text: whole.text, acked: bytes.length })
    }
  })

  it('survives a frame budget that cuts through characters', async () => {
    const whole = await render([bytes])
    expect(await render([bytes], 1)).toEqual(whole)
    expect(await render([bytes.subarray(0, 7), bytes.subarray(7)], 3)).toEqual(whole)
  })

  it('survives output arriving one byte at a time', async () => {
    const whole = await render([bytes])
    expect(await render([...bytes].map((byte) => Uint8Array.of(byte)))).toEqual(whole)
  })

  it('does not lose a truncated character when the shell ends', async () => {
    const { adapter, surface, frames, controller } = setup()
    await controller.open()
    adapter.output!(Uint8Array.of(0x61, 0xe2, 0x80))
    frames.frame()
    expect(surface.text()).toBe('a')
    adapter.exit!(exit('exited', 0))
    surface.parse()
    expect(adapter.acked.reduce((a, b) => a + b, 0)).toBe(3)
  })

  it('writes the first output at once and batches what follows in the same frame', async () => {
    const { adapter, surface, frames, controller } = setup({ frameBudget: 8 })
    await controller.open()
    for (const part of ['abc', 'defgh', 'ijklmnopqrst', 'u']) adapter.output!(encoder.encode(part))
    // An echoed key does not wait for a frame.
    expect(surface.text()).toBe('abc')
    frames.frame()
    expect(surface.text()).toBe('abcdefghijk')
    frames.frame()
    frames.frame()
    expect(surface.text()).toBe('abcdefghijklmnopqrstu')
    expect(surface.writes).toHaveLength(4)
    frames.frame()
    expect(frames.pending).toBe(0)

    adapter.output!(encoder.encode('v'))
    expect(surface.text()).toBe('abcdefghijklmnopqrstuv')
  })

  it('acknowledges bytes only after the terminal has parsed them', async () => {
    const { adapter, surface, frames, controller } = setup()
    await controller.open()
    adapter.output!(encoder.encode('héllo'))
    frames.frame()
    expect(adapter.ack).not.toHaveBeenCalled()
    surface.parse()
    expect(adapter.acked).toEqual([6])
  })

  it('keeps working when the backend has no ack command', async () => {
    const { adapter, surface, frames, controller } = setup()
    adapter.ack.mockRejectedValue('command terminal_ack not found')
    await controller.open()
    adapter.output!(encoder.encode('a'))
    frames.frame()
    surface.parse()
    await tick()
    adapter.output!(encoder.encode('b'))
    frames.frame()
    expect(surface.text()).toBe('ab')
  })
})

describe('terminal input', () => {
  it('serialises writes, coalesces what queued and preserves order', async () => {
    const { adapter, surface, controller } = setup()
    await controller.open()
    const first = deferred()
    adapter.write.mockImplementationOnce(async (bytes) => {
      adapter.written.push(decoder.decode(bytes))
      await first.promise
    })
    for (const key of ['l', 's', ' ', '-', 'l', '\r']) surface.type(key)
    await tick()
    expect(adapter.write).toHaveBeenCalledTimes(1)
    first.resolve()
    await tick()
    expect(adapter.written).toEqual(['l', 's -l\r'])
  })

  it('splits a large paste into ordered chunks', async () => {
    const { adapter, surface, controller } = setup()
    await controller.open()
    const text = 'x'.repeat(100_000) + 'é'.repeat(50_000)
    const received: number[] = []
    adapter.write.mockImplementation(async (bytes) => void received.push(...bytes))
    surface.type(text)
    for (let i = 0; i < 10; i++) await tick()
    expect(adapter.write.mock.calls.length).toBeGreaterThan(1)
    expect(decoder.decode(new Uint8Array(received))).toBe(text)
  })

  it('holds input typed while opening until the shell exists', async () => {
    const { adapter, surface, controller } = setup()
    const opening = deferred()
    adapter.open.mockReturnValueOnce(opening.promise)
    const done = controller.open()
    await tick()
    surface.type('early')
    expect(adapter.write).not.toHaveBeenCalled()
    opening.resolve()
    await done
    await tick()
    expect(adapter.written).toEqual(['early'])
  })

  it('reports a failing write once, drops what queued behind it and recovers', async () => {
    const errors = vi.fn()
    const { adapter, surface, controller } = setup({ onInputError: errors })
    await controller.open()
    const failing = deferred()
    adapter.write.mockReturnValueOnce(failing.promise).mockRejectedValueOnce('queue full')
    surface.type('a')
    surface.type('queued')
    failing.reject('queue full')
    await tick()
    surface.type('b')
    await tick()
    expect(errors).toHaveBeenCalledTimes(1)
    expect(adapter.written).toEqual([])
    surface.type('c')
    await tick()
    expect(adapter.written).toEqual(['c'])
    adapter.write.mockRejectedValueOnce('gone')
    surface.type('d')
    await tick()
    expect(errors).toHaveBeenCalledTimes(2)
  })

  it('refuses input beyond the queue limit', async () => {
    const errors = vi.fn()
    const { adapter, surface, controller } = setup({ onInputError: errors, inputLimit: 4 })
    await controller.open()
    surface.type('too long')
    await tick()
    expect(adapter.write).not.toHaveBeenCalled()
    expect(errors).toHaveBeenCalledTimes(1)
  })

  it('sends a resize only when the size changes', async () => {
    const { adapter, surface, controller } = setup()
    await controller.open()
    controller.syncSize()
    expect(adapter.resize).not.toHaveBeenCalled()
    surface.resizeTo(100, 30)
    controller.syncSize()
    expect(adapter.resize.mock.calls).toEqual([[100, 30]])
  })
})

describe('terminal lifecycle', () => {
  it.each([
    exit('exited', 2),
    exit('exited'),
    exit('signal'),
    exit('closed'),
    exit('transport_lost'),
  ])('reports $reason ($status) after all output and stops input', async (event) => {
    const onExit = vi.fn()
    const { adapter, surface, controller } = setup({
      onExit,
      describeExit: (e) => `${e.reason}:${e.status}`,
    })
    await controller.open()
    adapter.output!(encoder.encode('last words'))
    adapter.exit!(event)
    expect(surface.text()).toBe(`last words\r\n\x1b[0m[${event.reason}:${event.status}]\r\n`)
    expect(controller.state).toEqual({ phase: 'exited', exit: event })
    expect(onExit).toHaveBeenCalledExactlyOnceWith(event)
    surface.type('ignored')
    await tick()
    expect(adapter.write).not.toHaveBeenCalled()
    expect(surface.dispose).not.toHaveBeenCalled()
  })

  it('stays exited when the shell ends before open resolves', async () => {
    const { adapter, controller } = setup()
    const opening = deferred()
    adapter.open.mockReturnValueOnce(opening.promise)
    const done = controller.open()
    await tick()
    adapter.exit!(exit('exited', 1))
    opening.resolve()
    await done
    expect(controller.state.phase).toBe('exited')
  })

  it('restarts on the same listeners only after an exit', async () => {
    const { adapter, controller } = setup()
    await controller.open()
    await controller.restart()
    expect(adapter.open).toHaveBeenCalledTimes(1)
    adapter.exit!(exit('closed'))
    await controller.restart()
    expect(adapter.open).toHaveBeenCalledTimes(2)
    expect(adapter.onOutput).toHaveBeenCalledTimes(1)
    expect(controller.state.phase).toBe('running')
  })

  it.each([
    ['at a shell prompt', ''],
    ['inside a full-screen program', '\x1b[?1049h\x1b[5;9Hvim'],
  ])('keeps the old output above the new shell when it died %s', async (_, last) => {
    const terminal = new Terminal({ cols: 40, rows: 10, allowProposedApi: true })
    const adapter = fakeAdapter()
    const controller = createTerminalController(adapter, {
      terminal,
      describeExit: () => 'Connection lost',
    })
    const parsed = () => new Promise<void>((resolve) => setTimeout(() => terminal.write('', resolve), 80))
    await controller.open()
    adapter.output!(encoder.encode(`first\r\nsecond\r\n${last}`))
    await parsed()
    adapter.exit!(exit('transport_lost'))
    await parsed()
    await controller.restart()
    adapter.output!(encoder.encode('fresh prompt'))
    await parsed()

    const buffer = terminal.buffer.active
    const lines = Array.from({ length: buffer.length }, (_, row) =>
      buffer.getLine(row)!.translateToString(true),
    ).filter(Boolean)
    expect(buffer.type).toBe('normal')
    expect(lines.slice(0, 2)).toEqual(['first', 'second'])
    expect(lines.at(-1)).toBe('fresh prompt')
    controller.dispose()
  })

  it('shows a failed launch and can retry with other options', async () => {
    const { adapter, surface, controller } = setup()
    adapter.open.mockRejectedValueOnce('no such shell')
    await controller.open()
    expect(controller.state).toEqual({ phase: 'failed', error: 'no such shell' })
    surface.type('x')
    await controller.restart({ useSystemShell: true })
    expect(adapter.open).toHaveBeenLastCalledWith(80, 24, { useSystemShell: true })
    expect(controller.state.phase).toBe('running')
    expect(adapter.write).not.toHaveBeenCalled()
  })

  it('registers the listeners afresh when the first attempt fails', async () => {
    const { adapter, controller } = setup()
    adapter.onExit.mockRejectedValueOnce('event system unavailable')
    await controller.open()
    expect(controller.state.phase).toBe('failed')
    expect(adapter.unlistened).toBe(1)
    expect(adapter.open).not.toHaveBeenCalled()
    await controller.restart()
    expect(controller.state.phase).toBe('running')
    controller.dispose()
    expect(adapter.unlistened).toBe(3)
  })

  it('closes the channel that appears after disposal during open', async () => {
    const { adapter, surface, frames, states, controller } = setup()
    const opening = deferred()
    adapter.open.mockReturnValueOnce(opening.promise)
    const done = controller.open()
    await tick()
    adapter.output!(encoder.encode('pending'))
    controller.dispose()
    controller.dispose()
    expect(adapter.close).toHaveBeenCalledTimes(1)
    opening.resolve()
    await done
    expect(adapter.close).toHaveBeenCalledTimes(2)
    const written = surface.writes.length
    adapter.output!(encoder.encode('late'))
    frames.frame()
    expect(surface.writes).toHaveLength(written)
    expect(surface.dispose).toHaveBeenCalledTimes(1)
    expect(adapter.unlistened).toBe(2)
    expect(states.map((s) => s.phase)).toEqual(['opening'])
  })

  it('opens nothing when disposed while listeners are still registering', async () => {
    const { adapter, controller } = setup()
    const registration = deferred()
    let stopped = 0
    adapter.onOutput.mockImplementationOnce(async () => {
      await registration.promise
      return () => void stopped++
    })
    const done = controller.open()
    controller.dispose()
    registration.resolve()
    await done
    expect(stopped).toBe(1)
    expect(adapter.open).not.toHaveBeenCalled()
    expect(adapter.close).not.toHaveBeenCalled()
  })
})
