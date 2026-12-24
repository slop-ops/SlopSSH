// One SSH transport per saved host. Connection attempts are shared between
// callers, and `session-state` events of older generations are ignored.

import type { SessionStateEvent } from '$lib/api/tools'
import type { ConnectionPhase } from '$lib/types'

export type HostStatus = 'offline' | 'connecting' | 'connected' | 'lost' | 'failed'

export interface HostConnection {
  status: HostStatus
  phase: ConnectionPhase | null
  error: string | null
}

export interface ConnectionApi {
  connect(
    id: string,
    password: string | undefined,
    save: boolean | undefined,
    onPhase: (phase: ConnectionPhase) => void,
  ): Promise<unknown>
  disconnect(id: string): Promise<void>
  /** Subscribes to `session-state-{id}`. */
  watch(id: string, handler: (event: SessionStateEvent) => void): Promise<() => void>
}

export interface Credentials {
  password: string
  save: boolean
}

export interface ConnectionEvents {
  /** `null` cancels the attempt. */
  askPassword(id: string): Promise<Credentials | null>
  connecting?(id: string): void
  connected(id: string): void
  /** A live connection ended: `lost` by itself, `closed` on request. */
  gone(id: string, reason: 'lost' | 'closed'): void
  /** An attempt ended without a connection; `error` is `null` when cancelled. */
  failed(id: string, error: string | null): void
}

const OFFLINE: HostConnection = { status: 'offline', phase: null, error: null }

export function createConnections(api: ConnectionApi, events: ConnectionEvents) {
  let hosts = $state.raw<Record<string, HostConnection>>({})

  const pending = new Map<string, Promise<boolean>>()
  /** Bumped to abandon an attempt in flight. */
  const attempts = new Map<string, number>()
  /** Newest generation heard of, and newest one known to be over. */
  const newest = new Map<string, number>()
  const dead = new Map<string, number>()
  const watches = new Map<string, Promise<void>>()
  const stops: (() => void)[] = []
  let disposed = false

  const get = (id: string): HostConnection => hosts[id] ?? OFFLINE

  function set(id: string, patch: Partial<HostConnection>) {
    hosts = { ...hosts, [id]: { ...get(id), ...patch } }
  }

  function handle(id: string, event: SessionStateEvent) {
    const known = newest.get(id) ?? 0
    const over = dead.get(id) ?? 0
    if (event.generation < known || event.generation <= over) return
    newest.set(id, event.generation)
    if (event.state === 'connected') {
      // While an attempt runs, its own result reports success.
      if (!pending.has(id) && get(id).status !== 'connected') {
        set(id, { status: 'connected', phase: null, error: null })
        events.connected(id)
      }
      return
    }
    dead.set(id, event.generation)
    const reason = event.state === 'lost' ? 'lost' : 'closed'
    set(id, { status: reason === 'lost' ? 'lost' : 'offline', phase: null, error: null })
    events.gone(id, reason)
  }

  function watch(id: string): Promise<void> {
    let watching = watches.get(id)
    if (!watching) {
      watching = api
        .watch(id, (event) => handle(id, event))
        .then((stop) => {
          if (disposed) stop()
          else stops.push(stop)
        })
        // Loss is then only noticed when a channel fails to open.
        .catch(() => void watches.delete(id))
      watches.set(id, watching)
    }
    return watching
  }

  async function attempt(id: string, token: number): Promise<boolean> {
    const stale = () => attempts.get(id) !== token
    await watch(id)
    let credentials: Credentials | null = null
    for (;;) {
      if (stale()) return false
      const overBefore = dead.get(id)
      try {
        await api.connect(id, credentials?.password, credentials?.save, (phase) => {
          if (!stale()) set(id, { phase })
        })
      } catch (reason) {
        if (stale()) return false
        const message = String(reason)
        if (!credentials && message.includes('password_required')) {
          credentials = await events.askPassword(id)
          if (stale()) return false
          if (credentials) continue
          set(id, { status: 'offline', phase: null })
          events.failed(id, null)
          return false
        }
        set(id, { status: 'failed', phase: null, error: message })
        events.failed(id, message)
        return false
      }
      if (stale()) {
        // Cancelled while it was being made: do not leave it open unseen.
        // A newer attempt, if any, shares the same transport and keeps it.
        if (!pending.has(id) && get(id).status !== 'connected') await api.disconnect(id).catch(() => {})
        return false
      }
      // The new connection already dropped.
      if (dead.get(id) !== overBefore) return false
      set(id, { status: 'connected', phase: null, error: null })
      events.connected(id)
      return true
    }
  }

  /** Resolves true once the host is connected. Concurrent calls share one attempt. */
  function connect(id: string): Promise<boolean> {
    if (get(id).status === 'connected') return Promise.resolve(true)
    const running = pending.get(id)
    if (running) return running
    const token = (attempts.get(id) ?? 0) + 1
    attempts.set(id, token)
    set(id, { status: 'connecting', phase: 'resolving', error: null })
    events.connecting?.(id)
    const promise = attempt(id, token).finally(() => {
      if (pending.get(id) === promise) pending.delete(id)
    })
    pending.set(id, promise)
    return promise
  }

  /** Forgets the current connection, so late events about it change nothing. */
  function bury(id: string) {
    attempts.set(id, (attempts.get(id) ?? 0) + 1)
    pending.delete(id)
    dead.set(id, newest.get(id) ?? 0)
  }

  /** Disconnects on request; also abandons an attempt in progress. */
  async function disconnect(id: string): Promise<void> {
    const before = get(id).status
    bury(id)
    set(id, { status: 'offline', phase: null, error: null })
    if (before === 'connecting') events.failed(id, null)
    else events.gone(id, 'closed')
    // The host is unusable either way, so a failure changes nothing here.
    await api.disconnect(id).catch(() => {})
  }

  /** For when a channel reports that the connection no longer exists. */
  function markLost(id: string) {
    if (get(id).status !== 'connected') return
    bury(id)
    set(id, { status: 'lost', phase: null })
    events.gone(id, 'lost')
  }

  return {
    get,
    /** Hosts that are connected, connecting or were lost or failed. */
    get all() {
      return hosts
    },
    connect,
    disconnect,
    markLost,
    dispose() {
      disposed = true
      for (const stop of stops.splice(0)) stop()
    },
  }
}

export type Connections = ReturnType<typeof createConnections>
