import { describe, expect, it, vi } from 'vitest'
import type { SessionStateEvent } from '$lib/api/tools'
import type { ConnectionPhase } from '$lib/types'
import type { WorkspaceState } from '$lib/api/workspace'
import { commandHost, type WindowActions } from '$lib/workspace/commands'
import { dropSide } from '$lib/workspace/drag'
import { cdCommand, uniqueTitle } from '$lib/workspace/labels'
import { createWorkspaceStore } from '$lib/workspace/store.svelte'
import { leaves, type Leaf, type Node } from '$lib/workspace/tree'
import { createWorkspace } from '$lib/workspace/workspace.svelte'

const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

interface Attempt {
  id: string
  phase(phase: ConnectionPhase): void
  succeed(): void
  fail(reason: string): void
}

function harness(initial: WorkspaceState = { version: 2, tabs: [], activeTabId: null }) {
  const attempts: Attempt[] = []
  const events = new Map<string, (event: SessionStateEvent) => void>()
  const api = {
    connect: vi.fn(
      (id: string, phase: (phase: ConnectionPhase) => void) =>
        new Promise<void>((succeed, fail) => attempts.push({ id, phase, succeed: () => succeed(), fail })),
    ),
    cancel: vi.fn(async (_id: string) => {}),
    disconnect: vi.fn(async (_id: string) => {}),
    watch: vi.fn(async (id: string, handler: (event: SessionStateEvent) => void) => {
      events.set(id, handler)
      return () => {}
    }),
    isConnected: vi.fn(async (_id: string) => true),
    openSftp: vi.fn(async (_id: string) => {}),
  }
  let n = 0
  const store = createWorkspaceStore({
    persistence: { load: async () => ({ state: initial, notice: null }), save: async () => {} },
    ids: () => `id${n++}`,
  })
  const send = vi.fn()
  const warn = vi.fn()
  const announce = vi.fn()
  const notify = vi.fn()
  const workspace = createWorkspace({
    store,
    api,
    send,
    warn,
    announce,
    notify,
    profile: (id) => ({ id, name: id, host: `${id}.test`, port: 22, username: 'me' }) as never,
  })

  const emit = (id: string, state: SessionStateEvent['state'], generation: number) =>
    events.get(id)!({ state, generation })

  /** The backend announces the new transport before `ssh_connect` returns. */
  async function accept(id: string, generation = 1) {
    await settle()
    const attempt = attempts.filter((item) => item.id === id).at(-1)!
    emit(id, 'connected', generation)
    attempt.succeed()
    await settle()
  }

  const state = (leafId: string) => store.runtimeOf(leafId).state
  /** Opens a pane on a host and brings its shell up. */
  async function live(id: string, placement: 'tab' | 'right' | 'bottom' = 'tab', generation = 1) {
    const leafId = workspace.openHost(id, placement)!
    if (workspace.statusOf(id) !== 'connected') await accept(id, generation)
    workspace.terminalRunning(leafId)
    return leafId
  }

  return { store, workspace, api, attempts, emit, accept, live, state, send, warn, announce, notify }
}

const lostExit = { reason: 'transport_lost' as const, status: null, signal: null, message: null }

describe('connections', () => {
  it('makes one attempt however often a host is asked for', async () => {
    const { workspace, api, accept, state } = harness()
    const first = workspace.openHost('a')!
    const second = workspace.openHost('a', 'right')!
    void workspace.connectHost('a', first)
    workspace.showHost('a')
    await accept('a')
    expect(api.connect).toHaveBeenCalledTimes(1)
    expect([state(first), state(second)]).toEqual(['connecting', 'connecting'])
    // Further panes reuse the live transport.
    const third = workspace.openHost('a', 'bottom')!
    expect(state(third)).toBe('connecting')
    expect(api.connect).toHaveBeenCalledTimes(1)
  })

  it('marks only the dropped host lost and restores its panes with one reconnect', async () => {
    const { store, workspace, api, live, accept, emit, state, announce } = harness()
    await store.load()
    const a1 = await live('a')
    const a2 = await live('a', 'right')
    const b = await live('b', 'bottom', 2)
    const shell = workspace.openLocal('right')!
    workspace.terminalRunning(shell)
    const channels = [a1, a2].map((id) => store.runtimeOf(id).channelId)

    emit('a', 'lost', 1)
    expect([a1, a2, b, shell].map(state)).toEqual(['lost', 'lost', 'live', 'live'])
    expect(announce).toHaveBeenLastCalledWith('Connection to a lost')
    expect(api.connect).toHaveBeenCalledTimes(2)

    workspace.requestLeaf(a1)
    workspace.requestLeaf(a2)
    await accept('a', 3)
    expect(api.connect).toHaveBeenCalledTimes(3)
    expect([a1, a2].map(state)).toEqual(['connecting', 'connecting'])
    // The same channels, so the same terminals keep their scrollback.
    expect([a1, a2].map((id) => store.runtimeOf(id).channelId)).toEqual(channels)
  })

  it('ignores events of a replaced connection', async () => {
    const { store, workspace, live, accept, emit, state } = harness()
    await store.load()
    const pane = await live('a')
    emit('a', 'lost', 1)
    workspace.requestLeaf(pane)
    await settle()
    // A late report about the old transport while the new one is being made.
    emit('a', 'lost', 1)
    expect(workspace.statusOf('a')).toBe('connecting')
    await accept('a', 2)
    workspace.terminalRunning(pane)
    emit('a', 'lost', 1)
    emit('a', 'closed', 1)
    expect(workspace.statusOf('a')).toBe('connected')
    expect(state(pane)).toBe('live')
  })

  it('does not claim a connection that dropped before the call returned', async () => {
    const { workspace, attempts, emit, state } = harness()
    const pane = workspace.openHost('a')!
    await settle()
    emit('a', 'connected', 1)
    emit('a', 'lost', 1)
    attempts[0].succeed()
    await settle()
    expect(workspace.statusOf('a')).toBe('lost')
    expect(state(pane)).toBe('offline')
  })

  it('closes a transport that arrives after the user cancelled', async () => {
    const { workspace, api, attempts, state, store } = harness()
    await store.load()
    const pane = workspace.openHost('a')!
    await settle()
    workspace.closeLeaf(pane)
    expect(api.cancel).toHaveBeenCalledTimes(1)
    expect(api.disconnect).not.toHaveBeenCalled()
    expect(workspace.statusOf('a')).toBe('offline')
    attempts[0].succeed()
    await settle()
    expect(api.disconnect).toHaveBeenCalledTimes(1)
    expect(state(pane)).toBe('offline')
    expect(store.tabs).toEqual([])
  })

  it('returns to offline after a cancelled attempt, without an error', async () => {
    const { workspace, api, attempts, announce, state } = harness()
    const pane = workspace.openHost('a')!
    await settle()
    attempts[0].phase('awaiting_input')
    expect(workspace.connections.get('a').phase).toBe('awaiting_input')
    await workspace.cancelConnect('a')
    expect(api.cancel).toHaveBeenCalledWith('a')
    attempts[0].fail('SSH connection cancelled')
    await settle()
    expect(workspace.connections.get('a')).toEqual({ status: 'offline', phase: null, error: null })
    expect(state(pane)).toBe('offline')
    expect(announce).toHaveBeenLastCalledWith('Connection to a cancelled')
  })

  it('returns to lost when a reconnect is refused at a sign-in question', async () => {
    const { store, workspace, attempts, emit, live, notify, state } = harness()
    await store.load()
    const pane = await live('a')
    emit('a', 'lost', 1)
    workspace.requestLeaf(pane)
    await settle()
    attempts[1].phase('cancelled')
    attempts[1].fail('Authentication was cancelled for a')
    await settle()
    expect(workspace.connections.get('a')).toEqual({ status: 'lost', phase: null, error: null })
    expect(state(pane)).toBe('lost')
    expect(notify).toHaveBeenCalledWith('Authentication was cancelled for a')
  })

  it('leaves a live connection alone when asked to cancel', async () => {
    const { store, workspace, api, live } = harness()
    await store.load()
    await live('a')
    await workspace.cancelConnect('a')
    expect(api.cancel).not.toHaveBeenCalled()
    expect(workspace.statusOf('a')).toBe('connected')
  })

  it('starts a new attempt only after the cancelled one has returned', async () => {
    const { workspace, api, attempts, accept } = harness()
    const pane = workspace.openHost('a')!
    await settle()
    await workspace.cancelConnect('a')
    workspace.requestLeaf(pane)
    await settle()
    expect(api.connect).toHaveBeenCalledTimes(1)
    attempts[0].fail('SSH connection cancelled')
    await accept('a')
    expect(api.connect).toHaveBeenCalledTimes(2)
    expect(workspace.statusOf('a')).toBe('connected')
  })

  it('splits a pane towards the nearest edge', () => {
    const box = { left: 0, top: 0, width: 100, height: 100 }
    expect([dropSide(box, 5, 50), dropSide(box, 95, 50), dropSide(box, 50, 5), dropSide(box, 50, 95)]).toEqual([
      'left', 'right', 'top', 'bottom',
    ])
  })

  it('keeps the transport when the last pane closes, until disconnect is asked for', async () => {
    const { store, workspace, api, live, state } = harness()
    await store.load()
    const a = await live('a')
    const b = await live('a', 'right')
    workspace.closeLeaf(a)
    workspace.closeLeaf(b)
    expect(api.disconnect).not.toHaveBeenCalled()
    expect(workspace.statusOf('a')).toBe('connected')

    const c = await live('a')
    await workspace.disconnect('a')
    expect(api.disconnect).toHaveBeenCalledWith('a')
    workspace.terminalExited(c, { reason: 'closed', status: null, signal: null, message: null })
    expect(state(c)).toBe('offline')
  })

  it('lets one shell exit without touching its siblings', async () => {
    const { store, workspace, live, state, api } = harness()
    await store.load()
    const a = await live('a')
    const b = await live('a', 'right')
    workspace.terminalExited(a, { reason: 'exited', status: 0, signal: null, message: null })
    expect([state(a), state(b)]).toEqual(['exited', 'live'])
    expect(workspace.statusOf('a')).toBe('connected')
    expect(api.disconnect).not.toHaveBeenCalled()
  })

  it('checks the transport when a shell cannot be opened', async () => {
    const { store, workspace, api, live, emit, state } = harness()
    await store.load()
    const a = await live('a')
    api.isConnected.mockResolvedValue(false)
    const b = workspace.openHost('a', 'right')!
    workspace.terminalFailed(b)
    await settle()
    expect(workspace.statusOf('a')).toBe('lost')
    expect(state(a)).toBe('lost')
    emit('a', 'lost', 1)
    workspace.terminalExited(a, lostExit)
    expect(state(a)).toBe('lost')
  })
})

describe('restored layouts', () => {
  const leaf = (id: string, kind: 'ssh' | 'local', profileId: string | null): Leaf & Node =>
    ({ type: 'leaf', id, terminalId: `term-${id}`, kind, profileId, title: id, cwd: null }) as never

  it('restores a migrated 0.5.2 layout without connecting or typing anything', async () => {
    // What the backend returns after migrating tab_state.json: one pane per tab.
    const tabs = [leaf('l1', 'local', null), leaf('l2', 'ssh', 'prod'), leaf('l3', 'ssh', 'prod')].map(
      (root, index) => ({ id: `t${index}`, title: root.title, focusedLeafId: root.id, zoomedLeafId: null, root }),
    )
    const { store, workspace, api, send, accept, state } = harness({ version: 2, tabs, activeTabId: 't1' })
    await store.load()
    expect(store.activeTabId).toBe('t1')
    expect(['l1', 'l2', 'l3'].map(state)).toEqual(['connecting', 'offline', 'offline'])
    expect(api.connect).not.toHaveBeenCalled()

    // Connecting one pane leaves the other restored one waiting for its own request.
    workspace.requestLeaf('l2')
    await accept('prod')
    workspace.terminalRunning('l2')
    expect([state('l2'), state('l3')]).toEqual(['live', 'offline'])
    expect(api.connect).toHaveBeenCalledTimes(1)
    expect(send).not.toHaveBeenCalled()
  })
})

describe('terminal requests', () => {
  it('types a quoted cd once, only for an explicit request', async () => {
    const { store, workspace, accept, send, warn } = harness()
    await store.load()
    workspace.openTerminalAt('a', "/srv/it's here")
    const [pane] = leaves(store.activeTab!.root)
    await accept('a')
    workspace.terminalRunning(pane.id)
    workspace.terminalExited(pane.id, { reason: 'exited', status: 0, signal: null, message: null })
    workspace.requestLeaf(pane.id)
    workspace.terminalRunning(pane.id)
    expect(send.mock.calls).toEqual([[store.runtimeOf(pane.id).channelId, `cd -- '/srv/it'\\''s here'`]])

    workspace.openTerminalAt('a', '/tmp/x\nrm -rf /')
    expect(store.tabs).toHaveLength(1)
    expect(warn).toHaveBeenCalledTimes(1)
  })

  it('does not type the cd after a failed or lost shell', async () => {
    const { store, workspace, accept, emit, send } = harness()
    await store.load()
    workspace.openTerminalAt('a', '/srv')
    const [pane] = leaves(store.activeTab!.root)
    await accept('a')
    emit('a', 'lost', 1)
    workspace.requestLeaf(pane.id)
    await accept('a', 2)
    workspace.terminalRunning(pane.id)
    expect(send).not.toHaveBeenCalled()
  })

  it('sends a snippet to the focused pane only and says when there is none', async () => {
    const { store, workspace, live, send, warn } = harness()
    await store.load()
    workspace.sendSnippet('uptime')
    expect(warn).toHaveBeenCalledTimes(1)
    const a = await live('a')
    const b = await live('b', 'right', 2)
    store.focus(a)
    workspace.sendSnippet('uptime')
    expect(send.mock.calls).toEqual([[store.runtimeOf(a).channelId, 'uptime']])
    expect(store.runtimeOf(b).channelId).not.toBe(store.runtimeOf(a).channelId)
  })

  it('shows the asked-for host in Files until focus moves', async () => {
    const { store, workspace, live } = harness()
    await store.load()
    const a = await live('a')
    const b = await live('b', 'right', 2)
    store.focus(a)
    workspace.revealInFiles('b', '/srv')
    expect(workspace.view).toBe('files')
    expect(workspace.viewHost()).toBe('b')
    expect(workspace.fileRequest('b')).toMatchObject({ kind: 'reveal', path: '/srv' })
    store.focus(b)
    store.focus(a)
    workspace.view = 'terminal'
    workspace.view = 'tools'
    expect(workspace.viewHost()).toBe('a')
  })

  it('moves and resizes panes only where the tree allows', async () => {
    const { store, workspace } = harness()
    await store.load()
    const left = workspace.openLocal()!
    const right = workspace.openLocal('right')!
    const host = commandHost(workspace, {} as WindowActions)
    expect([host.paneCount(), host.canResize('left'), host.canResize('up')]).toEqual([2, true, false])
    store.focus(right)
    expect([host.hasNeighbor('left'), host.hasNeighbor('right')]).toEqual([true, false])
    host.movePane('left')
    expect(leaves(store.activeTab!.root).map((item) => item.id)).toEqual([right, left])
    host.movePaneToNewTab()
    expect(store.tabs).toHaveLength(2)
  })
})

describe('helpers', () => {
  it('refuses paths that cannot be typed safely', () => {
    expect(cdCommand('')).toBeNull()
    expect(cdCommand('/a\u0007b')).toBeNull()
    expect(cdCommand('/a b\\c')).toBe(`cd -- '/a b'\\\\'c'`)
  })

  it('numbers repeated titles and picks the nearest drop edge', () => {
    expect(uniqueTitle('db', ['db', 'db 2'])).toBe('db 3')
    const box = { left: 0, top: 0, width: 100, height: 100 }
    expect([dropSide(box, 5, 50), dropSide(box, 95, 50), dropSide(box, 50, 5), dropSide(box, 50, 95)]).toEqual([
      'left', 'right', 'top', 'bottom',
    ])
  })
})
