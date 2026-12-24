import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { WorkspaceState } from '$lib/api/workspace'
import { createWorkspaceStore, type Persistence } from '$lib/workspace/store.svelte'
import { leaves, type LeafSpec } from '$lib/workspace/tree'

const local: LeafSpec = { kind: 'local', profileId: null, title: 'Local' }
const ssh = (profileId: string): LeafSpec => ({ kind: 'ssh', profileId, title: profileId })

function setup(initial: Partial<Awaited<ReturnType<Persistence['load']>>> = {}) {
  const saved: WorkspaceState[] = []
  const persistence = {
    load: vi.fn(async () => ({
      state: { version: 2, tabs: [], activeTabId: null } as WorkspaceState,
      notice: null,
      ...initial,
    })),
    save: vi.fn(async (state: WorkspaceState) => {
      saved.push(JSON.parse(JSON.stringify(state)))
    }),
  }
  let n = 0
  const store = createWorkspaceStore({ persistence, ids: () => `id${n++}` })
  return { store, persistence, saved }
}

describe('workspace store', () => {
  beforeEach(() => vi.useFakeTimers())
  afterEach(() => vi.useRealTimers())

  it('debounces saves and never persists runtime state', async () => {
    const { store, persistence, saved } = setup()
    await store.load()
    const first = store.newTab(ssh('prod'))!
    store.split('right', local)
    store.start(first, 'live-session-handle')
    store.markLive(first)
    expect(persistence.save).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(300)
    expect(persistence.save).toHaveBeenCalledTimes(1)
    const text = JSON.stringify(saved[0])
    expect(text).toContain('"profileId":"prod"')
    expect(text).not.toContain('live-session-handle')
    expect(text).not.toContain(store.runtimeOf(first).channelId)
    expect(text).not.toContain('"state"')
  })

  it('restores remote panes offline and local panes with a new shell', async () => {
    const source = setup()
    await source.store.load()
    source.store.newTab(ssh('prod'))
    source.store.split('bottom', local)
    await source.store.flush()

    const { store, persistence } = setup({ state: source.saved[0] })
    await store.load()
    const [remote, shell] = leaves(store.activeTab!.root)
    expect(store.runtimeOf(remote.id)).toMatchObject({ state: 'offline', channelId: null })
    expect(store.runtimeOf(shell.id)).toMatchObject({ state: 'connecting' })
    expect(store.runtimeOf(shell.id).channelId).toBeTruthy()
    // Reconnecting needs an explicit live connection.
    expect(store.start(remote.id)).toBeNull()
    expect(store.start(remote.id, 'conn')).toMatchObject({ state: 'connecting', sessionId: 'conn' })
    await store.flush()
    expect(persistence.save).not.toHaveBeenCalled()
  })

  it('loses only the panes of the dropped connection and keeps their channel', async () => {
    const { store } = setup()
    await store.load()
    const a = store.newTab(ssh('a'))!
    const b = store.split('right', ssh('b'))!
    const shell = store.split('bottom', local)!
    store.start(a, 'ca')
    store.start(b, 'cb')
    store.markLive(a)
    store.markLive(b)
    const channel = store.runtimeOf(a).channelId
    store.connectionLost('ca')
    expect(store.runtimeOf(a)).toMatchObject({ state: 'lost', channelId: channel })
    expect(store.runtimeOf(b).state).toBe('live')
    expect(store.runtimeOf(shell).state).toBe('connecting')

    expect(store.start(a, 'ca2')).toMatchObject({ channelId: channel, attempt: 2, exit: null })
    store.markExited(b, { reason: 'exited', status: 3, signal: null, message: null })
    expect(store.runtimeOf(b)).toMatchObject({ state: 'exited', exit: { status: 3 } })
    store.markExited(b, { reason: 'transport_lost', status: null, signal: null, message: null })
    expect(store.runtimeOf(b).state).toBe('lost')
  })

  it('reopens closed tabs in place and picks a neighbour when closing', async () => {
    const { store } = setup()
    await store.load()
    store.newTab(local)
    store.newTab(ssh('prod'))
    store.newTab(local)
    const [first, middle, last] = store.tabs.map((tab) => tab.id)
    store.setActiveTab(middle)
    store.closeLeaf()
    expect(store.tabs.map((tab) => tab.id)).toEqual([first, last])
    expect(store.activeTabId).toBe(last)
    expect(store.reopenTab()).toBe(middle)
    expect(store.tabs.map((tab) => tab.id)).toEqual([first, middle, last])
    expect(store.runtimeOf(leaves(store.activeTab!.root)[0].id).state).toBe('offline')
    expect(store.reopenTab()).toBeNull()
  })

  it('cycles tabs both ways and keeps a bounded reopen history', async () => {
    const { store } = setup()
    await store.load()
    for (let i = 0; i < 25; i++) store.newTab(local)
    store.selectTab(0)
    store.previousTab()
    expect(store.activeTabId).toBe(store.tabs.at(-1)!.id)
    store.nextTab()
    expect(store.activeTabId).toBe(store.tabs[0].id)
    while (store.tabs.length) store.closeTab()
    let reopened = 0
    while (store.reopenTab()) reopened++
    expect(reopened).toBe(20)
  })

  it('duplicates a tab with new ids, new local shells and offline remote panes', async () => {
    const { store } = setup()
    await store.load()
    const remote = store.newTab(ssh('prod'))!
    store.split('right', local)
    store.start(remote, 'conn')
    const original = store.activeTab!
    store.duplicateTab()
    const copy = store.activeTab!
    expect(store.tabs.map((tab) => tab.id)).toEqual([original.id, copy.id])
    const [copiedRemote, copiedLocal] = leaves(copy.root)
    expect(copiedRemote.id).not.toBe(remote)
    expect(copiedRemote.terminalId).not.toBe(leaves(original.root)[0].terminalId)
    expect(store.runtimeOf(copiedRemote.id)).toMatchObject({ state: 'offline', channelId: null })
    expect(store.runtimeOf(copiedLocal.id).channelId).toBeTruthy()
  })

  it('moves a pane between tabs without touching its runtime', async () => {
    const { store } = setup()
    await store.load()
    const a = store.newTab(local)!
    const b = store.newTab(ssh('prod'))!
    const runtime = store.runtimeOf(a)
    expect(store.move(a, b, 'left')).toBe(true)
    expect(store.tabs).toHaveLength(1)
    expect(leaves(store.activeTab!.root).map((leaf) => leaf.id)).toEqual([a, b])
    expect(store.runtimeOf(a)).toBe(runtime)
    expect(store.moveToTab(a, null)).toBe(true)
    expect(store.tabs).toHaveLength(2)
    expect(store.runtimeOf(a)).toBe(runtime)
    expect(store.moveToTab(a, null)).toBe(false)
    expect(store.moveToTab(a, 'missing')).toBe(false)
  })

  it.each(['newerVersion', 'unreadable'] as const)('never writes after a %s notice', async (kind) => {
    const { store, persistence } = setup({ notice: { kind, backupPath: null } })
    await store.load()
    store.newTab(local)
    await vi.advanceTimersByTimeAsync(1000)
    await store.flush()
    expect(store.readOnly).toBe(true)
    expect(persistence.save).not.toHaveBeenCalled()
  })

  it('does not overwrite the file when loading fails', async () => {
    const { store, persistence } = setup()
    persistence.load.mockRejectedValueOnce(new Error('ipc'))
    await store.load()
    store.newTab(local)
    await store.flush()
    expect(store.notice?.kind).toBe('unreadable')
    expect(persistence.save).not.toHaveBeenCalled()
  })

  it('keeps tabs opened while loading and saves nothing before it finishes', async () => {
    const { store, persistence, saved } = setup()
    store.newTab(local)
    await store.flush()
    expect(persistence.save).not.toHaveBeenCalled()
    await store.load()
    await store.flush()
    expect(saved[0].tabs).toHaveLength(1)
  })

  it('retries a failed save and never runs two saves at once', async () => {
    const { store, persistence, saved } = setup()
    await store.load()
    persistence.save.mockRejectedValueOnce(new Error('disk full'))
    store.newTab(local)
    await store.flush()
    expect(store.saveFailed).toBe(true)

    let release!: () => void
    persistence.save.mockImplementationOnce(() => new Promise<void>((resolve) => { release = resolve }))
    const slow = store.flush()
    await vi.advanceTimersByTimeAsync(0)
    store.newTab(local)
    const later = store.flush()
    await vi.advanceTimersByTimeAsync(0)
    expect(persistence.save).toHaveBeenCalledTimes(2)
    release()
    await Promise.all([slow, later])
    expect(saved.at(-1)!.tabs).toHaveLength(2)
    expect(store.saveFailed).toBe(false)
  })
})
