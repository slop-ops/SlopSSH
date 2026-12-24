import { beforeEach, describe, expect, it, vi } from 'vitest'

const backend = vi.hoisted(() => ({ editorOpen: vi.fn(), editorSave: vi.fn() }))
vi.mock('$lib/api/files', () => backend)

const { closeBuffer, dirtyBuffers, getBuffer, openBuffer } = await import('$lib/stores/editors.svelte')
const { createQuitGuard } = await import('$lib/workspace/quit.svelte')

const document = {
  text: 'one',
  format: { encoding: 'utf-8', lineEnding: 'lf' },
  version: { size: 3, modifiedMs: 1, sha256: 'a' },
  linkTarget: null,
}

async function edit(session: string, path: string) {
  backend.editorOpen.mockResolvedValue({ ...document })
  openBuffer(session, path)
  await vi.waitFor(() => expect(getBuffer(session)?.loading).toBe(false))
  getBuffer(session)!.text = 'changed'
}

function guard(transfers: () => Promise<number> = async () => 0) {
  const deps = {
    answer: vi.fn(async (_prompting: boolean) => {}),
    confirm: vi.fn(async () => {}),
    flush: vi.fn(async () => {}),
    unsaved: dirtyBuffers,
    activeTransfers: vi.fn(transfers),
    patience: 20,
  }
  return { quit: createQuitGuard(deps), deps }
}

describe('quitting', () => {
  beforeEach(() => {
    vi.resetAllMocks()
    closeBuffer('s1')
    closeBuffer('s2')
  })

  it('quits without asking when nothing would be lost, saving the layout first', async () => {
    const { quit, deps } = guard()
    await quit.requested()
    expect(quit.risk).toBeNull()
    expect(deps.answer).toHaveBeenCalledWith(false)
    expect(deps.flush.mock.invocationCallOrder[0]).toBeLessThan(deps.confirm.mock.invocationCallOrder[0])
  })

  it('names unsaved files and stays open when the user keeps editing', async () => {
    await edit('s1', '/etc/hosts')
    await edit('s2', '/srv/app.conf')
    const { quit, deps } = guard()
    await quit.requested()
    expect(deps.answer).toHaveBeenCalledWith(true)
    expect(quit.risk?.files).toEqual([
      { sessionId: 's1', path: '/etc/hosts' },
      { sessionId: 's2', path: '/srv/app.conf' },
    ])
    quit.cancel()
    expect(quit.risk).toBeNull()
    expect(deps.confirm).not.toHaveBeenCalled()
    expect(dirtyBuffers()).toHaveLength(2)
  })

  it('quits once the user confirms discarding', async () => {
    await edit('s1', '/etc/hosts')
    const { quit, deps } = guard()
    await quit.requested()
    expect(deps.confirm).not.toHaveBeenCalled()
    await quit.proceed()
    expect(deps.flush).toHaveBeenCalled()
    expect(deps.confirm).toHaveBeenCalledTimes(1)
  })

  it('asks before an unfinished transfer is killed', async () => {
    const { quit, deps } = guard(async () => 2)
    await quit.requested()
    expect(quit.risk).toEqual({ files: [], transfers: 2 })
    expect(deps.confirm).not.toHaveBeenCalled()
  })

  it('is not held up by a queue or a disk that never replies', async () => {
    const { quit, deps } = guard(() => new Promise(() => {}))
    deps.flush.mockImplementation(() => new Promise(() => {}))
    await quit.requested()
    expect(deps.confirm).toHaveBeenCalledTimes(1)
  })
})
