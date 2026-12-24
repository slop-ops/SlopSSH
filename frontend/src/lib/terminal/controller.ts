// Framework-free terminal plumbing shared by local and SSH shells: output
// batching with acknowledgements, ordered input, lifecycle and disposal.

export interface TerminalExit {
  reason: 'exited' | 'signal' | 'transport_lost' | 'closed'
  status: number | null
  signal: string | null
  message: string | null
}

export interface OpenOptions {
  /** Local only: ignore the configured profile. */
  useSystemShell?: boolean
}

export interface TerminalAdapter {
  onOutput(handler: (bytes: Uint8Array) => void): Promise<() => void>
  onExit(handler: (exit: TerminalExit) => void): Promise<() => void>
  open(cols: number, rows: number, options?: OpenOptions): Promise<void>
  write(bytes: Uint8Array): Promise<void>
  resize(cols: number, rows: number): Promise<void>
  close(): Promise<void>
  ack(bytes: number): Promise<void>
}

interface Disposable {
  dispose(): void
}

/** The part of xterm's Terminal the controller drives. */
export interface TerminalSurface {
  readonly cols: number
  readonly rows: number
  write(data: string | Uint8Array, callback?: () => void): void
  onData(handler: (data: string) => void): Disposable
  onBinary(handler: (data: string) => void): Disposable
  onResize(handler: (size: { cols: number; rows: number }) => void): Disposable
  dispose(): void
}

export type TerminalPhase = 'idle' | 'opening' | 'running' | 'exited' | 'failed'

export interface TerminalState {
  phase: TerminalPhase
  exit?: TerminalExit
  error?: string
}

export interface ControllerOptions {
  terminal: TerminalSurface
  onState?: (state: TerminalState) => void
  onExit?: (exit: TerminalExit) => void
  /** Called once per failure episode, until a write succeeds again. */
  onInputError?: (message: string) => void
  /** Line written into the scrollback when the shell ends. */
  describeExit?: (exit: TerminalExit) => string
  /** Runs `flush` on the next frame and returns a canceller. */
  schedule?: (flush: () => void) => () => void
  /** Most output bytes handed to the terminal in one frame. */
  frameBudget?: number
  /** Most unsent input bytes before further input is refused. */
  inputLimit?: number
}

const FRAME_BUDGET = 256 * 1024
const INPUT_LIMIT = 8 * 1024 * 1024
const WRITE_CHUNK = 64 * 1024

/** A frame, or 50 ms when frames stop (hidden window), so acks keep flowing. */
function nextFrame(flush: () => void): () => void {
  let done = false
  const run = () => {
    if (done) return
    cancel()
    flush()
  }
  const frame = typeof requestAnimationFrame === 'function' ? requestAnimationFrame(run) : undefined
  const timer = setTimeout(run, 50)
  function cancel() {
    done = true
    clearTimeout(timer)
    if (frame !== undefined) cancelAnimationFrame(frame)
  }
  return cancel
}

function concat(chunks: Uint8Array[], length: number): Uint8Array {
  if (chunks.length === 1) return chunks[0]
  const result = new Uint8Array(length)
  let offset = 0
  for (const chunk of chunks) {
    result.set(chunk, offset)
    offset += chunk.length
  }
  return result
}

/** Takes up to `budget` bytes off the front of `queue`, splitting a chunk if needed. */
function takeBytes(queue: (Uint8Array | string)[], budget: number): Uint8Array {
  const chunks: Uint8Array[] = []
  let length = 0
  while (length < budget && queue[0] instanceof Uint8Array) {
    const head = queue[0]
    const room = budget - length
    const piece = head.length > room ? head.subarray(0, room) : head
    if (piece.length === head.length) queue.shift()
    else queue[0] = head.subarray(room)
    chunks.push(piece)
    length += piece.length
  }
  return concat(chunks, length)
}

/**
 * Length of `bytes` up to the last complete UTF-8 character. xterm 6 loses a
 * character split across writes when one of its continuation bytes is 0x80
 * (curly quotes, box drawing, the emoji joiner), so it only gets whole ones.
 */
function completeLength(bytes: Uint8Array): number {
  const length = bytes.length
  for (let back = 1; back <= Math.min(3, length); back++) {
    const byte = bytes[length - back]
    if ((byte & 0xc0) === 0x80) continue
    const size = byte >= 0xf0 && byte <= 0xf4 ? 4 : byte >= 0xe0 && byte < 0xf0 ? 3 : byte >= 0xc2 && byte < 0xe0 ? 2 : 1
    return size > back ? length - back : length
  }
  return length
}

export function createTerminalController(adapter: TerminalAdapter, options: ControllerOptions) {
  const { terminal, schedule = nextFrame, frameBudget = FRAME_BUDGET, inputLimit = INPUT_LIMIT } = options
  const encoder = new TextEncoder()

  let state: TerminalState = { phase: 'idle' }
  let disposed = false
  let openRequested = false
  let listening: Promise<void> | undefined
  const listeners: (() => void)[] = []

  const output: (Uint8Array | string)[] = []
  // The unfinished character at the end of the last write (at most 3 bytes).
  let held: Uint8Array = new Uint8Array()
  let cancelFlush: (() => void) | undefined

  let input: Uint8Array[] = []
  let inputBytes = 0
  let writing = false
  let inputFailed = false
  let sentSize = ''

  function setState(next: TerminalState) {
    state = next
    if (!disposed) options.onState?.(next)
  }

  // ------------------------------------------------------------ output

  function writeBytes(bytes: Uint8Array) {
    if (bytes.length === 0) return
    terminal.write(bytes, () => {
      if (disposed) return
      // An older backend has no ack command; output still works without it.
      adapter.ack(bytes.length).catch(() => {})
    })
  }

  /** Writes a truncated character as it is, before anything that is not output. */
  function releaseHeld() {
    writeBytes(held)
    held = new Uint8Array()
  }

  /** Writes the next item and returns how much of the frame budget it used. */
  function writeNext(budget: number): number {
    const head = output[0]
    if (typeof head === 'string') {
      output.shift()
      releaseHeld()
      terminal.write(head)
      return 0
    }
    const taken = takeBytes(output, budget)
    const bytes = held.length ? concat([held, taken], held.length + taken.length) : taken
    const cut = completeLength(bytes)
    held = bytes.slice(cut)
    writeBytes(bytes.subarray(0, cut))
    return taken.length
  }

  function flush(budget = frameBudget) {
    cancelFlush?.()
    cancelFlush = undefined
    if (disposed) return
    let remaining = budget
    while (output.length && remaining > 0) remaining -= writeNext(remaining)
    if (output.length) requestFlush()
  }

  function requestFlush() {
    cancelFlush ??= schedule(() => {
      cancelFlush = undefined
      if (!output.length) return
      flush()
      // Still busy: what arrives before the next frame is written with it.
      requestFlush()
    })
  }

  function enqueueOutput(data: Uint8Array | string) {
    if (disposed || data.length === 0) return
    output.push(data)
    if (cancelFlush) return
    // Nothing was written this frame, as when a key is echoed: waiting for the
    // next one would only add its length to the delay.
    flush()
    requestFlush()
  }

  // ------------------------------------------------------------- input

  function clearInput() {
    input = []
    inputBytes = 0
  }

  function reportInputError(message: string) {
    if (inputFailed || disposed) return
    inputFailed = true
    options.onInputError?.(message)
  }

  /** At most one write is in flight; whatever queued meanwhile goes together. */
  async function pump() {
    if (writing || state.phase !== 'running' || disposed || inputBytes === 0) return
    writing = true
    const bytes = takeBytes(input, WRITE_CHUNK)
    inputBytes -= bytes.length
    try {
      await adapter.write(bytes)
      inputFailed = false
    } catch (error) {
      // Sending what queued behind a failed write would leave a gap in it.
      clearInput()
      reportInputError(String(error))
    }
    writing = false
    void pump()
  }

  function send(data: string | Uint8Array) {
    if (disposed || (state.phase !== 'running' && state.phase !== 'opening')) return
    const bytes = typeof data === 'string' ? encoder.encode(data) : data
    if (bytes.length === 0) return
    if (inputBytes + bytes.length > inputLimit) {
      reportInputError('Input queue is full')
      return
    }
    input.push(bytes)
    inputBytes += bytes.length
    void pump()
  }

  // ------------------------------------------------------------ resize

  function syncSize() {
    if (disposed || state.phase !== 'running') return
    const size = `${terminal.cols}x${terminal.rows}`
    if (size === sentSize) return
    sentSize = size
    adapter.resize(terminal.cols, terminal.rows).catch(() => {
      sentSize = ''
    })
  }

  // --------------------------------------------------------- lifecycle

  const subscriptions = [
    terminal.onData(send),
    terminal.onBinary((data) => send(Uint8Array.from(data, (char) => char.charCodeAt(0) & 0xff))),
    terminal.onResize(() => syncSize()),
  ]

  function handleExit(exit: TerminalExit) {
    if (disposed || state.phase === 'exited') return
    clearInput()
    // Everything received precedes the exit notice.
    flush(Infinity)
    releaseHeld()
    const notice = options.describeExit?.(exit)
    if (notice) terminal.write(`\r\n\x1b[0m[${notice}]\r\n`)
    setState({ phase: 'exited', exit })
    options.onExit?.(exit)
  }

  async function subscribe() {
    for (const start of [
      () => adapter.onOutput(enqueueOutput),
      () => adapter.onExit(handleExit),
    ]) {
      const stop = await start()
      if (disposed) return stop()
      listeners.push(stop)
    }
  }

  async function open(openOptions?: OpenOptions) {
    if (disposed || state.phase === 'opening' || state.phase === 'running') return
    setState({ phase: 'opening' })
    try {
      await (listening ??= subscribe().catch((error) => {
        // Start over on retry, without a second copy of any listener.
        listening = undefined
        for (const stop of listeners.splice(0)) stop()
        throw error
      }))
      if (disposed) return
      const { cols, rows } = terminal
      openRequested = true
      await adapter.open(cols, rows, openOptions)
      if (disposed) {
        // The channel may have been created after dispose() asked to close it.
        await adapter.close().catch(() => {})
        return
      }
      // The shell may already have exited while open was resolving.
      if ((state as TerminalState).phase !== 'opening') return
      sentSize = `${cols}x${rows}`
      inputFailed = false
      setState({ phase: 'running' })
      syncSize()
      void pump()
    } catch (error) {
      if (disposed || (state as TerminalState).phase !== 'opening') return
      clearInput()
      setState({ phase: 'failed', error: String(error) })
    }
  }

  function dispose() {
    if (disposed) return
    disposed = true
    cancelFlush?.()
    cancelFlush = undefined
    output.length = 0
    clearInput()
    for (const stop of listeners.splice(0)) stop()
    for (const subscription of subscriptions) subscription.dispose()
    if (openRequested) adapter.close().catch(() => {})
    terminal.dispose()
  }

  return {
    get state() {
      return state
    },
    open,
    /** Starts a new shell on the same channel after an exit or failed launch. */
    restart(openOptions?: OpenOptions) {
      if (state.phase !== 'exited' && state.phase !== 'failed') return Promise.resolve()
      // Leave whatever mode the dead program set; scrollback is kept. Leaving the
      // alternate screen restores a saved cursor, so save one first: at a shell
      // prompt that would otherwise be the top left corner, over the old output.
      enqueueOutput('\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?2004l\x1b[!p')
      return open(openOptions)
    },
    send,
    syncSize,
    dispose,
  }
}

export type TerminalController = ReturnType<typeof createTerminalController>
