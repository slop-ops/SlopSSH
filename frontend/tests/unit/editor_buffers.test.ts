import { beforeEach, describe, expect, it, vi } from 'vitest'

const backend = vi.hoisted(() => ({ editorOpen: vi.fn(), editorSave: vi.fn() }))
vi.mock('$lib/api/files', () => backend)

const { closeBuffer, getBuffer, isDirty, openBuffer, save } = await import('$lib/stores/editors.svelte')

const version = { size: 3, modifiedMs: 1, sha256: 'a' }
const document = { text: 'one', format: { encoding: 'utf-8', lineEnding: 'lf' }, version, linkTarget: null }

async function open(session: string) {
  backend.editorOpen.mockResolvedValue({ ...document })
  openBuffer(session, '/f')
  await vi.waitFor(() => expect(getBuffer(session)?.loading).toBe(false))
  return getBuffer(session)!
}

describe('editor buffers', () => {
  beforeEach(() => vi.resetAllMocks())

  it('keeps unsaved work when saving fails or another file is opened', async () => {
    const buffer = await open('s1')
    buffer.text = 'mine'
    backend.editorSave.mockRejectedValue('Not connected to this host')
    await save('s1', 'check')
    expect(buffer.error).toContain('Not connected')
    expect(isDirty(buffer)).toBe(true)
    expect(openBuffer('s1', '/other')).toBe(false)
    expect(getBuffer('s1')!.text).toBe('mine')
    expect(backend.editorOpen).toHaveBeenCalledTimes(1)
  })

  it('stays dirty on a conflict until the user chooses', async () => {
    const buffer = await open('s2')
    buffer.text = 'mine'
    backend.editorSave.mockResolvedValue({ status: 'conflict', current: { ...version, sha256: 'b' } })
    await save('s2', 'check')
    expect(buffer.conflict?.current?.sha256).toBe('b')
    expect(isDirty(buffer)).toBe(true)

    backend.editorSave.mockResolvedValue({ status: 'saved', path: '/f (1)', version: { ...version, sha256: 'c' } })
    await save('s2', 'copy')
    expect(buffer.path).toBe('/f (1)')
    expect(buffer.conflict).toBeNull()
    expect(isDirty(buffer)).toBe(false)
    closeBuffer('s2')
    expect(getBuffer('s2')).toBeUndefined()
  })

  it('keeps edits typed while a save is in flight unsaved', async () => {
    const buffer = await open('s3')
    buffer.text = 'first'
    let finish!: (value: unknown) => void
    backend.editorSave.mockReturnValue(new Promise((resolve) => (finish = resolve)))
    const saving = save('s3', 'check')
    buffer.text = 'first and more'
    finish({ status: 'saved', path: '/f', version })
    await saving
    expect(isDirty(buffer)).toBe(true)
  })
})
